//! `wend sync` and `wend offload`: what leaves the machine, and when local
//! transcripts may be deleted. Everything here is client-side and open, so
//! anyone can read exactly what is uploaded.
//!
//! The decisions (what to upload, what consent allows, what may be deleted)
//! are plain functions over local data, so they are tested without a server;
//! `sync` and `offload` only add the HTTP calls and the prompts.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use wend_core::parser::codex::rollout_reader;
use wend_core::scrub::{Format, Scrubber, RULESET_VERSION};
use wend_core::{config, index};

use crate::cloud::{json_or_error, write_private, Client, ServerError};

/// The server refuses bigger uploads.
const MAX_UPLOAD: usize = 64 << 20;
/// The server refuses transcripts that decompress to more than this.
const MAX_TRANSCRIPT: i64 = 1 << 30;
/// Raw bytes scrubbed in parallel before uploading (bounds memory: each file
/// is held about three times while it is prepared).
const BATCH_BYTES: i64 = 512 << 20;
/// The background log is truncated once it grows past this.
const LOG_CAP: u64 = 1 << 20;
const DAY_NS: i64 = 86_400 * 1_000_000_000;

// ---------- sources ----------

/// What the user consents to upload, per device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Claude,
    Subagents,
    Codex,
    Opencode,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Claude => "claude",
            Kind::Subagents => "subagents",
            Kind::Codex => "codex",
            Kind::Opencode => "opencode",
        }
    }

    /// The upload's source (subagents are Claude Code transcripts).
    fn source(self) -> &'static str {
        match self {
            Kind::Codex => "codex",
            Kind::Opencode => "opencode",
            _ => "claude",
        }
    }
}

pub(crate) struct Candidate {
    /// The upload path: a file path, or `opencode:<id>`.
    key: String,
    path: Option<PathBuf>,
    /// In-memory content (opencode exports).
    bytes: Option<Vec<u8>>,
    kind: Kind,
    mtime: i64,
    size: i64,
}

#[derive(Deserialize)]
pub(crate) struct Manifest {
    files: Vec<ManifestFile>,
    tombstones: Vec<String>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct ManifestFile {
    original_path: String,
    received_hash: String,
    mtime: i64,
    size: i64,
    #[serde(default)]
    parse_state: String,
}

type Known<'a> = HashMap<&'a str, &'a ManifestFile>;

fn known_files(m: &Manifest) -> Known<'_> {
    m.files
        .iter()
        .map(|f| (f.original_path.as_str(), f))
        .collect()
}

fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or_default()
}

fn file_candidates(paths: Vec<PathBuf>, kind: Kind, out: &mut Vec<Candidate>) {
    for path in paths {
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        out.push(Candidate {
            key: path.to_string_lossy().into_owned(),
            mtime: mtime_ns(&meta),
            size: meta.len() as i64,
            path: Some(path),
            bytes: None,
            kind,
        });
    }
}

/// Claude Code, subagent and Codex transcripts on disk, and how many
/// compressed subagent files were skipped.
fn gather_files(projects: &Path, codex: &Path) -> Result<(Vec<Candidate>, usize)> {
    let mut out = Vec::new();
    file_candidates(index::discover_top_level(projects)?, Kind::Claude, &mut out);
    let (subagents, gz) = index::discover_subagents(projects)?;
    file_candidates(subagents, Kind::Subagents, &mut out);
    file_candidates(index::discover_codex(codex)?, Kind::Codex, &mut out);
    Ok((out, gz))
}

/// opencode sessions changed since the manifest. With `export` false they are
/// only counted (no message is read): used while the user has not consented.
fn opencode_changed(known: &Known, export: bool) -> Result<(Vec<Candidate>, usize)> {
    let Some(db) = config::opencode_db_path()? else {
        return Ok((Vec::new(), 0));
    };
    let changed = std::cell::Cell::new(0usize);
    let keep = |id: &str, updated: i64| {
        let key = index::opencode::opencode_file_path(id);
        let is_changed = known
            .get(key.as_str())
            .is_none_or(|m| m.mtime != updated.saturating_mul(1_000_000));
        if is_changed {
            changed.set(changed.get() + 1);
        }
        is_changed && export
    };
    let exports = index::opencode::export_sessions(&db, &keep)?;
    let out = exports
        .into_iter()
        .map(|e| Candidate {
            key: index::opencode::opencode_file_path(&e.id),
            path: None,
            mtime: e.time_updated.saturating_mul(1_000_000),
            size: 0,
            bytes: Some(e.bytes),
            kind: Kind::Opencode,
        })
        .collect();
    Ok((out, changed.get()))
}

/// Split candidates into work and the reasons others are skipped.
fn classify(
    all: Vec<Candidate>,
    known: &Known,
    tombstoned: &HashSet<&str>,
    offloaded: &HashSet<String>,
    s: &mut Summary,
) -> Vec<Candidate> {
    let mut work = Vec::new();
    for c in all {
        s.scanned += 1;
        if tombstoned.contains(c.key.as_str()) {
            s.deleted_in_cloud += 1;
        } else if offloaded.contains(&c.key) {
            // Written to again after offload: only the new lines are local,
            // whatever their size. Uploading them would replace the full
            // cloud copy.
            s.warnings.push(format!(
                "{} was offloaded and written to again; run `wend resume --cloud <id>` to restore it",
                c.key
            ));
        } else if known
            .get(c.key.as_str())
            .is_some_and(|m| m.mtime == c.mtime && m.size == c.size)
        {
            s.unchanged += 1;
        } else {
            work.push(c);
        }
    }
    work
}

/// Keep the consented candidates; count the held-back ones per source.
fn apply_consent(
    work: Vec<Candidate>,
    consented: &BTreeSet<String>,
) -> (Vec<Candidate>, BTreeMap<&'static str, usize>) {
    let mut waiting = BTreeMap::new();
    let kept = work
        .into_iter()
        .filter(|c| {
            let ok = consented.contains(c.kind.name());
            if !ok {
                *waiting.entry(c.kind.name()).or_default() += 1;
            }
            ok
        })
        .collect();
    (kept, waiting)
}

// ---------- scrub, fingerprint, prepare ----------

