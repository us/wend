//! `wend sync` and `wend offload`: what leaves the machine, and when local
//! transcripts may be deleted. Everything here is client-side and open, so
//! anyone can read exactly what is uploaded.
//!
//! The decisions (what to upload, what consent allows, what may be deleted)
//! are plain functions over local data, so they are tested without a server;
//! `sync` and `offload` only add the HTTP calls and the prompts.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{IsTerminal, Read, Seek, Write};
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

pub(crate) mod one;

/// The server refuses bigger uploads.
const MAX_UPLOAD: usize = 64 << 20;
/// The server refuses (413) transcripts that decompress to more than this.
/// Keep equal to the server cap.
const MAX_TRANSCRIPT: i64 = 512 << 20;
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
    /// The account's fork session ids (forks made by `wend resume`).
    #[serde(default)]
    forks: Vec<String>,
}

#[derive(Deserialize, Clone)]
pub(crate) struct ManifestFile {
    original_path: String,
    received_hash: String,
    mtime: i64,
    size: i64,
    #[serde(default)]
    parse_state: String,
    /// The cloud's copy is in a backup that passed a restore. A server that
    /// does not say so has no such backup.
    #[serde(default)]
    backed_up: bool,
    /// No fingerprint yet and never checked: prepared once even if unchanged.
    #[serde(default)]
    fingerprint_missing: bool,
    /// No recorded folder yet and never checked: prepared once, and the
    /// stat update sends it with `x-wend-cwd-checked: 1`.
    #[serde(default)]
    cwd_missing: bool,
}

impl Candidate {
    /// What it takes in memory while a batch is prepared. The size of an
    /// opencode session is not in bytes; its export is at hand.
    fn weight(&self) -> i64 {
        // What a `.gz` unpacks to is unknown: one at a time.
        if self.path.as_deref().is_some_and(is_gz) {
            return BATCH_BYTES;
        }
        let bytes = self.bytes.as_ref().map_or(self.size, |b| b.len() as i64);
        bytes.max(1 << 20)
    }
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

/// A Claude Code transcript the person gzipped.
fn is_gz(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "gz")
}

/// A `.jsonl.gz` goes up under its plain name, so it stays the one session
/// (and the one deletion) the cloud knows.
fn gz_candidates(paths: Vec<PathBuf>, kind: Kind, out: &mut Vec<Candidate>) {
    let from = out.len();
    file_candidates(paths, kind, out);
    for c in &mut out[from..] {
        if let Some(path) = &c.path {
            c.key = path.with_extension("").to_string_lossy().into_owned();
        }
    }
}

/// Claude Code, subagent and Codex transcripts on disk, and how many
/// compressed Claude Code files (subagents included) were skipped.
fn gather_files(
    projects: &Path,
    codex: &Path,
    include_compressed: bool,
) -> Result<(Vec<Candidate>, usize)> {
    let mut out = Vec::new();
    file_candidates(index::discover_top_level(projects)?, Kind::Claude, &mut out);
    let (subagents, gz) = index::discover_subagents(projects)?;
    file_candidates(subagents, Kind::Subagents, &mut out);
    file_candidates(index::discover_codex(codex)?, Kind::Codex, &mut out);
    let top = index::discover_compressed(projects)?;
    if !include_compressed {
        return Ok((out, gz.len() + top.len()));
    }
    gz_candidates(top, Kind::Claude, &mut out);
    gz_candidates(gz, Kind::Subagents, &mut out);
    Ok((out, 0))
}

/// opencode sessions changed since the manifest. With `export` false they are
/// only counted (no message is read): used while the user has not consented.
fn opencode_changed(
    db: Option<&Path>,
    known: &Known,
    export: bool,
) -> Result<(Vec<Candidate>, usize)> {
    let Some(db) = db else {
        return Ok((Vec::new(), 0));
    };
    let changed = std::cell::Cell::new(0usize);
    let keep = |id: &str, updated: i64, size: i64| {
        let key = index::opencode::opencode_file_path(id);
        let is_changed = known.get(key.as_str()).is_none_or(|m| {
            m.mtime != updated.saturating_mul(1_000_000)
                || m.size != size
                || m.fingerprint_missing
                || m.cwd_missing
        });
        if is_changed {
            changed.set(changed.get() + 1);
        }
        is_changed && export
    };
    let exports = index::opencode::export_sessions(db, &keep)?;
    let out = exports.into_iter().map(opencode_candidate).collect();
    Ok((out, changed.get()))
}

fn opencode_candidate(e: index::opencode::Export) -> Candidate {
    Candidate {
        key: index::opencode::opencode_file_path(&e.id),
        path: None,
        mtime: e.time_updated.saturating_mul(1_000_000),
        size: e.size,
        bytes: Some(e.bytes),
        kind: Kind::Opencode,
    }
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
        } else if known.get(c.key.as_str()).is_some_and(|m| {
            (m.mtime == c.mtime && m.size == c.size && !m.fingerprint_missing && !m.cwd_missing)
                // A copy packed before the cloud's one was written must not
                // replace it. Whole seconds: not every gzip keeps more.
                || (c.path.as_deref().is_some_and(is_gz)
                    && c.mtime / 1_000_000_000 < m.mtime / 1_000_000_000)
        }) {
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
    /// The session's first recorded working directory, as written.
    cwd: Option<String>,
    /// Lines blanked because a fork inherited them.
    blanked: usize,
    /// A blanked line carried an identity: the upload is `x-wend-partial`,
    /// it cannot be resumed elsewhere, and offload keeps the file.
    partial: bool,
    /// Offload's re-upload: no fingerprint headers, and the server keeps the
    /// previous row's fingerprint (`x-wend-keep-fingerprint: 1`).
    keep_fingerprint: bool,
    /// What a `.jsonl.gz` unpacked to, before scrubbing.
    unpacked: Option<i64>,
}

#[derive(Clone)]
pub(crate) struct Fingerprint {
    pub(crate) root_commit: Option<String>,
    pub(crate) remotes: Vec<String>,
}

/// Scrub a whole transcript line by line (from its first line, so the
/// scrubber sees every tool call before its result), hash and compress it.
fn prepare(mut c: Candidate, inh: &Inherited) -> Result<Prepared> {
    let mut unpacked = None;
    let raw = match (c.bytes.take(), &c.path) {
        (Some(b), _) => b,
        (None, Some(path)) => {
            let mut b = Vec::new();
            let reader = rollout_reader(path, std::fs::File::open(path)?)?;
            if is_gz(path) {
                reader.take(MAX_TRANSCRIPT as u64 + 1).read_to_end(&mut b)?;
                if b.len() as i64 > MAX_TRANSCRIPT {
                    return Err(UnpacksTooLarge(c).into());
                }
                unpacked = Some(b.len() as i64);
            } else {
                { reader }.read_to_end(&mut b)?;
            }
            b
        }
        (None, None) => bail!("nothing to read for {}", c.key),
    };
    let raw = match String::from_utf8(raw) {
        Ok(s) => s,
        // A line cut inside a letter (a crash, a full disk) costs that line, not the session.
        Err(e) => {
            // It is left empty: the scrubber can only judge a whole record.
            let s = String::from_utf8_lossy(e.as_bytes());
            let whole = |l: &str| serde_json::from_str::<serde_json::Value>(l).is_ok();
            if !s.lines().any(whole) {
                bail!("no line of it can be read");
            }
            // Its result on a later line could not be judged without the call.
            let calls = |l: &&str| l.contains("tool_use\"") || l.contains("_call\"");
            if s.lines().filter(|l| !whole(l)).any(|l| calls(&l)) {
                bail!("a tool call in it is torn");
            }
            s.split_inclusive('\n')
                .map(|l| if whole(l) { l } else { "\n" })
                .collect()
        }
    };
    let p = prepare_text(c, &raw, true, inh)?;
    Ok(Prepared { unpacked, ..p })
}

/// Every upload (sync, background sync, offload's re-upload) goes through
/// here: the fork guard and the blanking of inherited lines run before
/// scrubbing, on the raw local text.
fn prepare_text(
    c: Candidate,
    raw: &str,
    with_fingerprint: bool,
    inh: &Inherited,
) -> Result<Prepared> {
    if !inh.forks.is_empty() {
        let id = index::session_id_of(c.kind.source(), &c.key, raw);
        if inh.forks.contains(&id) && !inh.sessions.contains(&id) {
            return Err(ForeignFork(c.key).into());
        }
    }
    let (blanked_text, blanked, partial) = inh.blank(raw, c.kind, &c.key)?;
    let raw = blanked_text.as_deref().unwrap_or(raw);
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
        cwd,
        candidate: c,
        hash,
        raw_len: out.len(),
        compressed,
        hits,
        dropped,
        blanked,
        partial,
        keep_fingerprint: false,
        unpacked: None,
    })
}

/// A `.jsonl.gz` that holds less than the cloud's copy is from before the last
/// turns, whatever its mtime says (a copy or a restore makes it new). It must
/// not replace them.
fn refuse_shorter(p: Prepared, known: &Known) -> Result<Prepared> {
    let shorter = known
        .get(p.candidate.key.as_str())
        .is_some_and(|m| m.received_hash != p.hash && p.unpacked.is_some_and(|len| len < m.size));
    if shorter {
        return Err(Shorter(p.candidate.key).into());
    }
    Ok(p)
}

#[derive(Debug)]
struct Shorter(String);

impl std::fmt::Display for Shorter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}.gz holds less than the cloud's copy; the cloud's copy stays",
            self.0
        )
    }
}

impl std::error::Error for Shorter {}