/// A transcript scrubbed and ready to upload.
pub(crate) struct Prepared {
    candidate: Candidate,
    hash: String,
    raw_len: usize,
    compressed: Vec<u8>,
    hits: BTreeMap<String, Vec<String>>,
    /// Dropped tool outputs, images and binaries (content lost beyond hits).
    dropped: usize,
    fingerprint: Option<Fingerprint>,
}

#[derive(Clone)]
struct Fingerprint {
    root_commit: Option<String>,
    remotes: Vec<String>,
}

/// Scrub a whole transcript line by line (from its first line, so the
/// scrubber sees every tool call before its result), hash and compress it.
fn prepare(mut c: Candidate) -> Result<Prepared> {
    let raw = match (c.bytes.take(), &c.path) {
        (Some(b), _) => String::from_utf8(b)?,
        (None, Some(path)) => {
            let mut s = String::new();
            rollout_reader(path, std::fs::File::open(path)?)?.read_to_string(&mut s)?;
            s
        }
        (None, None) => bail!("nothing to read for {}", c.key),
    };
    prepare_text(c, &raw, true)
}

fn prepare_text(c: Candidate, raw: &str, with_fingerprint: bool) -> Result<Prepared> {
    let mut scrubber = Scrubber::new(Format::from_source(c.kind.source()));
    let mut out = String::with_capacity(raw.len());
    let mut hits: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut cwd: Option<String> = None;
    for line in raw.split_inclusive('\n') {
        let (body, nl) = match line.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (line, ""),
        };
        if with_fingerprint && cwd.is_none() {
            cwd = line_cwd(body);
        }
        let (clean, found) = scrubber.line(body);
        for h in found {
            hits.entry(h.rule).or_default().push(h.masked);
        }
        out.push_str(&clean);
        out.push_str(nl);
    }
    let dropped = [
        "[DROPPED:",
        "[image omitted]",
        "[binary omitted]",
        "[thinking omitted]",
    ]
    .iter()
    .map(|m| {
        out.matches(m)
            .count()
            .saturating_sub(raw.matches(m).count())
    })
    .sum();
    let hash = format!("{:x}", Sha256::digest(out.as_bytes()));
    let compressed = zstd::encode_all(out.as_bytes(), 3)?;
    Ok(Prepared {
        fingerprint: cwd.as_deref().and_then(fingerprint),
        candidate: c,
        hash,
        raw_len: out.len(),
        compressed,
        hits,
        dropped,
    })
}

/// The working directory a transcript line records, if any (Claude Code
/// `cwd`, Codex `session_meta.cwd`, opencode export `directory`).
fn line_cwd(line: &str) -> Option<String> {
    if !line.contains("\"cwd\"") && !line.contains("\"directory\"") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    v.get("cwd")
        .or_else(|| v.pointer("/payload/cwd"))
        .or_else(|| v.pointer("/opencode_session/directory"))
        .and_then(|c| c.as_str())
        .filter(|c| !c.is_empty())
        .map(str::to_string)
}

/// Root commit and remotes of the repo at `cwd`, cached per directory. `None`
/// when the directory is gone, relative, or not a git repo. Recorded now,
/// while the directory still exists; team sharing matches on it later.
fn fingerprint(cwd: &str) -> Option<Fingerprint> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Fingerprint>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(f) = cache.lock().ok()?.get(cwd) {
        return f.clone();
    }
    let found = compute_fingerprint(Path::new(cwd));
    if let Ok(mut c) = cache.lock() {
        c.insert(cwd.to_string(), found.clone());
    }
    found
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        // A GIT_DIR inherited from an agent's shell would point git elsewhere.
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn compute_fingerprint(dir: &Path) -> Option<Fingerprint> {
    if !dir.is_absolute() || !dir.is_dir() {
        return None;
    }
    // Several roots (merged histories): the oldest, ties by sha.
    let roots = git(dir, &["log", "--max-parents=0", "--format=%ct %H", "HEAD"]);
    let root_commit = roots.and_then(|r| {
        let mut v: Vec<(i64, String)> = r
            .lines()
            .filter_map(|l| {
                let (t, h) = l.split_once(' ')?;
                Some((t.parse().ok()?, h.to_string()))
            })
            .collect();
        v.sort();
        v.into_iter().next().map(|(_, h)| h)
    });
    let remotes: Vec<String> = git(dir, &["remote", "-v"])
        .map(|r| {
            let set: BTreeSet<String> = r
                .lines()
                .filter(|l| l.ends_with("(fetch)"))
                .filter_map(|l| l.split_whitespace().nth(1))
                .map(strip_userinfo)
                .map(|u| wend_core::scrub::text(&u).0)
                .collect();
            set.into_iter().collect()
        })
        .unwrap_or_default();
    if root_commit.is_none() && remotes.is_empty() {
        return None;
    }
    Some(Fingerprint {
        root_commit,
        remotes,
    })
}

/// `https://user:token@host/x` -> `https://host/x` (credentials never leave).
fn strip_userinfo(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        if path.is_empty() {
            format!("{scheme}://{host}")
        } else {
            format!("{scheme}://{host}/{path}")
        }
    } else {
        url.to_string()
    }
}

// ---------- local state: consent, offloaded, lock, log ----------

fn state_path(name: &str) -> Result<PathBuf> {
    let creds = config::credentials_path()?;
    Ok(creds
        .parent()
        .map(|d| d.join(name))
        .unwrap_or_else(|| PathBuf::from(name)))
}

/// Which sources this device may upload to this server. Written only after
/// the user confirms an interactive sync (or passes `--yes`).
#[derive(Serialize, Deserialize, Default)]
struct Consent {
    server: String,
    device_id: Option<i64>,
    sources: BTreeSet<String>,
}

fn load_consent(client: &Client) -> Consent {
    let parsed: Option<Consent> = state_path("consent.json")
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str(&raw).ok());
    match parsed {
        Some(c) if c.server == client.server && c.device_id == client.device_id => c,
        _ => Consent {
            server: client.server.clone(),
            device_id: client.device_id,
            sources: BTreeSet::new(),
        },
    }
}

fn save_consent(c: &Consent) -> Result<()> {
    write_private(
        &state_path("consent.json")?,
        serde_json::to_string_pretty(c)?.as_bytes(),
    )
}