/// A `.jsonl.gz` that holds more than the cloud takes: only unpacking it
/// tells, so it is counted like any other file too large.
struct UnpacksTooLarge(Candidate);

impl std::fmt::Debug for UnpacksTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl std::fmt::Display for UnpacksTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is too large for the cloud", self.0.key)
    }
}

impl std::error::Error for UnpacksTooLarge {}

// ---------- inherited lines (forks) ----------

/// A fork's file on a machine whose ledger does not know it (for example a
/// `~/.claude` copied without the ledger): never uploaded from here.
#[derive(Debug)]
pub(crate) struct ForeignFork(String);

impl std::fmt::Display for ForeignFork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: this fork was copied from another machine; resume it on the machine that made it",
            self.0
        )
    }
}

impl std::error::Error for ForeignFork {}

/// Claude Code record types that carry settings, not conversation: they
/// never enter the ledger, so one fork cannot mark other sessions partial.
pub(crate) const SETTINGS_TYPES: [&str; 6] = [
    "atis-latch",
    "mode",
    "permission-mode",
    "isolation-latch",
    "tools-used",
    "data-flow-incomplete",
];

/// Keys a fork rewrites; dropped before hashing so a line hashes the same
/// in the origin, the fork and any copy the agent makes under another id.
const VOLATILE_KEYS: [&str; 4] = ["cwd", "sessionId", "session_id", "thread_id"];

/// The ledger hash of one transcript line: SHA-256 of the JSON with the
/// volatile keys removed at any depth and keys sorted, or of the line as is
/// when it is not JSON. `None` for an empty line.
pub(crate) fn line_hash(line: &str) -> Option<String> {
    hash_line(line, false)
}

/// A Codex line's second ledger hash: as [`line_hash`], with the top-level
/// `timestamp` removed too, because Codex restamps every line it copies into
/// a forked rollout. Only compared in such derived rollouts, so repeated
/// events in the forker's own files never collide. `None` for non-JSON.
pub(crate) fn loose_hash(line: &str) -> Option<String> {
    hash_line(line, true)
}

fn hash_line(line: &str, drop_timestamp: bool) -> Option<String> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.trim().is_empty() {
        return None;
    }
    let canon = match serde_json::from_str::<serde_json::Value>(line) {
        Ok(mut v) => {
            if drop_timestamp {
                v.as_object_mut()?.remove("timestamp");
            }
            serde_json::to_string(&canonical(v)).ok()?
        }
        Err(_) if drop_timestamp => return None,
        Err(_) => line.to_string(),
    };
    Some(format!("{:x}", Sha256::digest(canon.as_bytes())))
}

/// Every `session_meta.payload.forked_from_id` in a Codex rollout.
fn forked_from_ids(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| l.contains("forked_from_id"))
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v.get("type").and_then(|t| t.as_str()) == Some("session_meta"))
        .filter_map(|v| {
            v.pointer("/payload/forked_from_id")
                .and_then(|i| i.as_str())
                .map(str::to_string)
        })
        .collect()
}

fn canonical(v: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Object(m) => {
            let sorted: BTreeMap<String, Value> = m
                .into_iter()
                .filter(|(k, _)| !VOLATILE_KEYS.contains(&k.as_str()))
                .map(|(k, v)| (k, canonical(v)))
                .collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(a) => Value::Array(a.into_iter().map(canonical).collect()),
        other => other,
    }
}

/// The local ledger (`inherited.jsonl`) and the manifest's fork ids, loaded
/// once per run under the sync lock.
#[derive(Default)]
pub(crate) struct Inherited {
    hashes: HashSet<String>,
    /// Codex hashes without the top-level timestamp ([`loose_hash`]).
    loose: HashSet<String>,
    /// Fork session ids this machine made.
    sessions: HashSet<String>,
    /// The account's fork session ids, from the manifest.
    forks: HashSet<String>,
    /// Codex rollouts already found to descend from a fork made here.
    derived_ids: HashSet<String>,
    /// Where to follow a Codex `forked_from_id` chain through local rollouts.
    codex_root: Option<PathBuf>,
    rollouts: OnceLock<Vec<PathBuf>>,
    /// The ledger file, where newly found derived rollouts are recorded.
    ledger: Option<PathBuf>,
    /// Derived rollouts found in this run; the lock also orders their writes.
    found: Mutex<HashSet<String>>,
}

#[derive(Serialize, Deserialize, Default)]
struct LedgerEntry {
    session: String,
    hashes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    loose: Vec<String>,
    /// A Codex rollout descending from a fork made here (no hashes): its
    /// descendants match through it even once its file is gone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    derived: bool,
}

impl Inherited {
    /// A missing ledger is empty; an unreadable one is an error (failing
    /// open would upload a teammate's lines).
    fn load(path: &Path, forks: &[String]) -> Result<Inherited> {
        let mut inh = Inherited {
            forks: forks.iter().cloned().collect(),
            ledger: Some(path.to_path_buf()),
            ..Default::default()
        };
        let raw = match std::fs::read_to_string(path) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(inh),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        // A last line without its newline was never completed, so its fork
        // was never published: ignored.
        for line in raw
            .split_inclusive('\n')
            .filter(|l| l.ends_with('\n') && !l.trim().is_empty())
        {
            let e: LedgerEntry = serde_json::from_str(line)
                .with_context(|| format!("corrupt line in {}", path.display()))?;
            if e.derived {
                inh.derived_ids.insert(e.session);
            } else {
                inh.sessions.insert(e.session);
            }
            inh.hashes.extend(e.hashes);
            inh.loose.extend(e.loose);
        }
        Ok(inh)
    }

    /// Does this Codex rollout descend from a fork made here? Its
    /// `forked_from_id` chain, followed through local rollouts, reaches a
    /// ledgered fork id.
    /// Returns the intermediate rollout ids the chain went through (empty
    /// when the file's own parent is known), or `None` when not derived.
    fn derived(&self, text: &str) -> Option<Vec<String>> {
        let mut todo: Vec<(String, Vec<String>)> = forked_from_ids(text)
            .into_iter()
            .map(|id| (id, Vec::new()))
            .collect();
        let mut seen = HashSet::new();
        while let Some((id, via)) = todo.pop() {
            if self.sessions.contains(&id)
                || self.derived_ids.contains(&id)
                || self.found.lock().is_ok_and(|f| f.contains(&id))
            {
                return Some(via);
            }
            if !seen.insert(id.clone()) || seen.len() > 64 {
                continue;
            }
            for path in self.rollouts().iter().filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().contains(id.as_str()))
            }) {
                let mut parent = String::new();
                let read = std::fs::File::open(path)
                    .and_then(|f| rollout_reader(path, f))
                    .and_then(|mut r| r.read_to_string(&mut parent));
                if read.is_ok() {
                    let mut next = via.clone();
                    next.push(id.clone());
                    todo.extend(
                        forked_from_ids(&parent)
                            .into_iter()
                            .map(|p| (p, next.clone())),
                    );
                }
            }
        }
        None
    }

    /// Record a derived rollout's own id in the ledger (fsynced), once.
    fn record_derived(&self, id: &str) -> Result<()> {
        if self.derived_ids.contains(id) || self.sessions.contains(id) {
            return Ok(());
        }
        let mut found = self
            .found
            .lock()
            .map_err(|_| anyhow::anyhow!("ledger lock poisoned"))?;
        if found.contains(id) {
            return Ok(());
        }
        if let Some(path) = &self.ledger {
            record_entry(
                path,
                &LedgerEntry {
                    session: id.to_string(),
                    derived: true,
                    ..Default::default()
                },
            )?;
        }
        found.insert(id.to_string());
        Ok(())
    }

    fn rollouts(&self) -> &[PathBuf] {
        self.rollouts.get_or_init(|| {
            self.codex_root
                .as_deref()
                .and_then(|r| index::discover_codex(r).ok())
                .unwrap_or_default()
        })
    }

    /// Replace every line whose hash is in the ledger by an empty line (line
    /// numbers stay). Returns the new text (`None` when nothing changed), how
    /// many lines were blanked, and whether one of them carried an identity
    /// (a Claude Code `uuid`, or any line of another source).
    fn blank(&self, raw: &str, kind: Kind, key: &str) -> Result<(Option<String>, usize, bool)> {
        if self.hashes.is_empty() {
            return Ok((None, 0, false));
        }
        let chain = (kind == Kind::Codex && !self.loose.is_empty())
            .then(|| self.derived(raw))
            .flatten();
        let derived = chain.is_some();
        // Every id on the chain, so a later-deleted intermediate never breaks
        // a descendant's check.
        for id in chain.into_iter().flatten() {
            self.record_derived(&id)?;
        }
        if derived {
            self.record_derived(&index::session_id_of("codex", key, raw))?;
        }
        let mut out = String::with_capacity(raw.len());
        let (mut n, mut partial) = (0, false);
        for line in raw.split_inclusive('\n') {
            let body = line.strip_suffix('\n').unwrap_or(line);
            if line_hash(body).is_some_and(|h| self.hashes.contains(&h))
                || (derived && loose_hash(body).is_some_and(|h| self.loose.contains(&h)))
            {
                n += 1;
                partial |= kind.source() != "claude"
                    || serde_json::from_str::<serde_json::Value>(body)
                        .is_ok_and(|v| v.get("uuid").is_some());
                out.push_str(&line[body.len()..]);
            } else {
                out.push_str(line);
            }
        }
        Ok(((n > 0).then_some(out), n, partial))
    }
}