#[derive(Serialize, Deserialize)]
struct Offloaded {
    path: String,
    session_id: String,
    bytes: u64,
    at: i64,
}

/// Paths offloaded from this machine. A missing log is empty; an unreadable
/// one is an error (failing open could upload a fragment over a full copy).
fn offloaded_paths(log: &Path) -> Result<HashSet<String>> {
    let raw = match std::fs::read_to_string(log) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", log.display())),
    };
    Ok(raw
        .lines()
        .filter_map(|l| serde_json::from_str::<Offloaded>(l).ok())
        .map(|o| o.path)
        .collect())
}

/// Is `path` recorded as offloaded (and so any local file there a fragment)?
pub(crate) fn is_offloaded(path: &Path) -> Result<bool> {
    Ok(offloaded_paths(&state_path("offloaded.jsonl")?)?.contains(path.to_string_lossy().as_ref()))
}

fn record_offloaded(log: &Path, entry: &Offloaded) -> Result<()> {
    let mut all = std::fs::read_to_string(log).unwrap_or_default();
    all.push_str(&serde_json::to_string(entry)?);
    all.push('\n');
    write_private(log, all.as_bytes())
}

fn forget_offloaded_at(log: &Path, target: &Path) -> Result<()> {
    let Ok(all) = std::fs::read_to_string(log) else {
        return Ok(());
    };
    let target = target.to_string_lossy();
    let kept: String = all
        .lines()
        .filter(|l| serde_json::from_str::<Offloaded>(l).map_or(true, |o| o.path != target))
        .map(|l| format!("{l}\n"))
        .collect();
    if kept.len() != all.len() {
        write_private(log, kept.as_bytes())?;
    }
    Ok(())
}

/// A transcript was written back from the cloud: it is a full local copy
/// again, so sync may upload it.
pub(crate) fn forget_offloaded(target: &Path) -> Result<()> {
    forget_offloaded_at(&state_path("offloaded.jsonl")?, target)
}

/// Held for a whole sync or offload; a second one is refused. The OS releases
/// it if the process dies, so a crash never blocks later runs.
struct Lock(#[allow(dead_code)] std::fs::File);

fn try_lock_at(path: &Path) -> Result<Option<Lock>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: flock on an fd we own; non-blocking.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Ok(None);
        }
    }
    Ok(Some(Lock(file)))
}

fn lock_or_bail() -> Result<Lock> {
    try_lock_at(&state_path("sync.lock")?)?.ok_or_else(|| {
        anyhow::anyhow!("another wend sync or offload is running; try again shortly")
    })
}

// ---------- sync ----------

#[derive(Default)]
struct Summary {
    scanned: usize,
    uploaded: usize,
    stat_only: usize,
    unchanged: usize,
    deleted_in_cloud: usize,
    too_big: usize,
    failed: usize,
    gz_skipped: usize,
    bytes_raw: usize,
    bytes_sent: usize,
    redactions: BTreeMap<String, usize>,
    dropped: usize,
    /// Sources with work that this device never consented to.
    waiting: BTreeMap<&'static str, usize>,
    warnings: Vec<String>,
}

impl Summary {
    fn lines(&self, dry_run: bool, secs: f64) -> Vec<String> {
        let mut out = vec![format!(
            "{} transcripts: {} uploaded, {} unchanged content, {} unchanged, {} deleted in the cloud, {} too large, {} unreadable · {:.1} MB scrubbed -> {:.1} MB sent · {secs:.1}s",
            self.scanned,
            self.uploaded,
            self.stat_only,
            self.unchanged,
            self.deleted_in_cloud,
            self.too_big,
            self.failed,
            self.bytes_raw as f64 / 1e6,
            self.bytes_sent as f64 / 1e6,
        )];
        let verb = if dry_run { "would redact" } else { "redacted" };
        let list: Vec<String> = self
            .redactions
            .iter()
            .map(|(r, n)| format!("{r} {n}"))
            .collect();
        out.push(format!(
            "{verb}: {}{}",
            if list.is_empty() {
                "nothing".into()
            } else {
                list.join(", ")
            },
            if self.dropped > 0 {
                format!(
                    "; {} tool outputs, images or binaries dropped",
                    self.dropped
                )
            } else {
                String::new()
            }
        ));
        if self.gz_skipped > 0 {
            out.push(format!(
                "{} compressed subagent transcripts (.jsonl.gz) skipped",
                self.gz_skipped
            ));
        }
        for (source, n) in &self.waiting {
            out.push(format!(
                "{source}: {n} waiting for your OK; run `wend sync` once to review and confirm"
            ));
        }
        out
    }
}

pub fn sync(dry_run: bool, yes: bool, background: bool) -> Result<()> {
    if background {
        return sync_background();
    }
    let start = Instant::now();
    let client = Client::load()?;
    let _lock = lock_or_bail()?;
    let summary = run(&client, Mode::Interactive { dry_run, yes })?;
    for w in &summary.warnings {
        eprintln!("warning: {w}");
    }
    for line in summary.lines(dry_run, start.elapsed().as_secs_f64()) {
        println!("{line}");
    }
    if dry_run {
        println!("dry run: nothing uploaded");
    }
    if summary.failed > 0 {
        bail!(
            "{} transcript(s) could not be uploaded (see warnings above)",
            summary.failed
        );
    }
    Ok(())
}

/// Runs from agent hooks and before cloud commands: credentials file only,
/// one at a time, consented sources only, nothing on stdout.
fn sync_background() -> Result<()> {
    let Ok(client) = Client::from_file() else {
        return Ok(());
    };
    let Some(_lock) = try_lock_at(&state_path("sync.lock")?)? else {
        return Ok(());
    };
    let start = Instant::now();
    let lines = match run(&client, Mode::Background) {
        Ok(s) => {
            let mut l = s.lines(false, start.elapsed().as_secs_f64());
            l.extend(s.warnings.iter().map(|w| format!("warning: {w}")));
            l
        }
        Err(e) => vec![format!("error: {e:#}")],
    };
    let path = state_path("sync.log")?;
    let mut log = if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_CAP) {
        String::new()
    } else {
        std::fs::read_to_string(&path).unwrap_or_default()
    };
    log.push_str(&format!("--- {}\n", unix_secs()));
    for l in lines {
        log.push_str(&l);
        log.push('\n');
    }
    write_private(&path, log.as_bytes())
}

fn unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

enum Mode {
    Interactive { dry_run: bool, yes: bool },
    Background,
}

fn server_status(e: &anyhow::Error) -> Option<u16> {
    e.downcast_ref::<ServerError>().map(|s| s.status)
}

fn run(client: &Client, mode: Mode) -> Result<Summary> {
    let dry_run = matches!(mode, Mode::Interactive { dry_run: true, .. });
    // A dry run only peeks: it must not count as a sync on the server.
    let peek: &[(&str, &str)] = if dry_run { &[("peek", "1")] } else { &[] };
    let manifest: Manifest = client.get_json("/v1/manifest", peek)?;
    let known = known_files(&manifest);
    let tombstoned: HashSet<&str> = manifest.tombstones.iter().map(String::as_str).collect();
    let offloaded = offloaded_paths(&state_path("offloaded.jsonl")?)?;
    let mut consent = load_consent(client);

    let mut s = Summary::default();
    let (files, gz) = gather_files(&config::projects_dir()?, &config::codex_sessions_dir()?)?;
    s.gz_skipped = gz;
    let mut work = classify(files, &known, &tombstoned, &offloaded, &mut s);

    // opencode is exported (every message read) only once it may be uploaded
    // or the user asked for a dry run; otherwise its changes are only counted.
    let opencode_ok = consent.sources.contains(Kind::Opencode.name());
    let (oc, oc_changed) = opencode_changed(&known, opencode_ok || dry_run)?;
    work.extend(classify(oc, &known, &tombstoned, &offloaded, &mut s));

    // Consent: a source this device never agreed to upload is held back.
    let mut pending: BTreeMap<Kind, usize> = BTreeMap::new();
    for c in &work {
        if !consent.sources.contains(c.kind.name()) {
            *pending.entry(c.kind).or_default() += 1;
        }
    }
    if !opencode_ok && !dry_run && oc_changed > 0 {
        pending.insert(Kind::Opencode, oc_changed);
    }
    if !pending.is_empty() && !dry_run {
        let granted = match mode {
            Mode::Background => false,
            Mode::Interactive { yes: true, .. } => true,
            Mode::Interactive { .. } => confirm_sources(&pending)?,
        };
        if granted {
            consent
                .sources
                .extend(pending.keys().map(|k| k.name().to_string()));
            save_consent(&consent)?;
            if pending.contains_key(&Kind::Opencode) && !opencode_ok {
                let (oc, _) = opencode_changed(&known, true)?;
                work.extend(classify(oc, &known, &tombstoned, &offloaded, &mut s));
            }
        }
    }
    if !dry_run {
        let (kept, mut waiting) = apply_consent(work, &consent.sources);
        if !consent.sources.contains(Kind::Opencode.name()) && oc_changed > 0 {
            waiting.insert(Kind::Opencode.name(), oc_changed);
        }
        s.waiting = waiting;
        work = kept;
    }

    let (work, oversized): (Vec<Candidate>, Vec<Candidate>) =
        work.into_iter().partition(|c| c.size <= MAX_TRANSCRIPT);
    for c in &oversized {
        s.too_big += 1;
        s.warnings
            .push(format!("{} is over 1 GB; not uploaded", c.key));
    }
    // Scrub in parallel, upload in order; one batch (by bytes) in memory at a time.
    let mut iter = work.into_iter().peekable();
    while iter.peek().is_some() {
        let mut chunk: Vec<Candidate> = Vec::new();
        let mut budget = 0i64;
        while let Some(c) =
            iter.next_if(|c| chunk.is_empty() || budget + c.size.max(1 << 20) <= BATCH_BYTES)
        {
            budget += c.size.max(1 << 20);
            chunk.push(c);
        }
        let prepared: Vec<Result<Prepared>> = chunk.into_par_iter().map(prepare).collect();
        for p in prepared {
            let p = match p {
                Ok(p) => p,
                Err(e) => {
                    s.failed += 1;
                    s.warnings.push(format!("skipped a transcript: {e:#}"));
                    continue;
                }
            };
            for (rule, masks) in &p.hits {
                *s.redactions.entry(rule.clone()).or_default() += masks.len();
            }
            s.dropped += p.dropped;
            if dry_run {
                if !p.hits.is_empty() {
                    println!("{}", p.candidate.key);
                    for (rule, masks) in &p.hits {
                        let shown: Vec<&str> = masks.iter().take(3).map(String::as_str).collect();
                        println!("  {:>4}  {rule}  {}", masks.len(), shown.join(" "));
                    }
                }
                continue;
            }
            upload_one(client, &known, p, &mut s)?;
        }
    }
    Ok(s)
}

fn confirm_sources(pending: &BTreeMap<Kind, usize>) -> Result<bool> {
    let list: Vec<String> = pending
        .iter()
        .map(|(k, n)| format!("{} ({n})", k.name()))
        .collect();
    println!(
        "first upload from this device of: {}. Review with `wend sync --dry-run`.",
        list.join(", ")
    );
    if !std::io::stdin().is_terminal() {
        bail!("this needs your OK: run `wend sync --dry-run` to review, then `wend sync --yes`");
    }
    eprint!("type `yes` to upload them now: ");
    std::io::stderr().flush().ok();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim() == "yes")
}

fn upload_one(client: &Client, known: &Known, p: Prepared, s: &mut Summary) -> Result<()> {
    let key = p.candidate.key.clone();
    if known
        .get(key.as_str())
        .is_some_and(|m| m.received_hash == p.hash)
    {
        match client.patch_stat(&key, &p) {
            Ok(()) => {
                s.stat_only += 1;
                return Ok(());
            }
            // Hash no longer stored (replaced or deleted): upload it.
            Err(e) if server_status(&e) == Some(409) => {}
            Err(e) => return Err(e),
        }
    }
    if p.compressed.len() > MAX_UPLOAD {
        s.too_big += 1;
        s.warnings.push(format!(
            "{key} is too large to upload ({} MB compressed)",
            p.compressed.len() >> 20
        ));
        return Ok(());
    }
    match client.upload(&key, &p) {
        Ok(()) => {
            s.uploaded += 1;
            s.bytes_raw += p.raw_len;
            s.bytes_sent += p.compressed.len();
        }
        Err(e) if server_status(&e) == Some(409) => s.deleted_in_cloud += 1,
        // One bad file must not block every file after it; stop only on auth
        // or transport trouble.
        Err(e) if server_status(&e).is_some_and(|st| st != 401) => {
            s.failed += 1;
            s.warnings.push(format!("{key} not uploaded: {e:#}"));
        }
        Err(e) => return Err(e),
    }
    Ok(())
}