/// Append one fork's inherited hashes to the ledger, fsynced (and its folder
/// too when the file is new) before the transcript is published.
pub(crate) fn record_inherited(
    session: &str,
    hashes: Vec<String>,
    loose: Vec<String>,
) -> Result<()> {
    record_inherited_at(&state_path("inherited.jsonl")?, session, hashes, loose)
}

fn record_inherited_at(
    path: &Path,
    session: &str,
    hashes: Vec<String>,
    loose: Vec<String>,
) -> Result<()> {
    record_entry(
        path,
        &LedgerEntry {
            session: session.to_string(),
            hashes,
            loose,
            derived: false,
        },
    )
}

fn record_entry(path: &Path, entry: &LedgerEntry) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let new = !path.exists();
    let mut opts = std::fs::OpenOptions::new();
    // Read and write, not append: Windows refuses `set_len` on an
    // append-only handle.
    opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    // Drop a line a crash left without its newline, so this one starts clean.
    let mut old = Vec::new();
    f.read_to_end(&mut old)?;
    let keep = old.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1) as u64;
    f.set_len(keep)?;
    f.seek(std::io::SeekFrom::Start(keep))?;
    let mut line = serde_json::to_string(entry)?;
    line.push('\n');
    if let Err(e) = f.write_all(line.as_bytes()).and_then(|_| f.sync_all()) {
        // Back to the old length: a torn entry must not block later loads.
        let _ = f.set_len(keep);
        return Err(e).with_context(|| format!("writing {}", path.display()));
    }
    #[cfg(unix)]
    if new {
        std::fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = new;
    Ok(())
}

/// Load the ledger and the manifest's fork ids.
fn load_inherited(m: &Manifest, dry_run: bool) -> Result<Inherited> {
    open_inherited(
        &state_path("inherited.jsonl")?,
        &m.forks,
        config::codex_sessions_dir().ok(),
        dry_run,
    )
}