impl Client {
    fn upload(&self, path: &str, p: &Prepared) -> Result<()> {
        let mut req = self
            .upload_agent
            .put(self.url("/v1/uploads"))
            .header("Authorization", self.auth())
            .header("x-wend-source", p.candidate.kind.source())
            .header("x-wend-path", percent_encode(path))
            .header("x-wend-hash", &p.hash)
            .header("x-wend-mtime", p.candidate.mtime.to_string())
            .header("x-wend-size", p.candidate.size.to_string())
            .header("x-wend-ruleset", RULESET_VERSION.to_string());
        if let Some(f) = &p.fingerprint {
            if let Some(root) = &f.root_commit {
                req = req.header("x-wend-root-commit", root);
            }
            if !f.remotes.is_empty() {
                req = req.header("x-wend-remotes", percent_encode(&f.remotes.join(",")));
            }
        }
        let resp = req
            .send(&p.compressed[..])
            .map_err(|e| self.unreachable(e))?;
        json_or_error::<serde_json::Value>(resp).map(|_| ())
    }

    fn patch_stat(&self, path: &str, p: &Prepared) -> Result<()> {
        let resp = self
            .agent
            .patch(self.url("/v1/uploads/stat"))
            .header("Authorization", self.auth())
            .send_json(serde_json::json!({
                "original_path": path,
                "mtime": p.candidate.mtime,
                "size": p.candidate.size,
                "hash": p.hash,
            }))
            .map_err(|e| self.unreachable(e))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            json_or_error::<serde_json::Value>(resp).map(|_| ())
        }
    }
}

/// Header values must be printable ASCII: encode every other byte, and `%`,
/// as `%XX` (the server decodes it).
pub(crate) fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if (0x21..=0x7e).contains(&b) && b != b'%' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Start `wend sync --background` detached as a catch-up before a cloud
/// command (Codex and opencode have no hooks yet). At most once every five
/// minutes: a search must not keep re-uploading the sessions still being
/// written. The SessionEnd hook calls `sync --background` directly, unthrottled.
pub fn spawn_background() {
    const EVERY_SECS: u64 = 300;
    let Ok(stamp) = state_path("catchup.stamp") else {
        return;
    };
    let fresh = std::fs::metadata(&stamp)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age.as_secs() < EVERY_SECS);
    if fresh || write_private(&stamp, b"").is_err() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let _ = std::process::Command::new(exe)
        .args(["sync", "--background"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

// ---------- offload ----------

/// One file that may be deleted, with the identity of the handle it was
/// hashed from.
struct OffloadItem {
    path: PathBuf,
    session_id: String,
    bytes: u64,
    lost: usize,
    file_id: FileId,
    received_hash: String,
}

/// The decisions of one offload pass.
#[derive(Default)]
struct OffloadPlan {
    items: Vec<OffloadItem>,
    /// Scrub rules changed since the upload: refresh these first.
    reupload: Vec<Prepared>,
}

/// What identifies the exact file that was hashed.
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
struct FileId {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: i64,
}

fn file_id(meta: &std::fs::Metadata) -> FileId {
    #[cfg(unix)]
    let (dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let (dev, ino) = (0, 0);
    FileId {
        dev,
        ino,
        size: meta.len(),
        mtime: mtime_ns(meta),
    }
}

fn single_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.nlink() == 1
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        true
    }
}

/// Transcripts offload may ever consider: Claude Code and Codex top-level
/// files. Subagents and opencode cannot be written back, so never.
fn offload_files(projects: &Path, codex: &Path) -> Result<Vec<(PathBuf, Kind)>> {
    let mut files: Vec<(PathBuf, Kind)> = index::discover_top_level(projects)?
        .into_iter()
        .map(|p| (p, Kind::Claude))
        .collect();
    files.extend(
        index::discover_codex(codex)?
            .into_iter()
            .map(|p| (p, Kind::Codex)),
    );
    Ok(files)
}

/// File name without `.jsonl` / `.jsonl.zst` (a Codex rollout keeps its
/// stamp prefix; the offload log only records it).
fn session_from_path(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let name = name.strip_suffix(".zst").unwrap_or(&name);
    name.strip_suffix(".jsonl").unwrap_or(name).to_string()
}

/// Decide what may be deleted: only a regular, single-link file untouched for
/// `days` (at least one), whose manifest entry is parsed (`done`) with the
/// same stat, and whose freshly scrubbed hash equals the cloud's.
fn plan_offload(files: Vec<(PathBuf, Kind)>, known: &Known, now_ns: i64, days: u32) -> OffloadPlan {
    let cutoff = now_ns - i64::from(days.max(1)) * DAY_NS;
    let mut plan = OffloadPlan::default();
    for (path, kind) in files {
        let key = path.to_string_lossy().into_owned();
        let Some(entry) = known.get(key.as_str()) else {
            continue;
        };
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let id = file_id(&meta);
        if !meta.file_type().is_file()
            || !single_link(&meta)
            || entry.parse_state != "done"
            || entry.mtime != id.mtime
            || entry.size != id.size as i64
            || id.mtime > cutoff
        {
            continue;
        }
        // Hash from one open handle, and remember exactly which file it was.
        let Ok(f) = std::fs::File::open(&path) else {
            continue;
        };
        let Ok(opened) = f.metadata().map(|m| file_id(&m)) else {
            continue;
        };
        let mut raw = String::new();
        if opened != id
            || rollout_reader(&path, f)
                .and_then(|mut r| r.read_to_string(&mut raw))
                .is_err()
        {
            continue;
        }
        let candidate = Candidate {
            key: key.clone(),
            path: Some(path.clone()),
            bytes: None,
            kind,
            mtime: id.mtime,
            size: id.size as i64,
        };
        let Ok(p) = prepare_text(candidate, &raw, false) else {
            continue;
        };
        if p.hash != entry.received_hash {
            plan.reupload.push(p);
            continue;
        }
        plan.items.push(OffloadItem {
            session_id: session_from_path(&path),
            path,
            bytes: id.size,
            lost: p.hits.values().map(Vec::len).sum::<usize>() + p.dropped,
            file_id: opened,
            received_hash: p.hash,
        });
    }
    plan
}

/// Delete the planned files that are still exactly what was hashed and still
/// held, parsed, by the cloud (`fresh` manifest). Each deletion is recorded in
/// `log` before the file goes, so a later write to the path is recognised as
/// a fragment even if the process dies right after the unlink.
fn apply_offload(items: Vec<OffloadItem>, fresh: &Known, log: &Path) -> Result<(usize, u64)> {
    let (mut deleted, mut freed) = (0usize, 0u64);
    for item in items {
        let key = item.path.to_string_lossy().into_owned();
        let held = fresh
            .get(key.as_str())
            .is_some_and(|m| m.parse_state == "done" && m.received_hash == item.received_hash);
        let unchanged =
            std::fs::symlink_metadata(&item.path).is_ok_and(|m| file_id(&m) == item.file_id);
        if !held || !unchanged {
            continue;
        }
        record_offloaded(
            log,
            &Offloaded {
                path: key,
                session_id: item.session_id,
                bytes: item.bytes,
                at: unix_secs(),
            },
        )?;
        if let Err(e) = std::fs::remove_file(&item.path) {
            forget_offloaded_at(log, &item.path)?;
            return Err(e).with_context(|| format!("deleting {}", item.path.display()));
        }
        deleted += 1;
        freed += item.bytes;
    }
    Ok((deleted, freed))
}

pub fn offload(older_than_days: u32, dry_run: bool, yes: bool) -> Result<()> {
    let client = Client::load()?;
    let _lock = lock_or_bail()?;
    let manifest: Manifest = client.get_json("/v1/manifest", &[("peek", "1")])?;
    let known = known_files(&manifest);
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    let files = offload_files(&config::projects_dir()?, &config::codex_sessions_dir()?)?;
    let plan = plan_offload(files, &known, now_ns, older_than_days);

    let mut reuploaded = 0;
    if !dry_run {
        for p in &plan.reupload {
            match client.upload(&p.candidate.key, p) {
                Ok(()) => reuploaded += 1,
                Err(e) => eprintln!("warning: {} not re-uploaded: {e:#}", p.candidate.key),
            }
        }
    }
    let total: u64 = plan.items.iter().map(|i| i.bytes).sum();
    for i in &plan.items {
        if i.lost > 0 {
            println!(
                "{}  (at least {} redacted or dropped items stay lost)",
                i.path.display(),
                i.lost
            );
        }
    }
    println!(
        "{} transcripts, {:.1} MB can be deleted here; the cloud keeps a scrubbed copy. Offloaded sessions leave your agent's own resume list; `wend resume --cloud <id>` brings one back.",
        plan.items.len(),
        total as f64 / 1e6
    );
    if reuploaded > 0 || (dry_run && !plan.reupload.is_empty()) {
        println!(
            "{} transcripts were uploaded with older scrub rules; they are refreshed first and can be offloaded on a later run",
            plan.reupload.len()
        );
    }
    if dry_run || plan.items.is_empty() {
        return Ok(());
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            bail!("offload deletes files: run it in a terminal, or pass --yes");
        }
        eprint!("type `yes` to delete them: ");
        std::io::stderr().flush().ok();
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if answer.trim() != "yes" {
            println!("nothing deleted");
            return Ok(());
        }
    }
    // Look again right before deleting: another device may have deleted or
    // replaced a session meanwhile.
    let fresh: Manifest = client.get_json("/v1/manifest", &[("peek", "1")])?;
    let (deleted, freed) = apply_offload(
        plan.items,
        &known_files(&fresh),
        &state_path("offloaded.jsonl")?,
    )?;
    println!(
        "offloaded {deleted} transcripts, freed {:.1} MB",
        freed as f64 / 1e6
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, hash: &str, meta: &std::fs::Metadata, state: &str) -> ManifestFile {
        ManifestFile {
            original_path: path.into(),
            received_hash: hash.into(),
            mtime: mtime_ns(meta),
            size: meta.len() as i64,
            parse_state: state.into(),
        }
    }

    fn claude_line(text: &str) -> String {
        format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}\n")
    }

    fn scrubbed_hash(path: &Path) -> String {
        let raw = std::fs::read_to_string(path).unwrap();
        prepare_text(
            Candidate {
                key: String::new(),
                path: None,
                bytes: None,
                kind: Kind::Claude,
                mtime: 0,
                size: 0,
            },
            &raw,
            false,
        )
        .unwrap()
        .hash
    }

    /// A transcript old enough to offload, with a matching manifest entry.
    fn old_transcript(dir: &Path, name: &str) -> (PathBuf, ManifestFile) {
        let path = dir.join(name);
        std::fs::write(&path, claude_line("old work")).unwrap();
        let t = std::fs::FileTimes::new()
            .set_modified(SystemTime::now() - std::time::Duration::from_secs(40 * 86_400));
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(t)
            .unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        let e = entry(
            &path.to_string_lossy(),
            &scrubbed_hash(&path),
            &meta,
            "done",
        );
        (path, e)
    }

    fn now_ns() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i64
    }

    #[test]
    fn offload_plans_only_parsed_old_unchanged_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let (good, good_e) = old_transcript(dir.path(), "good.jsonl");
        let (pending, mut pending_e) = old_transcript(dir.path(), "pending.jsonl");
        pending_e.parse_state = "pending".into();
        let (failed, mut failed_e) = old_transcript(dir.path(), "failed.jsonl");
        failed_e.parse_state = "failed".into();
        let (stale, mut stale_e) = old_transcript(dir.path(), "stale.jsonl");
        stale_e.size += 1;
        let (rules, mut rules_e) = old_transcript(dir.path(), "rules.jsonl");
        rules_e.received_hash = "0".repeat(64);
        let recent = dir.path().join("recent.jsonl");
        std::fs::write(&recent, claude_line("today")).unwrap();
        let recent_e = entry(
            &recent.to_string_lossy(),
            &scrubbed_hash(&recent),
            &std::fs::metadata(&recent).unwrap(),
            "done",
        );
        let unknown = old_transcript(dir.path(), "unknown.jsonl").0;

        let manifest = [
            &good_e, &pending_e, &failed_e, &stale_e, &rules_e, &recent_e,
        ];
        let known: Known = manifest
            .iter()
            .map(|e| (e.original_path.as_str(), *e))
            .collect();
        let files: Vec<(PathBuf, Kind)> =
            [&good, &pending, &failed, &stale, &rules, &recent, &unknown]
                .iter()
                .map(|p| ((*p).clone(), Kind::Claude))
                .collect();
        let plan = plan_offload(files, &known, now_ns(), 7);
        let planned: Vec<_> = plan.items.iter().map(|i| i.path.clone()).collect();
        assert_eq!(planned, vec![good]);
        assert_eq!(
            plan.reupload.len(),
            1,
            "hash mismatch is refreshed, not deleted"
        );
        assert_eq!(plan.reupload[0].candidate.key, rules.to_string_lossy());
    }

    #[test]
    fn compressed_codex_rollouts_upload_and_offload_as_their_plain_text() {
        let dir = tempfile::tempdir().unwrap();
        let (plain, _) = old_transcript(dir.path(), "plain.jsonl");
        let zst = dir.path().join("rollout.jsonl.zst");
        let text = std::fs::read(&plain).unwrap();
        std::fs::write(&zst, zstd::encode_all(&text[..], 3).unwrap()).unwrap();
        let t = std::fs::FileTimes::new()
            .set_modified(SystemTime::now() - std::time::Duration::from_secs(40 * 86_400));
        std::fs::File::options()
            .write(true)
            .open(&zst)
            .unwrap()
            .set_times(t)
            .unwrap();
        let mk = |path: &Path| Candidate {
            key: path.to_string_lossy().into_owned(),
            path: Some(path.to_path_buf()),
            bytes: None,
            kind: Kind::Codex,
            mtime: 0,
            size: 0,
        };
        let hash = prepare(mk(&plain)).unwrap().hash;
        assert_eq!(prepare(mk(&zst)).unwrap().hash, hash);

        let e = entry(
            &zst.to_string_lossy(),
            &hash,
            &std::fs::metadata(&zst).unwrap(),
            "done",
        );
        let known: Known = [(e.original_path.as_str(), &e)].into_iter().collect();
        let plan = plan_offload(vec![(zst.clone(), Kind::Codex)], &known, now_ns(), 7);
        assert_eq!(plan.items.len(), 1);
        assert!(plan.reupload.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn offload_never_plans_symlinks_or_hard_links() {
        let dir = tempfile::tempdir().unwrap();
        let (target, _) = old_transcript(dir.path(), "target.jsonl");
        let link = dir.path().join("link.jsonl");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let (hard_a, hard_a_e) = old_transcript(dir.path(), "hard.jsonl");
        let hard_b = dir.path().join("hard-copy.jsonl");
        std::fs::hard_link(&hard_a, &hard_b).unwrap();
        let link_e = ManifestFile {
            original_path: link.to_string_lossy().into(),
            ..hard_a_e.clone()
        };
        let known: Known = [&hard_a_e, &link_e]
            .iter()
            .map(|e| (e.original_path.as_str(), *e))
            .collect();
        let plan = plan_offload(
            vec![(link, Kind::Claude), (hard_a, Kind::Claude)],
            &known,
            now_ns(),
            7,
        );
        assert!(plan.items.is_empty());
    }

    #[test]
    fn offload_never_considers_subagents_or_opencode() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir
            .path()
            .join("-p")
            .join("11111111-1111-4111-8111-111111111111");
        std::fs::create_dir_all(session.join("subagents")).unwrap();
        std::fs::write(dir.path().join("-p").join("top.jsonl"), "{}\n").unwrap();
        std::fs::write(session.join("subagents").join("agent-x.jsonl"), "{}\n").unwrap();
        let files = offload_files(dir.path(), &dir.path().join("no-codex")).unwrap();
        let names: Vec<_> = files
            .iter()
            .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["top.jsonl"]);
    }

    #[test]
    fn apply_records_first_and_skips_files_changed_since_planning() {
        let dir = tempfile::tempdir().unwrap();
        let (a, a_e) = old_transcript(dir.path(), "a.jsonl");
        let (b, b_e) = old_transcript(dir.path(), "b.jsonl");
        let known: Known = [&a_e, &b_e]
            .iter()
            .map(|e| (e.original_path.as_str(), *e))
            .collect();
        let plan = plan_offload(
            vec![(a.clone(), Kind::Claude), (b.clone(), Kind::Claude)],
            &known,
            now_ns(),
            7,
        );
        assert_eq!(plan.items.len(), 2);
        // An agent writes to `b` after planning.
        std::fs::OpenOptions::new()
            .append(true)
            .open(&b)
            .unwrap()
            .write_all(claude_line("more").as_bytes())
            .unwrap();
        let log = dir.path().join("offloaded.jsonl");
        let (deleted, _) = apply_offload(plan.items, &known, &log).unwrap();
        assert_eq!(deleted, 1);
        assert!(!a.exists() && b.exists());
        let recorded = offloaded_paths(&log).unwrap();
        assert!(recorded.contains(a.to_string_lossy().as_ref()));
        assert!(!recorded.contains(b.to_string_lossy().as_ref()));
    }

    #[test]
    fn apply_refuses_when_the_cloud_copy_changed_or_is_not_parsed() {
        let dir = tempfile::tempdir().unwrap();
        let (a, a_e) = old_transcript(dir.path(), "a.jsonl");
        let known: Known = [(a_e.original_path.as_str(), &a_e)].into_iter().collect();
        let plan = plan_offload(vec![(a.clone(), Kind::Claude)], &known, now_ns(), 7);
        let mut fresh_e = a_e.clone();
        fresh_e.received_hash = "f".repeat(64);
        let fresh: Known = [(fresh_e.original_path.as_str(), &fresh_e)]
            .into_iter()
            .collect();
        let (deleted, _) = apply_offload(plan.items, &fresh, &dir.path().join("log")).unwrap();
        assert_eq!(deleted, 0);
        assert!(a.exists());
    }

    #[test]
    fn fragments_of_offloaded_sessions_are_never_uploaded() {
        let known_e = ManifestFile {
            original_path: "/p/s.jsonl".into(),
            received_hash: "h".into(),
            mtime: 1,
            size: 10,
            parse_state: "done".into(),
        };
        let known: Known = [("/p/s.jsonl", &known_e)].into_iter().collect();
        let offloaded: HashSet<String> = ["/p/s.jsonl".to_string()].into_iter().collect();
        for size in [3, 10_000] {
            let c = Candidate {
                key: "/p/s.jsonl".into(),
                path: None,
                bytes: None,
                kind: Kind::Claude,
                mtime: 99,
                size,
            };
            let mut s = Summary::default();
            let work = classify(vec![c], &known, &HashSet::new(), &offloaded, &mut s);
            assert!(work.is_empty(), "fragment of size {size} must not upload");
            assert_eq!(s.warnings.len(), 1);
        }
    }

    #[test]
    fn unconsented_sources_wait() {
        let mk = |kind| Candidate {
            key: String::new(),
            path: None,
            bytes: None,
            kind,
            mtime: 0,
            size: 0,
        };
        let consented: BTreeSet<String> = ["claude".to_string()].into_iter().collect();
        let (kept, waiting) = apply_consent(
            vec![
                mk(Kind::Claude),
                mk(Kind::Codex),
                mk(Kind::Subagents),
                mk(Kind::Codex),
            ],
            &consented,
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(waiting.get("codex"), Some(&2));
        assert_eq!(waiting.get("subagents"), Some(&1));
    }

    #[test]
    fn forgetting_one_offloaded_path_keeps_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("offloaded.jsonl");
        for p in ["/a.jsonl", "/b.jsonl"] {
            record_offloaded(
                &log,
                &Offloaded {
                    path: p.into(),
                    session_id: "s".into(),
                    bytes: 1,
                    at: 1,
                },
            )
            .unwrap();
        }
        let before = std::fs::read_to_string(&log).unwrap();
        forget_offloaded_at(&log, Path::new("/a.jsonl")).unwrap();
        let after = std::fs::read_to_string(&log).unwrap();
        assert_eq!(after, before.lines().nth(1).unwrap().to_string() + "\n");
        assert!(offloaded_paths(&dir.path().join("missing"))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_held_lock_refuses_a_second_holder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sync.lock");
        let first = try_lock_at(&path).unwrap();
        assert!(first.is_some());
        #[cfg(unix)]
        assert!(try_lock_at(&path).unwrap().is_none());
        drop(first);
        assert!(try_lock_at(&path).unwrap().is_some());
    }

    #[test]
    fn userinfo_never_leaves() {
        assert_eq!(
            strip_userinfo("https://u:tok@github.com/a/b.git"),
            "https://github.com/a/b.git"
        );
        assert_eq!(
            strip_userinfo("git@github.com:a/b.git"),
            "git@github.com:a/b.git"
        );
        assert_eq!(strip_userinfo("https://github.com"), "https://github.com");
    }

    #[test]
    fn cwd_comes_from_each_format() {
        assert_eq!(
            line_cwd(r#"{"type":"user","cwd":"/p"}"#).as_deref(),
            Some("/p")
        );
        assert_eq!(
            line_cwd(r#"{"type":"session_meta","payload":{"cwd":"/q"}}"#).as_deref(),
            Some("/q")
        );
        assert_eq!(
            line_cwd(r#"{"opencode_session":{"directory":"/r"}}"#).as_deref(),
            Some("/r")
        );
        assert_eq!(line_cwd(r#"{"type":"user"}"#), None);
    }

    #[test]
    fn fingerprint_of_a_real_repo_and_of_nothing() {
        assert!(compute_fingerprint(Path::new("/definitely/not/here")).is_none());
        assert!(compute_fingerprint(Path::new("relative/dir")).is_none());
        let dir = tempfile::tempdir().unwrap();
        assert!(compute_fingerprint(dir.path()).is_none(), "not a repo");
        let g = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .output()
                .unwrap()
        };
        g(&["init", "-q"]);
        g(&["commit", "-q", "--allow-empty", "-m", "root"]);
        g(&[
            "remote",
            "add",
            "origin",
            "https://u:tok@example.com/a/b.git",
        ]);
        let f = compute_fingerprint(dir.path()).unwrap();
        assert_eq!(f.root_commit.as_deref().map(str::len), Some(40));
        assert_eq!(f.remotes, vec!["https://example.com/a/b.git"]);
    }

    #[test]
    fn dropped_content_is_counted() {
        let raw = concat!(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"Read","input":{"file_path":"/x/.env"}}]}}"#,
            "\n",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"A=1"}]}}"#,
            "\n"
        );
        let p = prepare_text(
            Candidate {
                key: "k".into(),
                path: None,
                bytes: None,
                kind: Kind::Claude,
                mtime: 0,
                size: 0,
            },
            raw,
            false,
        )
        .unwrap();
        assert_eq!(p.dropped, 1);
    }

    #[test]
    fn dry_run_hits_never_carry_the_secret() {
        let dir = tempfile::tempdir().unwrap();
        let secret = "ghp_aB3dE5fG7hJ9kL2mN4pQ6rS8tU0vW1xY2zA4";
        let path = dir.path().join("s.jsonl");
        std::fs::write(&path, claude_line(&format!("token {secret}"))).unwrap();
        let p = prepare(Candidate {
            key: "k".into(),
            path: Some(path),
            bytes: None,
            kind: Kind::Claude,
            mtime: 0,
            size: 0,
        })
        .unwrap();
        assert!(!p.hits.is_empty());
        for masks in p.hits.values() {
            for m in masks {
                assert!(!m.contains(&secret[4..]), "{m}");
            }
        }
        let body = zstd::decode_all(&p.compressed[..]).unwrap();
        assert!(!String::from_utf8(body).unwrap().contains(secret));
    }

    #[test]
    fn paths_are_header_safe() {
        assert_eq!(percent_encode("/a b/ç%.jsonl"), "/a%20b/%C3%A7%25.jsonl");
    }
}