/// A dry run never writes the ledger: derived ids it finds stay in memory.
fn open_inherited(
    path: &Path,
    forks: &[String],
    codex_root: Option<PathBuf>,
    dry_run: bool,
) -> Result<Inherited> {
    let mut inh = Inherited::load(path, forks)?;
    inh.codex_root = codex_root;
    if dry_run {
        inh.ledger = None;
    }
    Ok(inh)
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
pub(crate) fn fingerprint(cwd: &str) -> Option<Fingerprint> {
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

pub(crate) fn git(dir: &Path, args: &[&str]) -> Option<String> {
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

pub(crate) fn compute_fingerprint(dir: &Path) -> Option<Fingerprint> {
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
    // `origin` first, then the others sorted. NUL-separated, so a URL with
    // spaces stays whole.
    let top = git(dir, &["rev-parse", "--show-toplevel"])
        .map(|t| PathBuf::from(t.trim_end_matches(['\n', '\r'])))
        .unwrap_or_else(|| dir.to_path_buf());
    let remotes: Vec<String> = git(dir, &["config", "-z", "--get-regexp", r"^remote\..*\.url$"])
        .map(|r| {
            let mut v: Vec<(bool, String)> = r
                .split('\0')
                .filter_map(|entry| {
                    let (key, url) = entry.split_once('\n')?;
                    let name = key.strip_prefix("remote.")?.strip_suffix(".url")?;
                    let url = resolve_local(&top, url);
                    Some((
                        name != "origin",
                        wend_core::scrub::text(&strip_userinfo(&url)).0,
                    ))
                })
                .collect();
            v.sort();
            let mut out: Vec<String> = Vec::new();
            for (_, u) in v {
                if !out.contains(&u) {
                    out.push(u);
                }
            }
            out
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

/// A relative local-path remote (`../origin`), resolved against the
/// repository root as git does, so two checkouts with different `../origin`
/// repositories never match. URLs and scp forms are returned unchanged.
fn resolve_local(top: &Path, url: &str) -> String {
    let scp = url
        .split_once(':')
        .is_some_and(|(left, _)| left.len() > 1 && !left.contains(['/', '\\']));
    if url.is_empty() || url.contains("://") || scp || Path::new(url).is_absolute() {
        return url.to_string();
    }
    let joined = top.join(url);
    plain_path(&std::fs::canonicalize(&joined).unwrap_or(joined))
}

/// A path as text, without the verbatim prefix Windows' canonical paths
/// carry (`\\?\C:\x` -> `C:\x`), the way git and people write it.
pub(crate) fn plain_path(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if cfg!(windows) && rest.get(1..2) == Some(":") => rest.to_string(),
        _ => s,
    }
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
pub(crate) struct Lock(#[allow(dead_code)] std::fs::File);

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

/// The sync lock, waiting up to `secs` for a running sync or offload.
pub(crate) fn lock_wait(secs: u64) -> Result<Lock> {
    let path = state_path("sync.lock")?;
    let start = Instant::now();
    loop {
        if let Some(l) = try_lock_at(&path)? {
            return Ok(l);
        }
        if start.elapsed().as_secs() >= secs {
            bail!("a wend sync or offload is still running; try again in a minute");
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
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
    /// Lines left out because a fork inherited them.
    blanked: usize,
    /// Uploaded sessions the cloud could not index (`parse_state` failed).
    unindexed: usize,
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
        if self.blanked > 0 {
            out.push(format!(
                "{} lines inherited from teammates' sessions left out",
                self.blanked
            ));
        }
        if self.unindexed > 0 {
            out.push(format!(
                "{} uploaded sessions could not be indexed by the cloud",
                self.unindexed
            ));
        }
        if self.gz_skipped > 0 {
            out.push(format!(
                "{} compressed transcripts (.jsonl.gz) skipped; to upload them: wend sync --include-compressed",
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

pub fn sync(dry_run: bool, yes: bool, background: bool, include_compressed: bool) -> Result<()> {
    if background {
        return sync_background();
    }
    let start = Instant::now();
    let client = Client::load()?;
    let _lock = lock_or_bail()?;
    let mode = Mode::Interactive { dry_run, yes };
    let summary = run(&client, mode, include_compressed)?;
    for w in &summary.warnings {
        eprintln!("warning: {}", crate::render::safe(w));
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
    let lines = match run(&client, Mode::Background, false) {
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
        log.push_str(&crate::render::safe(&l));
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

pub(crate) fn server_status(e: &anyhow::Error) -> Option<u16> {
    e.downcast_ref::<ServerError>().map(|s| s.status)
}

fn run(client: &Client, mode: Mode, include_compressed: bool) -> Result<Summary> {
    let dry_run = matches!(mode, Mode::Interactive { dry_run: true, .. });
    // A dry run only peeks: it must not count as a sync on the server.
    let peek: &[(&str, &str)] = if dry_run { &[("peek", "1")] } else { &[] };
    let manifest: Manifest = client.get_json("/v1/manifest", peek)?;
    let known = known_files(&manifest);
    let tombstoned: HashSet<&str> = manifest.tombstones.iter().map(String::as_str).collect();
    let offloaded = offloaded_paths(&state_path("offloaded.jsonl")?)?;
    let inh = load_inherited(&manifest, dry_run)?;
    let mut consent = load_consent(client);

    let mut s = Summary {
        unindexed: manifest
            .files
            .iter()
            .filter(|f| f.parse_state == "failed")
            .count(),
        ..Default::default()
    };
    let too_big_log = state_path("too-big.json")?;
    let mut too_big = TooBig::load(&too_big_log);
    let (files, gz) = gather_files(
        &config::projects_dir()?,
        &config::codex_sessions_dir()?,
        include_compressed,
    )?;
    s.gz_skipped = gz;
    let mut work = classify(files, &known, &tombstoned, &offloaded, &mut s);

    // opencode is exported (every message read) only once it may be uploaded
    // or the user asked for a dry run; otherwise its changes are only counted.
    let opencode_ok = consent.sources.contains(Kind::Opencode.name());
    let oc_db = config::opencode_db_path()?;
    let (oc, oc_changed) = opencode_changed(oc_db.as_deref(), &known, opencode_ok || dry_run)?;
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
            // Consenting a new source widens what leaves this machine: only
            // a person at a terminal may do it, `--yes` or not.
            Mode::Interactive { yes: true, .. } => {
                crate::require_terminal("wend sync --yes")?;
                true
            }
            Mode::Interactive { .. } => confirm_sources(&pending)?,
        };
        if granted {
            consent
                .sources
                .extend(pending.keys().map(|k| k.name().to_string()));
            save_consent(&consent)?;
            if pending.contains_key(&Kind::Opencode) && !opencode_ok {
                let (oc, _) = opencode_changed(oc_db.as_deref(), &known, true)?;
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

    // Too large for the cloud: by size before reading, or found so before
    // with this very size and mtime (never scrubbed and sent again).
    let (work, oversized): (Vec<Candidate>, Vec<Candidate>) = work
        .into_iter()
        .partition(|c| c.size <= MAX_TRANSCRIPT && !too_big.holds(c));
    for c in &oversized {
        too_large(&mut s, &mut too_big, c);
    }
    // Rows still missing a folder that this run will not prepare (the file
    // is gone, offloaded, on another machine, or held back) are marked
    // checked without one, so they never block a folder share.
    let preparing: HashSet<&str> = work.iter().map(|c| c.key.as_str()).collect();
    if !dry_run {
        for f in manifest
            .files
            .iter()
            .filter(|f| f.cwd_missing && !preparing.contains(f.original_path.as_str()))
        {
            mark_checked(client, f, &mut s)?;
        }
    }
    // Scrub in parallel, upload in order; one batch (by bytes) in memory at a time.
    let mut iter = work.into_iter().peekable();
    while iter.peek().is_some() {
        let mut chunk: Vec<Candidate> = Vec::new();
        let mut budget = 0i64;
        while let Some(c) = iter.next_if(|c| chunk.is_empty() || budget + c.weight() <= BATCH_BYTES)
        {
            budget += c.weight();
            chunk.push(c);
        }
        let prepared: Vec<(String, Result<Prepared>)> = chunk
            .into_par_iter()
            .map(|c| {
                let key = c.key.clone();
                let p = prepare(c, &inh).and_then(|p| refuse_shorter(p, &known));
                (key, p)
            })
            .collect();
        for (key, p) in prepared {
            let p = match p {
                Ok(p) => p,
                Err(e) => {
                    if let Some(big) = e.downcast_ref::<UnpacksTooLarge>() {
                        too_large(&mut s, &mut too_big, &big.0);
                    } else if e.is::<ForeignFork>() {
                        s.warnings.push(e.to_string());
                    } else if e.is::<Shorter>() {
                        s.unchanged += 1;
                        s.warnings.push(e.to_string());
                    } else {
                        s.failed += 1;
                        s.warnings.push(format!("skipped {key}: {e:#}"));
                    }
                    // Its folder cannot be read: marked checked, so one
                    // unreadable file never blocks a folder share.
                    if let Some(f) = known
                        .get(key.as_str())
                        .filter(|f| f.cwd_missing && !dry_run)
                    {
                        mark_checked(client, f, &mut s)?;
                    }
                    continue;
                }
            };
            for (rule, masks) in &p.hits {
                *s.redactions.entry(rule.clone()).or_default() += masks.len();
            }
            s.dropped += p.dropped;
            s.blanked += p.blanked;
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
            upload_one(client, &known, p, &mut s, &mut too_big)?;
        }
    }
    if !dry_run {
        too_big.save(&too_big_log)?;
    }
    Ok(s)
}

/// Transcripts the cloud is known to refuse as too large, with the size and
/// mtime they had then (`too-big.json`). While those are unchanged the file
/// is not read, scrubbed or sent again; any write to it tries once more.
#[derive(Default, Serialize, Deserialize)]
struct TooBig {
    files: BTreeMap<String, (i64, i64)>,
    #[serde(skip)]
    changed: bool,
}

impl TooBig {
    fn load(path: &Path) -> TooBig {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn holds(&self, c: &Candidate) -> bool {
        self.files.get(&c.key) == Some(&(c.mtime, c.size))
    }

    fn record(&mut self, c: &Candidate) {
        if !self.holds(c) {
            self.files.insert(c.key.clone(), (c.mtime, c.size));
            self.changed = true;
        }
    }

    fn save(&self, path: &Path) -> Result<()> {
        if self.changed {
            write_private(path, serde_json::to_string(self)?.as_bytes())?;
        }
        Ok(())
    }
}

/// One transcript too large for the cloud: counted apart from failures (it
/// never makes sync fail), said once per run, and remembered.
fn too_large(s: &mut Summary, too_big: &mut TooBig, c: &Candidate) {
    s.too_big += 1;
    s.warnings
        .push(format!("{} is too large for the cloud", c.key));
    too_big.record(c);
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

fn upload_one(
    client: &Client,
    known: &Known,
    p: Prepared,
    s: &mut Summary,
    too_big: &mut TooBig,
) -> Result<()> {
    let key = p.candidate.key.clone();
    if known
        .get(key.as_str())
        .is_some_and(|m| m.received_hash == p.hash)
    {
        let backfill_cwd = known.get(key.as_str()).is_some_and(|m| m.cwd_missing);
        match client.patch_stat(&key, &p, backfill_cwd) {
            Ok(()) => {
                s.stat_only += 1;
                return Ok(());
            }
            // Hash no longer stored (replaced or deleted): upload it.
            Err(e) if server_status(&e) == Some(409) => {}
            Err(e) => return Err(e),
        }
    }
    if p.compressed.len() > MAX_UPLOAD || p.raw_len as i64 > MAX_TRANSCRIPT {
        too_large(s, too_big, &p.candidate);
        return Ok(());
    }
    match client.upload(&key, &p) {
        Ok(()) => {
            s.uploaded += 1;
            s.bytes_raw += p.raw_len;
            s.bytes_sent += p.compressed.len();
        }
        Err(e) if server_status(&e) == Some(409) => s.deleted_in_cloud += 1,
        // The server's cap: too large, not a failure.
        Err(e) if server_status(&e) == Some(413) => too_large(s, too_big, &p.candidate),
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

/// Fingerprint and partial headers, the same on uploads and stat updates.
fn meta_headers(
    mut req: ureq::RequestBuilder<ureq::typestate::WithBody>,
    p: &Prepared,
) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
    if let Some(f) = &p.fingerprint {
        if let Some(root) = &f.root_commit {
            req = req.header("x-wend-root-commit", root);
        }
        if !f.remotes.is_empty() {
            req = req.header("x-wend-remotes", remotes_header(&f.remotes));
        }
    }
    if p.partial {
        req = req.header("x-wend-partial", "1");
    }
    if p.keep_fingerprint {
        req = req.header("x-wend-keep-fingerprint", "1");
    }
    req
}

/// The folder uploads send: canonical when it still exists (symlinks
/// resolved, Windows verbatim prefix stripped), lexical otherwise; `None`
/// when [`wend_core::paths::normalize_cwd`] refuses it.
pub(crate) fn upload_cwd(cwd: &str) -> Option<String> {
    let resolved = std::fs::canonicalize(cwd).ok().map(|c| plain_path(&c));
    wend_core::paths::normalize_cwd(resolved.as_deref().unwrap_or(cwd))
}

/// Folders longer than this are not sent.
const MAX_CWD: usize = 4096;

/// `x-wend-cwd` for `cwd` already normalized, when it fits.
fn with_cwd(
    req: ureq::RequestBuilder<ureq::typestate::WithBody>,
    cwd: Option<String>,
) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
    match cwd
        .map(|c| percent_encode(&c))
        .filter(|c| c.len() <= MAX_CWD)
    {
        Some(c) => req.header("x-wend-cwd", c),
        None => req,
    }
}

impl Client {
    fn upload(&self, path: &str, p: &Prepared) -> Result<()> {
        let req = self
            .upload_agent
            .put(self.url("/v1/uploads"))
            .header("Authorization", self.auth())
            .header("x-wend-machine", &self.machine)
            .header("x-wend-source", p.candidate.kind.source())
            .header("x-wend-path", percent_encode(path))
            .header("x-wend-hash", &p.hash)
            .header("x-wend-mtime", p.candidate.mtime.to_string())
            .header("x-wend-size", p.candidate.size.to_string())
            .header("x-wend-ruleset", RULESET_VERSION.to_string());
        let req = with_cwd(req, p.cwd.as_deref().and_then(upload_cwd));
        let resp = meta_headers(req, p)
            .send(&p.compressed[..])
            .map_err(|e| self.unreachable(e))?;
        json_or_error::<serde_json::Value>(resp).map(|_| ())
    }

    /// `backfill_cwd`: the row has no folder and was never checked. Sent
    /// once, lexically normalized only (never resolved against today's
    /// symlinks), with `x-wend-cwd-checked: 1` even when there is none.
    fn patch_stat(&self, path: &str, p: &Prepared, backfill_cwd: bool) -> Result<()> {
        let req = self
            .agent
            .patch(self.url("/v1/uploads/stat"))
            .header("Authorization", self.auth())
            .header("x-wend-machine", &self.machine);
        let resp = stat_headers(req, p, backfill_cwd)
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

/// [`Client::mark_cwd_checked`]; a 409 (replaced or deleted meanwhile) is
/// nothing to mark, other server refusals are warnings.
fn mark_checked(client: &Client, f: &ManifestFile, s: &mut Summary) -> Result<()> {
    match client.mark_cwd_checked(f) {
        Err(e) if server_status(&e) == Some(409) => Ok(()),
        Err(e) if server_status(&e).is_some_and(|st| st != 401) => {
            s.warnings
                .push(format!("{} not marked checked: {e:#}", f.original_path));
            Ok(())
        }
        other => other,
    }
}

impl Client {
    /// A checked-only stat update for a row whose file this run will not
    /// prepare: path and the manifest's hash, `x-wend-cwd-checked: 1`, no
    /// folder, and no mtime or size (which is how the server tells it from
    /// a stat change).
    fn mark_cwd_checked(&self, f: &ManifestFile) -> Result<()> {
        let resp = self
            .agent
            .patch(self.url("/v1/uploads/stat"))
            .header("Authorization", self.auth())
            .header("x-wend-machine", &self.machine)
            .header("x-wend-cwd-checked", "1")
            .send_json(serde_json::json!({
                "original_path": f.original_path,
                "hash": f.received_hash,
            }))
            .map_err(|e| self.unreachable(e))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            json_or_error::<serde_json::Value>(resp).map(|_| ())
        }
    }
}

/// A stat update's headers: fingerprint and partial as uploads, plus the
/// once-only folder backfill (lexical only, with `x-wend-cwd-checked: 1`).
fn stat_headers(
    req: ureq::RequestBuilder<ureq::typestate::WithBody>,
    p: &Prepared,
    backfill_cwd: bool,
) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
    let req = if backfill_cwd {
        with_cwd(
            req.header("x-wend-cwd-checked", "1"),
            p.cwd.as_deref().and_then(wend_core::paths::normalize_cwd),
        )
    } else {
        req
    };
    meta_headers(req, p)
}

/// Each remote percent-encoded, commas included, joined with `,`: the server
/// splits on `,` before decoding.
fn remotes_header(remotes: &[String]) -> String {
    remotes
        .iter()
        .map(|r| percent_encode(r).replace(',', "%2C"))
        .collect::<Vec<_>>()
        .join(",")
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

/// The first upload of a machine that was set up over SSH: it goes on after
/// the connection ends, and says how it went in the sync log.
pub(crate) fn spawn_first_upload() -> Result<()> {
    let path = state_path("sync.log")?;
    write_private(&path, b"")?;
    let log = std::fs::OpenOptions::new().append(true).open(&path)?;
    std::process::Command::new(std::env::current_exe()?)
        .args(["sync", "--yes"])
        // To the account it was just connected to, like the background sync.
        .env_remove("WEND_TOKEN")
        .env_remove("WEND_SERVER")
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()
        .context("the upload did not start")?;
    Ok(())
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
    /// Kept only because their cloud copy is in no proven backup.
    no_backup: usize,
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
/// same stat, whose freshly scrubbed hash equals the cloud's, and whose cloud
/// copy is in a proven backup: after the deletion it is the only one.
fn plan_offload(
    files: Vec<(PathBuf, Kind)>,
    known: &Known,
    inh: &Inherited,
    now_ns: i64,
    days: u32,
) -> OffloadPlan {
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
        // A foreign fork (the guard) or a file with inherited lines is kept:
        // the cloud copy has blanks where the teammate's turns were.
        // No fingerprint: the directory recorded now may be another repo or
        // gone; the server carries the previous row's fingerprint forward.
        let Ok(mut p) = prepare_text(candidate, &raw, false, inh) else {
            continue;
        };
        if p.blanked > 0 {
            continue;
        }
        if p.hash != entry.received_hash {
            p.keep_fingerprint = true;
            plan.reupload.push(p);
            continue;
        }
        if !entry.backed_up {
            plan.no_backup += 1;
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
/// held, parsed and backed up, by the cloud (`fresh` manifest). Each deletion is recorded in
/// `log` before the file goes, so a later write to the path is recognised as
/// a fragment even if the process dies right after the unlink.
fn apply_offload(items: Vec<OffloadItem>, fresh: &Known, log: &Path) -> Result<(usize, u64)> {
    let (mut deleted, mut freed) = (0usize, 0u64);
    for item in items {
        let key = item.path.to_string_lossy().into_owned();
        let held = fresh.get(key.as_str()).is_some_and(|m| {
            m.parse_state == "done" && m.backed_up && m.received_hash == item.received_hash
        });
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
    let inh = load_inherited(&manifest, dry_run)?;
    let plan = plan_offload(files, &known, &inh, now_ns, older_than_days);

    let mut reuploaded = 0;
    if !dry_run {
        for p in &plan.reupload {
            match client.upload(&p.candidate.key, p) {
                Ok(()) => reuploaded += 1,
                Err(e) => eprintln!(
                    "{}",
                    crate::render::safe(&format!(
                        "warning: {} not re-uploaded: {e:#}",
                        p.candidate.key
                    ))
                ),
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
    if plan.no_backup > 0 {
        println!(
            "{} transcripts have no proven backup in the cloud yet, so they stay here",
            plan.no_backup
        );
    }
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
            backed_up: true,
            fingerprint_missing: false,
            cwd_missing: false,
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
            &Inherited::default(),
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
        let plan = plan_offload(files, &known, &Inherited::default(), now_ns(), 7);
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
        let hash = prepare(mk(&plain), &Inherited::default()).unwrap().hash;
        assert_eq!(prepare(mk(&zst), &Inherited::default()).unwrap().hash, hash);

        let e = entry(
            &zst.to_string_lossy(),
            &hash,
            &std::fs::metadata(&zst).unwrap(),
            "done",
        );
        let known: Known = [(e.original_path.as_str(), &e)].into_iter().collect();
        let plan = plan_offload(
            vec![(zst.clone(), Kind::Codex)],
            &known,
            &Inherited::default(),
            now_ns(),
            7,
        );
        assert_eq!(plan.items.len(), 1);
        assert!(plan.reupload.is_empty());
    }

    #[test]
    fn offload_never_considers_a_gzipped_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("-p");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(project.join("a.jsonl.gz"), "x").unwrap();
        let files = offload_files(dir.path(), &dir.path().join("codex")).unwrap();
        assert!(files.is_empty());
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
            &Inherited::default(),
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
            &Inherited::default(),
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
        let plan = plan_offload(
            vec![(a.clone(), Kind::Claude)],
            &known,
            &Inherited::default(),
            now_ns(),
            7,
        );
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
    fn nothing_is_deleted_without_a_proven_backup() {
        // As a server answers that does not know the field.
        let old: ManifestFile = serde_json::from_str(
            r#"{"original_path":"/p","received_hash":"h","mtime":1,"size":1,"parse_state":"done"}"#,
        )
        .unwrap();
        assert!(!old.backed_up);

        let dir = tempfile::tempdir().unwrap();
        let (a, yes) = old_transcript(dir.path(), "a.jsonl");
        let no = ManifestFile {
            backed_up: false,
            ..yes.clone()
        };
        let plan = |e: &ManifestFile| {
            let known: Known = [(e.original_path.as_str(), e)].into_iter().collect();
            plan_offload(
                vec![(a.clone(), Kind::Claude)],
                &known,
                &Inherited::default(),
                now_ns(),
                7,
            )
        };
        let refused = plan(&no);
        assert!(refused.items.is_empty());
        assert_eq!(refused.no_backup, 1);

        // Backed up when planned, not any more right before the deletion.
        let fresh: Known = [(no.original_path.as_str(), &no)].into_iter().collect();
        let log = dir.path().join("log");
        let (deleted, _) = apply_offload(plan(&yes).items, &fresh, &log).unwrap();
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
            backed_up: true,
            fingerprint_missing: false,
            cwd_missing: false,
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
        // A child forked by a parallel test holds a copy of the descriptor
        // until it execs, so the release can take a moment to show.
        let again = (0..100).any(|_| {
            let got = try_lock_at(&path).unwrap().is_some();
            if !got {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            got
        });
        assert!(again);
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
        // `origin` first, then the others sorted.
        g(&["remote", "add", "aaa", "git@example.com:z/fork.git"]);
        let f = compute_fingerprint(dir.path()).unwrap();
        assert_eq!(
            f.remotes,
            vec!["https://example.com/a/b.git", "git@example.com:z/fork.git"]
        );
        assert_eq!(
            wend_core::remote::normalize_set(&f.remotes),
            vec!["example.com/a/b", "example.com/z/fork"]
        );
    }

    #[test]
    fn remotes_keep_spaces_and_relative_paths_resolve_per_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let checkout = |parent: &str| {
            let repo = dir.path().join(parent).join("repo");
            std::fs::create_dir_all(dir.path().join(parent).join("origin")).unwrap();
            std::fs::create_dir_all(&repo).unwrap();
            let g = |args: &[&str]| {
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args(args)
                    .env("GIT_AUTHOR_NAME", "t")
                    .env("GIT_AUTHOR_EMAIL", "t@t")
                    .env("GIT_COMMITTER_NAME", "t")
                    .env("GIT_COMMITTER_EMAIL", "t@t")
                    .output()
                    .unwrap()
            };
            g(&["init", "-q"]);
            g(&["remote", "add", "mirror", "/srv/Git Mirrors/public.git"]);
            g(&["remote", "add", "origin", "../origin"]);
            repo
        };
        let (a, b) = (checkout("a"), checkout("b"));
        let fa = compute_fingerprint(&a).unwrap();
        let fb = compute_fingerprint(&b).unwrap();
        let origin_a = plain_path(&std::fs::canonicalize(dir.path().join("a/origin")).unwrap());
        assert_eq!(fa.remotes.len(), 2, "{:?}", fa.remotes);
        assert_eq!(fa.remotes[0], origin_a, "origin first, resolved");
        assert!(!origin_a.starts_with(r"\\?\"), "{origin_a}");
        // Git for Windows may store `/srv/...` as `C:/srv/...`; either way
        // the path with a space stays whole.
        assert!(
            fa.remotes[1].ends_with("/srv/Git Mirrors/public.git"),
            "{:?}",
            fa.remotes
        );
        assert_ne!(
            wend_core::remote::normalize_set(&fa.remotes),
            wend_core::remote::normalize_set(&fb.remotes)
        );
        // From a subdirectory the same: relative to the repository root.
        std::fs::create_dir(a.join("sub")).unwrap();
        assert_eq!(
            compute_fingerprint(&a.join("sub")).unwrap().remotes,
            fa.remotes
        );
        assert_eq!(resolve_local(&a, "git@h:o/r"), "git@h:o/r");
        assert_eq!(resolve_local(&a, "https://h/o"), "https://h/o");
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
            &Inherited::default(),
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
        let p = prepare(
            Candidate {
                key: "k".into(),
                path: Some(path),
                bytes: None,
                kind: Kind::Claude,
                mtime: 0,
                size: 0,
            },
            &Inherited::default(),
        )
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

    use crate::team::rewrite;
    use crate::team::tests::{claude_origin, codex_origin, FORK};

    fn cand(key: &str, kind: Kind) -> Candidate {
        Candidate {
            key: key.into(),
            path: None,
            bytes: None,
            kind,
            mtime: 0,
            size: 0,
        }
    }

    /// The ledger a fork of `origin` leaves on the machine that made it.
    fn forked(origin: &str, source: &str) -> (String, Inherited) {
        let fork = rewrite(origin, source, FORK, "/home/bob/repo");
        let inh = Inherited {
            hashes: fork.hashes.into_iter().collect(),
            loose: fork.loose.into_iter().collect(),
            sessions: [FORK.to_string()].into_iter().collect(),
            forks: [FORK.to_string()].into_iter().collect(),
            ..Default::default()
        };
        (String::from_utf8(fork.bytes).unwrap(), inh)
    }

    fn uploaded(p: &Prepared) -> String {
        String::from_utf8(zstd::decode_all(&p.compressed[..]).unwrap()).unwrap()
    }

    #[test]
    fn a_broken_byte_does_not_keep_a_session_from_the_cloud() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let mut raw = b"{\"cut\":\"caf\xC3\n".to_vec();
        raw.extend(claude_origin().bytes());
        std::fs::write(&path, &raw).unwrap();
        let candidate = || Candidate {
            kind: Kind::Claude,
            key: "k".into(),
            path: Some(path.clone()),
            bytes: None,
            size: 1,
            mtime: 0,
        };
        let p = prepare(candidate(), &Inherited::default()).unwrap();
        let sent = uploaded(&p);
        assert!(sent.contains("ordering guarantees"));
        std::fs::write(
            &path,
            [
                b"{\"type\":\"tool_use\",\"input\":\"\xC3\n",
                claude_origin().as_bytes(),
            ]
            .concat(),
        )
        .unwrap();
        let err = prepare(candidate(), &Inherited::default()).err().unwrap();
        assert!(err.to_string().contains("torn"), "{err}");
        // Nothing can tell what a torn line held: it stays here, its place is kept.
        assert!(!sent.contains("caf") && sent.starts_with('\n'), "{sent}");
    }

    #[test]
    fn a_fork_uploads_only_the_forkers_turns() {
        let (text, inh) = forked(&claude_origin(), "claude");
        let own = r#"{"type":"user","uuid":"b1","sessionId":"x","message":{"role":"user","content":"bob asks"}}"#;
        let text = format!("{text}{own}\n");
        let key = format!("/p/-home-bob-repo/{FORK}.jsonl");
        let p = prepare_text(cand(&key, Kind::Claude), &text, false, &inh).unwrap();
        let body = uploaded(&p);
        assert_eq!(p.blanked, 3, "title, user, assistant");
        assert!(p.partial, "identity lines were blanked");
        assert!(
            !body.contains("redis")
                && !body.contains("ordering")
                && !body.contains("pick the queue")
        );
        assert!(body.contains("bob asks"));
        assert_eq!(
            body.lines().count(),
            text.lines().count(),
            "line numbers stay"
        );

        // A copy under another id (`claude --resume --fork-session`).
        let copy = text.replace(FORK, "99999999-9999-4999-8999-999999999999");
        let p = prepare_text(cand("/p/copy.jsonl", Kind::Claude), &copy, false, &inh).unwrap();
        assert_eq!(p.blanked, 3);
        assert!(!uploaded(&p).contains("redis"));
    }

    #[test]
    fn a_uuid_less_title_is_blanked_without_marking_the_file_partial() {
        let (text, inh) = forked(&claude_origin(), "claude");
        let title = text.lines().find(|l| l.contains("ai-title")).unwrap();
        let other = format!(
            "{title}\n{}",
            r#"{"type":"user","uuid":"b9","message":{"role":"user","content":"mine"}}"#
        );
        let p = prepare_text(cand("/p/other.jsonl", Kind::Claude), &other, false, &inh).unwrap();
        assert_eq!(p.blanked, 1);
        assert!(!p.partial);
        assert!(!uploaded(&p).contains("pick the queue"));
    }

    #[test]
    fn the_fresh_codex_session_meta_survives_sync() {
        let (text, inh) = forked(&codex_origin(), "codex");
        let p = prepare_text(cand("/c/rollout.jsonl", Kind::Codex), &text, false, &inh).unwrap();
        assert_eq!(p.blanked, 3);
        assert!(p.partial);
        let body = uploaded(&p);
        assert!(!body.contains("redis"));
        let parsed =
            wend_core::parser::codex::parse_codex_reader(std::io::Cursor::new(body.as_bytes()));
        assert_eq!(parsed.session_id.as_deref(), Some(FORK));
        assert_eq!(parsed.cwd.as_deref(), Some("/home/bob/repo"));
    }

    #[test]
    fn an_empty_ledger_changes_nothing() {
        let raw = claude_origin();
        let p = prepare_text(cand("k", Kind::Claude), &raw, false, &Inherited::default()).unwrap();
        assert_eq!((p.blanked, p.partial), (0, false));
    }

    /// 7e: with the ledger gone (a `~/.claude` copied to another machine),
    /// neither sync nor offload uploads the fork's file.
    #[test]
    fn the_fork_guard_holds_for_sync_and_offload() {
        let dir = tempfile::tempdir().unwrap();
        let (text, _) = forked(&claude_origin(), "claude");
        let guard_only = Inherited {
            forks: [FORK.to_string()].into_iter().collect(),
            ..Default::default()
        };
        let path = dir.path().join(format!("{FORK}.jsonl"));
        let key = path.to_string_lossy().into_owned();
        let err = prepare_text(cand(&key, Kind::Claude), &text, false, &guard_only).err();
        assert!(err.is_some_and(|e| e.is::<ForeignFork>()));
        // A Codex fork is recognised by its session_meta, as the index does.
        let (codex, _) = forked(&codex_origin(), "codex");
        let err = prepare_text(
            cand("/c/rollout-x.jsonl", Kind::Codex),
            &codex,
            false,
            &guard_only,
        );
        assert!(err.err().is_some_and(|e| e.is::<ForeignFork>()));

        // Offload: stats match, hash differs, so without the guard it would
        // be queued for re-upload.
        std::fs::write(&path, &text).unwrap();
        let t = std::fs::FileTimes::new()
            .set_modified(SystemTime::now() - std::time::Duration::from_secs(40 * 86_400));
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(t)
            .unwrap();
        let e = entry(
            &key,
            &"0".repeat(64),
            &std::fs::metadata(&path).unwrap(),
            "done",
        );
        let known: Known = [(e.original_path.as_str(), &e)].into_iter().collect();
        let files = || vec![(path.clone(), Kind::Claude)];
        let without = plan_offload(files(), &known, &Inherited::default(), now_ns(), 7);
        assert_eq!(without.reupload.len(), 1, "the case the guard must stop");
        let with = plan_offload(files(), &known, &guard_only, now_ns(), 7);
        assert!(with.items.is_empty() && with.reupload.is_empty());

        // On the machine that made it the file is partial: kept, not offloaded.
        let (_, inh) = forked(&claude_origin(), "claude");
        let own = plan_offload(files(), &known, &inh, now_ns(), 7);
        assert!(own.items.is_empty() && own.reupload.is_empty());
    }

    #[test]
    fn the_ledger_round_trips_and_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wend").join("inherited.jsonl");
        assert!(Inherited::load(&path, &[]).unwrap().hashes.is_empty());
        record_inherited_at(&path, FORK, vec!["h1".into(), "h2".into()], vec![]).unwrap();
        record_inherited_at(&path, "other", vec!["h3".into()], vec!["l3".into()]).unwrap();
        let inh = Inherited::load(&path, &[FORK.to_string()]).unwrap();
        assert_eq!(inh.hashes.len(), 3);
        assert!(inh.loose.contains("l3"));
        assert!(inh.sessions.contains(FORK) && inh.forks.contains(FORK));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(&path, "not json\n").unwrap();
        assert!(Inherited::load(&path, &[]).is_err());
    }

    #[test]
    fn a_torn_last_ledger_line_is_ignored_and_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inherited.jsonl");
        record_inherited_at(&path, FORK, vec!["h1".into()], vec![]).unwrap();
        // A crash mid-append: the fork behind it was never published.
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        f.write_all(br#"{"session":"torn","hashes":["h"#).unwrap();
        let inh = Inherited::load(&path, &[]).unwrap();
        assert!(inh.sessions.contains(FORK) && !inh.sessions.contains("torn"));
        // The next fork appends after the last complete line.
        record_inherited_at(&path, "next", vec!["h2".into()], vec![]).unwrap();
        let inh = Inherited::load(&path, &[]).unwrap();
        assert!(inh.sessions.contains("next") && inh.hashes.contains("h2"));
        assert!(!std::fs::read_to_string(&path).unwrap().contains("torn"));
    }

    /// A Codex rollout as Codex writes a fork of `parent`: its own
    /// session_meta naming `forked_from_id`, then the parent's lines with a
    /// new top-level timestamp each.
    fn codex_copy(parent_text: &str, parent: &str, id: &str) -> String {
        let mut out = format!(
            r#"{{"timestamp":"2026-12-01T09:00:00.000Z","type":"session_meta","payload":{{"id":"{id}","session_id":"{id}","forked_from_id":"{parent}","timestamp":"2026-12-01T09:00:00.000Z","cwd":"/home/bob/repo"}}}}"#
        );
        out.push('\n');
        for (i, l) in parent_text.lines().enumerate() {
            let mut v: serde_json::Value = serde_json::from_str(l).unwrap();
            if v["type"] == "session_meta" {
                continue;
            }
            v["timestamp"] = format!("2026-12-01T09:00:{i:02}.000Z").into();
            out.push_str(&v.to_string());
            out.push('\n');
        }
        out.push_str(r#"{"timestamp":"2026-12-01T09:01:00.000Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"b1","content":[{"type":"text","text":"bob asks"}]}}}"#);
        out.push('\n');
        out
    }

    #[test]
    fn codex_copies_of_a_fork_are_blanked_despite_new_timestamps() {
        let (fork, inh) = forked(&codex_origin(), "codex");
        let g = "22222222-2222-4222-8222-222222222222";
        let copy = codex_copy(&fork, FORK, g);
        let p = prepare_text(cand("/c/g.jsonl", Kind::Codex), &copy, false, &inh).unwrap();
        assert_eq!(p.blanked, 3, "every inherited turn");
        let body = uploaded(&p);
        assert!(!body.contains("redis") && body.contains("bob asks"));

        // A copy of the copy: the chain is followed through local rollouts.
        let dir = tempfile::tempdir().unwrap();
        let day = dir.path().join("2026/12/01");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(
            day.join(format!("rollout-2026-12-01T09-00-00-{g}.jsonl")),
            &copy,
        )
        .unwrap();
        let h = "33333333-3333-4333-8333-333333333333";
        let copy2 = codex_copy(&copy, g, h);
        // The same run already saw `g` derive from the fork.
        let p = prepare_text(cand("/c/h.jsonl", Kind::Codex), &copy2, false, &inh).unwrap();
        assert_eq!(p.blanked, 3, "found earlier in this run");
        let (_, fresh) = forked(&codex_origin(), "codex");
        let p = prepare_text(cand("/c/h.jsonl", Kind::Codex), &copy2, false, &fresh).unwrap();
        assert_eq!(
            p.blanked, 0,
            "no local parent, nothing recorded: chain unknown"
        );
        let (_, mut inh) = forked(&codex_origin(), "codex");
        inh.codex_root = Some(dir.path().to_path_buf());
        let p = prepare_text(cand("/c/h.jsonl", Kind::Codex), &copy2, false, &inh).unwrap();
        assert_eq!(p.blanked, 3);

        // The intermediate is recorded as derived: once its file is gone, a
        // grandchild still matches through the ledger.
        let ledger = dir.path().join("inherited.jsonl");
        let fork_entry = rewrite(&codex_origin(), "codex", FORK, "/home/bob/repo");
        record_inherited_at(&ledger, FORK, fork_entry.hashes, fork_entry.loose).unwrap();
        let mut inh = Inherited::load(&ledger, &[]).unwrap();
        inh.codex_root = Some(dir.path().to_path_buf());
        let gkey = day.join(format!("rollout-2026-12-01T09-00-00-{g}.jsonl"));
        let p = prepare_text(
            cand(&gkey.to_string_lossy(), Kind::Codex),
            &copy,
            false,
            &inh,
        )
        .unwrap();
        assert_eq!(p.blanked, 3);
        std::fs::remove_file(&gkey).unwrap();
        let mut inh = Inherited::load(&ledger, &[]).unwrap();
        inh.codex_root = Some(dir.path().to_path_buf());
        let p = prepare_text(cand("/c/h.jsonl", Kind::Codex), &copy2, false, &inh).unwrap();
        assert_eq!(p.blanked, 3, "the intermediate's file is gone");
        assert!(!inh.sessions.contains(g), "a derived id is not a fork");

        // Not derived from a fork: timestamps still count.
        let unrelated = codex_copy(&fork, "44444444-4444-4444-8444-444444444444", h);
        let p = prepare_text(cand("/c/u.jsonl", Kind::Codex), &unrelated, false, &inh).unwrap();
        assert_eq!(p.blanked, 0);
    }

    #[test]
    fn offload_keeps_files_with_any_blanked_line() {
        let dir = tempfile::tempdir().unwrap();
        let (text, inh) = forked(&claude_origin(), "claude");
        let title = text.lines().find(|l| l.contains("ai-title")).unwrap();
        let path = dir.path().join("own.jsonl");
        std::fs::write(&path, format!("{title}\n{}", claude_line("mine"))).unwrap();
        let t = std::fs::FileTimes::new()
            .set_modified(SystemTime::now() - std::time::Duration::from_secs(40 * 86_400));
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(t)
            .unwrap();
        let key = path.to_string_lossy().into_owned();
        let raw = std::fs::read_to_string(&path).unwrap();
        let p = prepare_text(cand(&key, Kind::Claude), &raw, false, &inh).unwrap();
        assert_eq!((p.blanked, p.partial), (1, false));
        let e = entry(&key, &p.hash, &std::fs::metadata(&path).unwrap(), "done");
        let known: Known = [(e.original_path.as_str(), &e)].into_iter().collect();
        let plan = plan_offload(
            vec![(path.clone(), Kind::Claude)],
            &known,
            &inh,
            now_ns(),
            7,
        );
        assert!(plan.items.is_empty(), "the blanked title exists only here");
    }

    #[test]
    fn offload_reuploads_send_no_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let g = |args: &[&str]| {
            std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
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
        let path = dir.path().join("s.jsonl");
        let line = serde_json::json!({"type":"user","cwd": repo.to_string_lossy(),"message":{"role":"user","content":"x"}});
        std::fs::write(&path, format!("{line}\n")).unwrap();
        let t = std::fs::FileTimes::new()
            .set_modified(SystemTime::now() - std::time::Duration::from_secs(40 * 86_400));
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(t)
            .unwrap();
        let key = path.to_string_lossy().into_owned();
        let e = entry(
            &key,
            &"0".repeat(64),
            &std::fs::metadata(&path).unwrap(),
            "done",
        );
        let known: Known = [(e.original_path.as_str(), &e)].into_iter().collect();
        let plan = plan_offload(
            vec![(path, Kind::Claude)],
            &known,
            &Inherited::default(),
            now_ns(),
            7,
        );
        assert_eq!(plan.reupload.len(), 1);
        // Even with a repository at the recorded cwd: no fingerprint headers,
        // and the server is told to keep the previous one.
        let headers = |p: &Prepared| {
            meta_headers(ureq::Agent::new_with_defaults().put("http://localhost/"), p)
                .headers_ref()
                .unwrap()
                .clone()
        };
        let h = headers(&plan.reupload[0]);
        assert_eq!(h.get("x-wend-keep-fingerprint").unwrap(), "1");
        for absent in ["x-wend-root-commit", "x-wend-remotes", "x-wend-partial"] {
            assert!(h.get(absent).is_none(), "{absent}");
        }
        // An ordinary sync of the same file sends its fingerprint, never the
        // keep header.
        let raw = std::fs::read_to_string(&plan.reupload[0].candidate.key).unwrap();
        let synced = prepare_text(
            cand(&plan.reupload[0].candidate.key, Kind::Claude),
            &raw,
            true,
            &Inherited::default(),
        )
        .unwrap();
        let h = headers(&synced);
        assert!(h.get("x-wend-keep-fingerprint").is_none());
        assert!(h.get("x-wend-root-commit").is_some());
    }

    /// The fork, an intermediate Codex copy `g` of it (as a rollout file
    /// under the returned root) and a copy `h` of that, with the ledger.
    fn codex_chain(dir: &Path) -> (PathBuf, PathBuf, String) {
        let (fork, _) = forked(&codex_origin(), "codex");
        let g = "22222222-2222-4222-8222-222222222222";
        let h = "33333333-3333-4333-8333-333333333333";
        let copy = codex_copy(&fork, FORK, g);
        let day = dir.join("2026/12/01");
        std::fs::create_dir_all(&day).unwrap();
        let gpath = day.join(format!("rollout-2026-12-01T09-00-00-{g}.jsonl"));
        std::fs::write(&gpath, &copy).unwrap();
        let ledger = dir.join("inherited.jsonl");
        let f = rewrite(&codex_origin(), "codex", FORK, "/home/bob/repo");
        record_inherited_at(&ledger, FORK, f.hashes, f.loose).unwrap();
        (ledger, gpath, codex_copy(&copy, g, h))
    }

    #[test]
    fn every_id_on_a_codex_chain_is_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let (ledger, gpath, grandchild) = codex_chain(dir.path());
        let root = Some(dir.path().to_path_buf());
        let inh = open_inherited(&ledger, &[], root.clone(), false).unwrap();
        let p = prepare_text(cand("/c/h.jsonl", Kind::Codex), &grandchild, false, &inh).unwrap();
        assert_eq!(p.blanked, 3);
        // The intermediate goes, the grandchild changes, sync runs again.
        std::fs::remove_file(&gpath).unwrap();
        let changed = format!(
            "{grandchild}{}\n",
            r#"{"timestamp":"2026-12-02T00:00:00.000Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"b2","content":[{"type":"text","text":"later"}]}}}"#
        );
        let inh = open_inherited(&ledger, &[], root, false).unwrap();
        let p = prepare_text(cand("/c/h.jsonl", Kind::Codex), &changed, false, &inh).unwrap();
        assert_eq!(p.blanked, 3, "still blanked through the recorded chain");
        assert!(uploaded(&p).contains("later"));
    }

    #[test]
    fn dry_runs_never_write_the_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let (ledger, _, grandchild) = codex_chain(dir.path());
        let before = std::fs::read(&ledger).unwrap();
        let root = Some(dir.path().to_path_buf());
        let inh = open_inherited(&ledger, &[], root.clone(), true).unwrap();
        let p = prepare_text(cand("/c/h.jsonl", Kind::Codex), &grandchild, false, &inh).unwrap();
        assert_eq!(p.blanked, 3, "found in memory");
        assert_eq!(std::fs::read(&ledger).unwrap(), before);
        let again = open_inherited(&ledger, &[], root, false).unwrap();
        assert!(again.derived_ids.is_empty());
    }

    #[test]
    fn remotes_header_encodes_commas_inside_a_remote() {
        let h = remotes_header(&["https://h/a,b".into(), "git@h:c/d%".into()]);
        assert_eq!(h, "https://h/a%2Cb,git@h:c/d%25");
        assert_eq!(h.split(',').count(), 2);
    }

    #[test]
    fn unchanged_files_without_a_fingerprint_are_prepared_once() {
        let mk = |missing| ManifestFile {
            original_path: "/p/s.jsonl".into(),
            received_hash: "h".into(),
            mtime: 1,
            size: 10,
            parse_state: "done".into(),
            backed_up: true,
            fingerprint_missing: missing,
            cwd_missing: false,
        };
        for (missing, work) in [(false, 0), (true, 1)] {
            let e = mk(missing);
            let known: Known = [("/p/s.jsonl", &e)].into_iter().collect();
            let c = Candidate {
                mtime: 1,
                size: 10,
                ..cand("/p/s.jsonl", Kind::Claude)
            };
            let mut s = Summary::default();
            let out = classify(vec![c], &known, &HashSet::new(), &HashSet::new(), &mut s);
            assert_eq!(out.len(), work);
        }
    }

    #[test]
    fn the_first_recorded_folder_is_the_sessions_folder() {
        let raw = concat!(
            r#"{"type":"user","cwd":"/w/proj","message":{"role":"user","content":"start"}}"#,
            "\n",
            r#"{"type":"user","cwd":"/w/proj/sub","message":{"role":"user","content":"cd sub"}}"#,
            "\n",
        );
        let p = prepare_text(cand("k", Kind::Claude), raw, true, &Inherited::default()).unwrap();
        assert_eq!(p.cwd.as_deref(), Some("/w/proj"));
        // Offload's re-upload sends none (the server keeps it).
        let p = prepare_text(cand("k", Kind::Claude), raw, false, &Inherited::default()).unwrap();
        assert_eq!(p.cwd, None);
    }

    #[test]
    fn folders_are_canonical_when_they_exist_and_lexical_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap().join("real");
        std::fs::create_dir(&real).unwrap();
        let real_s = plain_path(&real);
        assert_eq!(
            upload_cwd(&format!("{real_s}/")).as_deref(),
            wend_core::paths::normalize_cwd(&real_s).as_deref()
        );
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert_eq!(
                upload_cwd(&link.to_string_lossy()),
                wend_core::paths::normalize_cwd(&real_s),
                "symlinks resolved"
            );
            assert_eq!(
                upload_cwd("/definitely/gone//proj/").as_deref(),
                Some("/definitely/gone/proj"),
                "lexical when gone"
            );
            assert_eq!(upload_cwd("/definitely/gone/../etc"), None);
        }
        assert_eq!(upload_cwd("relative/dir"), None);
    }

    #[test]
    fn the_folder_backfill_is_lexical_and_says_it_checked() {
        let headers = |p: &Prepared, backfill: bool| {
            stat_headers(
                ureq::Agent::new_with_defaults().patch("http://localhost/"),
                p,
                backfill,
            )
            .headers_ref()
            .unwrap()
            .clone()
        };
        let dir = tempfile::tempdir().unwrap();
        let real = plain_path(&std::fs::canonicalize(dir.path()).unwrap());
        let mut p =
            prepare_text(cand("k", Kind::Claude), "{}\n", true, &Inherited::default()).unwrap();
        // A folder reached through `..`-free but unresolved spelling: the
        // backfill sends it as written, normalized, never resolved today.
        p.cwd = Some(format!("{real}//sub/"));
        let h = headers(&p, true);
        assert_eq!(h.get("x-wend-cwd-checked").unwrap(), "1");
        let sent = h.get("x-wend-cwd").unwrap().to_str().unwrap().to_string();
        assert_eq!(
            Some(sent),
            wend_core::paths::normalize_cwd(&format!("{real}/sub")).map(|c| percent_encode(&c))
        );
        // No folder recorded: the attempt is still marked.
        p.cwd = None;
        let h = headers(&p, true);
        assert_eq!(h.get("x-wend-cwd-checked").unwrap(), "1");
        assert!(h.get("x-wend-cwd").is_none());
        // Rows that have one get neither.
        let h = headers(&p, false);
        assert!(h.get("x-wend-cwd-checked").is_none() && h.get("x-wend-cwd").is_none());
    }

    #[test]
    fn opencode_sessions_uploaded_without_their_part_rows_go_up_again_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("opencode.db");
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(
                "CREATE TABLE session_v2(id TEXT, directory TEXT, title TEXT, time_created INTEGER, time_updated INTEGER, time_compacting INTEGER);
                 CREATE TABLE session_message(id TEXT, session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, data TEXT);
                 CREATE TABLE session_part(message_id TEXT, session_id TEXT, ordinal INTEGER, data TEXT);
                 INSERT INTO session_v2 VALUES ('plain','/p','t',1,5,NULL), ('rows','/p','t',1,5,NULL);
                 INSERT INTO session_message VALUES ('m','rows','assistant',1,2,'{\"content\":[]}');
                 INSERT INTO session_part VALUES ('m','rows',0,'{\"type\":\"text\",\"text\":\"the answer\"}');",
            )
            .unwrap();
        let entry = |id: &str, size| ManifestFile {
            original_path: index::opencode::opencode_file_path(id),
            received_hash: "h".into(),
            mtime: 5_000_000,
            size,
            parse_state: "done".into(),
            backed_up: true,
            fingerprint_missing: false,
            cwd_missing: false,
        };
        // An older wend sent both with size 0.
        for (size, changed) in [(0, 1), (1, 0)] {
            let (plain, rows) = (entry("plain", 0), entry("rows", size));
            let known: Known = [&plain, &rows]
                .into_iter()
                .map(|f| (f.original_path.as_str(), f))
                .collect();
            let (out, n) = opencode_changed(Some(&db), &known, true).unwrap();
            assert_eq!((out.len(), n), (changed, changed));
            assert!(out.iter().all(|c| c.key.ends_with("rows") && c.size == 1));
        }
        // A batch counts the bytes of an export, not its rows.
        let big = Candidate {
            size: 1,
            bytes: Some(vec![0; 3 << 20]),
            ..cand("opencode:x", Kind::Opencode)
        };
        assert_eq!(big.weight(), 3 << 20);
    }

    #[test]
    fn unchanged_files_without_a_folder_are_prepared_once() {
        let e = ManifestFile {
            original_path: "/p/s.jsonl".into(),
            received_hash: "h".into(),
            mtime: 1,
            size: 10,
            parse_state: "done".into(),
            backed_up: true,
            fingerprint_missing: false,
            cwd_missing: true,
        };
        let known: Known = [("/p/s.jsonl", &e)].into_iter().collect();
        let c = Candidate {
            mtime: 1,
            size: 10,
            ..cand("/p/s.jsonl", Kind::Claude)
        };
        let mut s = Summary::default();
        assert_eq!(
            classify(vec![c], &known, &HashSet::new(), &HashSet::new(), &mut s).len(),
            1
        );
    }

    #[test]
    fn a_too_large_transcript_is_skipped_until_it_changes_and_never_offloaded() {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut e) = old_transcript(dir.path(), "big.jsonl");
        let meta = std::fs::metadata(&path).unwrap();
        let c = Candidate {
            mtime: mtime_ns(&meta),
            size: meta.len() as i64,
            ..cand(&path.to_string_lossy(), Kind::Claude)
        };
        let mut tb = TooBig::default();
        let mut s = Summary::default();
        too_large(&mut s, &mut tb, &c);
        assert_eq!(s.too_big, 1);
        assert_eq!(
            s.warnings,
            vec![format!("{} is too large for the cloud", c.key)]
        );
        assert!(tb.holds(&c));
        let log = dir.path().join("too-big.json");
        tb.save(&log).unwrap();
        let tb = TooBig::load(&log);
        assert!(tb.holds(&c), "kept across runs");
        assert!(
            !tb.holds(&Candidate {
                size: c.size + 1,
                ..cand(&c.key, Kind::Claude)
            }),
            "a changed file is tried again"
        );
        // Never offloaded: with no cloud row, or a row of an older, smaller
        // version, offload plans nothing for it.
        let none: Known = HashMap::new();
        let plan = plan_offload(
            vec![(path.clone(), Kind::Claude)],
            &none,
            &Inherited::default(),
            now_ns(),
            7,
        );
        assert!(plan.items.is_empty() && plan.reupload.is_empty());
        e.size -= 1;
        let known: Known = [(e.original_path.as_str(), &e)].into_iter().collect();
        let plan = plan_offload(
            vec![(path, Kind::Claude)],
            &known,
            &Inherited::default(),
            now_ns(),
            7,
        );
        assert!(plan.items.is_empty() && plan.reupload.is_empty());
    }

    #[test]
    fn the_summary_says_too_large_and_unindexed() {
        let s = Summary {
            too_big: 2,
            failed: 0,
            unindexed: 3,
            ..Default::default()
        };
        let lines = s.lines(false, 0.0).join("\n");
        assert!(lines.contains("2 too large, 0 unreadable"), "{lines}");
        assert!(lines.contains("3 uploaded sessions could not be indexed by the cloud"));
        assert!(!Summary::default()
            .lines(false, 0.0)
            .join("\n")
            .contains("could not be indexed"));
    }

    #[test]
    fn paths_are_header_safe() {
        assert_eq!(percent_encode("/a b/ç%.jsonl"), "/a%20b/%C3%A7%25.jsonl");
    }
}
