//! Indexing: discover session files (Claude Code, Codex) and the opencode
//! database, assemble them, and write them into the [`Store`] idempotently.

use crate::error::Result;
use crate::model::{
    BoundaryRecord, BridgeRecord, MessageRecord, Routed, TitleUpdate, WorktreeRecord,
};
use crate::parser::codex::{parse_codex_file, CodexFile};
use crate::parser::parse_file;
use crate::store::{FileStat, Store};
use crate::why::{is_injected_text, is_meta_text, text_of, without_paste_tags};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub mod opencode;

/// Characters kept when a session is titled by its first typed prompt.
const TITLE_CHARS: usize = 200;

/// A fully parsed session ready to persist.
#[derive(Debug)]
pub struct AssembledSession {
    pub session_id: String,
    pub source_kind: String,
    pub file_path: String,
    pub project_path: Option<String>,
    pub project_name: Option<String>,
    pub git_branch: Option<String>,
    pub first_ts: Option<i64>,
    pub last_ts: Option<i64>,
    pub ai_title: Option<String>,
    pub custom_title: Option<String>,
    pub title: String,
    pub has_compaction: bool,
    pub messages: Vec<MessageRecord>,
    /// Messages still in the file that `messages` leaves out on purpose.
    pub superseded: Vec<MessageRecord>,
    pub boundaries: Vec<BoundaryRecord>,
    pub worktrees: Vec<WorktreeRecord>,
    pub bridges: Vec<BridgeRecord>,
    pub file_mtime_ns: i64,
    pub file_size: i64,
}

/// Where to find each agent product's history. Missing directories are not an
/// error: that product is simply not installed.
#[derive(Debug, Clone)]
pub struct Sources<'a> {
    pub claude: &'a Path,
    pub codex: &'a Path,
    pub opencode_db: Option<&'a Path>,
}

/// Outcome of an indexing run.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct IndexStats {
    pub files_seen: usize,
    pub indexed: usize,
    pub skipped_unchanged: usize,
    pub parse_skipped_lines: usize,
    /// Files that could not be read to their end; the index keeps what it had.
    pub unreadable: usize,
}

impl std::ops::AddAssign for IndexStats {
    fn add_assign(&mut self, o: Self) {
        self.files_seen += o.files_seen;
        self.indexed += o.indexed;
        self.skipped_unchanged += o.skipped_unchanged;
        self.parse_skipped_lines += o.parse_skipped_lines;
        self.unreadable += o.unreadable;
    }
}

/// Assemble a parsed file into a persistable session.
pub fn assemble(
    parsed: crate::parser::ParsedFile,
    file_path: String,
    session_id: String,
    stat: FileStat,
    fallback_name: Option<String>,
) -> AssembledSession {
    let mut messages = Vec::new();
    let mut boundaries = Vec::new();
    let mut worktrees = Vec::new();
    let mut bridges = Vec::new();
    let mut ai_title: Option<String> = None;
    let mut custom_title: Option<String> = None;
    let mut first_ts: Option<i64> = None;
    let mut last_ts: Option<i64> = None;
    let mut cwd: Option<String> = None;
    let mut first_typed: Option<String> = None;

    let mut track = |ts: Option<i64>| {
        if let Some(ts) = ts {
            first_ts = Some(first_ts.map_or(ts, |f: i64| f.min(ts)));
            last_ts = Some(last_ts.map_or(ts, |l: i64| l.max(ts)));
        }
    };

    for (_line, rec) in parsed.records {
        match rec {
            Routed::Message(m) => {
                track(m.ts);
                if cwd.is_none() {
                    if let Some(c) = &m.cwd {
                        cwd = Some(c.clone());
                    }
                }
                if first_typed.is_none() {
                    first_typed = typed_title(&m);
                }
                messages.push(m);
            }
            Routed::Boundary(b) => {
                track(b.ts);
                boundaries.push(b);
            }
            Routed::Worktree(w) => worktrees.push(w),
            Routed::Bridge(b) => bridges.push(b),
            Routed::Title(TitleUpdate::Ai(t)) => ai_title = Some(t),
            Routed::Title(TitleUpdate::Custom(t)) => custom_title = Some(t),
            Routed::Skip => {}
        }
    }

    let has_compaction = !boundaries.is_empty();
    let project_path = cwd;
    // Prefer the cwd basename; fall back to the (encoded) project dir name so a
    // session with no cwd line still has a non-empty project label (spec §0).
    let project_name = project_path
        .as_ref()
        .and_then(|p| {
            Path::new(p)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .or(fallback_name);
    // Claude Code writes no title line for a headless or short session: it is
    // named by the first thing the user typed. Only `title` gets it, so search
    // still ranks those words as the message they are, not as a title.
    let title = custom_title
        .clone()
        .or_else(|| ai_title.clone())
        .or(first_typed)
        .unwrap_or_default();

    AssembledSession {
        session_id,
        source_kind: "claude".to_string(),
        file_path,
        project_path,
        project_name,
        git_branch: None,
        first_ts,
        last_ts,
        ai_title,
        custom_title,
        title,
        has_compaction,
        messages,
        superseded: Vec::new(),
        boundaries,
        worktrees,
        bridges,
        file_mtime_ns: stat.mtime_ns,
        file_size: stat.size,
    }
}

/// The title a Claude Code message gives its session: its text on one line,
/// capped, when the user typed it. Harness text, slash commands, a subagent's
/// prompt and a message with no words of its own give none.
pub(crate) fn typed_title(m: &MessageRecord) -> Option<String> {
    if m.rec_type != "user" || m.is_meta || m.is_sidechain || m.is_compact_summary {
        return None;
    }
    let text = text_of(&m.blocks);
    if is_meta_text(&text) || is_injected_text(&text) {
        return None;
    }
    let text = without_paste_tags(&text);
    let mut t = text.trim_start();
    while t.starts_with("[Image") {
        t = t.split_once(']')?.1.trim_start();
    }
    let t = one_line(t, TITLE_CHARS);
    (!t.is_empty() && !t.starts_with('<') && !t.starts_with("[Request interrupted")).then_some(t)
}

/// A Claude Code transcript's session id: the file name without `.jsonl` /
/// `.jsonl.gz`.
fn claude_session_id(path: &Path) -> String {
    let plain = match path.extension() {
        Some(e) if e == "gz" => path.with_extension(""),
        _ => path.to_path_buf(),
    };
    plain
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A Codex rollout's id when no `session_meta` names one: the file name
/// without `.jsonl` / `.jsonl.zst`.
fn codex_name_session_id(file_path: &str) -> String {
    let name = Path::new(file_path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = name.strip_suffix(".zst").unwrap_or(&name);
    name.strip_suffix(".jsonl").unwrap_or(name).to_string()
}

/// The session id the index gives a transcript of `source` (`claude`,
/// `codex`, `opencode`) at `file_path` with this text, so other code (the
/// sync fork guard) never disagrees with the index.
pub fn session_id_of(source: &str, file_path: &str, text: &str) -> String {
    match source {
        "codex" => crate::parser::codex::meta_session_id(text)
            .unwrap_or_else(|| codex_name_session_id(file_path)),
        "opencode" => file_path
            .strip_prefix("opencode:")
            .unwrap_or(file_path)
            .to_string(),
        _ => claude_session_id(Path::new(file_path)),
    }
}

/// Discover top-level session files: `projects_dir/<encoded>/<session>.jsonl`.
/// Single-level only: files under `<session>/subagents` etc. are NOT included.
pub fn discover_top_level(projects_dir: &Path) -> Result<Vec<PathBuf>> {
    top_level(projects_dir, |p| {
        p.extension().is_some_and(|e| e == "jsonl")
    })
}

/// The top-level session files that exist only compressed (`.jsonl.gz`).
pub fn discover_compressed(projects_dir: &Path) -> Result<Vec<PathBuf>> {
    top_level(projects_dir, only_compressed)
}

/// `x.jsonl.gz` with no `x.jsonl` next to it, so one session is never listed
/// twice.
fn only_compressed(p: &Path) -> bool {
    p.to_string_lossy().ends_with(".jsonl.gz") && !p.with_extension("").exists()
}

/// The project folders to read, each real folder once, and the other paths
/// that lead to one of them as (other, read). A link loses to the folder it
/// points to, and of two links the first by name wins.
fn project_dirs(projects_dir: &Path) -> (Vec<PathBuf>, Vec<(PathBuf, PathBuf)>) {
    let mut all: Vec<(bool, PathBuf)> = std::fs::read_dir(projects_dir)
        .into_iter()
        .flatten() // missing dir → nothing to index
        .flatten()
        .map(|e| (e.file_type().is_ok_and(|t| t.is_symlink()), e.path()))
        // False for a link to nowhere or to itself.
        .filter(|(_, p)| p.is_dir())
        .collect();
    all.sort();
    let mut seen = std::collections::HashMap::new();
    let (mut read, mut others) = (Vec::new(), Vec::new());
    for (_, dir) in all {
        let real = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        match seen.get(&real) {
            Some(first) => others.push((dir, PathBuf::clone(first))),
            None => {
                seen.insert(real, dir.clone());
                read.push(dir);
            }
        }
    }
    (read, others)
}

fn top_level(projects_dir: &Path, wanted: impl Fn(&Path) -> bool) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for pdir in project_dirs(projects_dir).0 {
        let Ok(files) = std::fs::read_dir(&pdir) else {
            continue;
        };
        for f in files.flatten() {
            let fp = f.path();
            if fp.is_file() && wanted(&fp) {
                out.push(fp);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Subagent transcripts: `projects_dir/<encoded>/<session>/subagents/**/agent-*.jsonl`.
/// Returns the plain files and the ones that exist only compressed
/// (`.jsonl.gz`).
pub fn discover_subagents(projects_dir: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let mut out = Vec::new();
    let mut gz = Vec::new();
    let mut stack: Vec<PathBuf> = Vec::new();
    for project in project_dirs(projects_dir).0 {
        for session in std::fs::read_dir(project).into_iter().flatten().flatten() {
            let sub = session.path().join("subagents");
            if sub.is_dir() {
                stack.push(sub);
            }
        }
    }
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() && name.starts_with("agent-") {
                if name.ends_with(".jsonl") {
                    out.push(path);
                } else if only_compressed(&path) {
                    gz.push(path);
                }
            }
        }
    }
    out.sort();
    gz.sort();
    Ok((out, gz))
}

/// Index all top-level sessions under `projects_dir` into `store`.
pub fn index_all(store: &mut Store, projects_dir: &Path, incremental: bool) -> Result<IndexStats> {
    index_files(store, discover_top_level(projects_dir)?, incremental)
}

/// Index Claude Code transcript files (session id = file stem, project
/// fallback = parent folder name).
pub fn index_files(
    store: &mut Store,
    paths: Vec<PathBuf>,
    incremental: bool,
) -> Result<IndexStats> {
    index_changed(store, paths, incremental, read_claude, &mut |_, _| {})
}

/// One transcript, parsed and assembled, with how many lines were skipped.
/// `None`: it could not be read to its end.
type Read = Result<Option<(AssembledSession, usize)>>;

fn read_claude(path: &Path, file_path: String, stat: FileStat) -> Read {
    let parsed = parse_file(path)?;
    // The index may hold the whole session from before the file was
    // compressed: a part of it must not replace that.
    if parsed.cut_off {
        tracing::warn!(file = %file_path, "cannot read to the end, not indexed");
        return Ok(None);
    }
    let skipped = parsed.skipped_count();
    Ok(Some((
        assemble(
            parsed,
            file_path,
            claude_session_id(path),
            stat,
            folder_name(path),
        ),
        skipped,
    )))
}

fn read_codex(path: &Path, file_path: String, stat: FileStat) -> Read {
    let parsed = parse_codex_file(path)?;
    let skipped = parsed.skipped_count();
    Ok(Some((
        assemble_codex(parsed, file_path, stat, folder_name(path)),
        skipped,
    )))
}

fn folder_name(path: &Path) -> Option<String> {
    path.parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
}

/// Index the files that changed (all of them unless `incremental`).
///
/// Parsing + assembly run in parallel (`rayon`); the SQLite writes are serial
/// through the single connection. `progress` gets (files done, files to do).
/// A file that cannot be read is counted and left out: one bad file must not
/// keep every other session from being searchable.
fn index_changed(
    store: &mut Store,
    paths: Vec<PathBuf>,
    incremental: bool,
    read: impl Fn(&Path, String, FileStat) -> Read + Sync,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<IndexStats> {
    use rayon::prelude::*;

    let mut stats = IndexStats {
        files_seen: paths.len(),
        ..IndexStats::default()
    };

    // Serial pass: stat each file and drop unchanged ones (incremental).
    let mut worklist: Vec<(PathBuf, String, FileStat)> = Vec::new();
    for path in paths {
        // A file removed since discovery (subagents churn, Codex compresses
        // rollouts in the background) is skipped, not fatal.
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        let stat = FileStat {
            mtime_ns: mtime_ns(&meta),
            size: meta.len() as i64,
        };
        let file_path = path.to_string_lossy().into_owned();
        if incremental {
            if let Some(prev) = store.file_stat(&file_path)? {
                if prev == stat {
                    stats.skipped_unchanged += 1;
                    continue;
                }
            }
        }
        worklist.push((path, file_path, stat));
    }

    // Parallel parse + assemble, serial writes, in chunks so thousands of
    // transcripts are never all held in memory at once.
    let (mut done, total) = (0, worklist.len());
    let mut worklist = worklist.into_iter().peekable();
    while worklist.peek().is_some() {
        progress(done, total);
        let chunk: Vec<_> = worklist.by_ref().take(64).collect();
        done += chunk.len();
        let assembled: Vec<Read> = chunk
            .into_par_iter()
            .map(|(path, file_path, stat)| read(&path, file_path, stat))
            .collect();
        for result in assembled {
            match result {
                Ok(Some((mut session, skipped))) => {
                    stats.parse_skipped_lines += skipped;
                    store.update_session(&mut session)?;
                    stats.indexed += 1;
                }
                Ok(None) => stats.unreadable += 1,
                Err(crate::error::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    tracing::info!(error = %e, "a transcript could not be read");
                    stats.unreadable += 1;
                }
            }
        }
    }
    if total > 0 {
        progress(total, total);
    }
    Ok(stats)
}

/// Index every configured source (Claude Code files, Codex rollout logs, the
/// opencode database). Stats are additive across sources. `progress` gets
/// (files done, files to do), one source after the other.
pub fn index_all_sources(
    store: &mut Store,
    sources: &Sources,
    incremental: bool,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<IndexStats> {
    let claude = discover_top_level(sources.claude)?;
    let mut total = index_changed(store, claude, incremental, read_claude, progress)?;
    // An older wend read a linked project folder twice.
    store.drop_linked_doubles(&project_dirs(sources.claude).1)?;
    let codex = discover_codex(sources.codex)?;
    total += index_changed(store, codex, incremental, read_codex, progress)?;
    total += index_opencode(store, sources.opencode_db, incremental)?;
    Ok(total)
}

/// Discover Codex rollout logs recursively:
/// `sessions_dir/**/*.jsonl` (year/month/day nesting). Missing dir → empty.
/// `*.jsonl`, or `*.jsonl.zst` unless the plain file sits next to it (Codex
/// mid-compression), so one rollout is never listed twice.
fn is_rollout(p: &Path) -> bool {
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    if let Some(plain) = name.strip_suffix(".zst") {
        plain.ends_with(".jsonl") && !p.with_file_name(plain).exists()
    } else {
        name.ends_with(".jsonl")
    }
}

pub fn discover_codex(sessions_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut stack = vec![sessions_dir.to_path_buf()];
    let mut first = true;
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => {
                if first {
                    return Ok(out); // missing dir → nothing to index
                }
                continue;
            }
        };
        first = false;
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() && is_rollout(&p) {
                out.push(p);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Assemble a parsed Codex rollout file. The session title is the first thing
/// the user typed (one line, capped); Codex stores no title of its own.
pub fn assemble_codex(
    parsed: CodexFile,
    file_path: String,
    stat: FileStat,
    fallback_name: Option<String>,
) -> AssembledSession {
    let mut messages = Vec::new();
    let mut first_ts: Option<i64> = None;
    let mut last_ts: Option<i64> = None;

    for (_line, rec) in parsed.records {
        if let Routed::Message(m) = rec {
            if let Some(ts) = m.ts {
                first_ts = Some(first_ts.map_or(ts, |f: i64| f.min(ts)));
                last_ts = Some(last_ts.map_or(ts, |l: i64| l.max(ts)));
            }
            messages.push(m);
        }
    }

    let session_id = parsed
        .session_id
        .unwrap_or_else(|| codex_name_session_id(&file_path));
    let project_path = parsed.cwd;
    let project_name = project_path
        .as_ref()
        .and_then(|p| {
            Path::new(p)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .or(fallback_name);
    let ai_title = codex_title(&messages);
    let title = ai_title.clone().unwrap_or_default();
    let superseded = parsed
        .superseded
        .into_iter()
        .filter_map(|r| match r {
            Routed::Message(m) => Some(m),
            _ => None,
        })
        .collect();

    AssembledSession {
        session_id,
        source_kind: "codex".to_string(),
        file_path,
        project_path,
        project_name,
        git_branch: None,
        first_ts,
        last_ts,
        ai_title,
        custom_title: None,
        title,
        has_compaction: parsed.has_compaction,
        messages,
        superseded,
        boundaries: Vec::new(),
        worktrees: Vec::new(),
        bridges: Vec::new(),
        file_mtime_ns: stat.mtime_ns,
        file_size: stat.size,
    }
}

/// The title of a Codex session: the first thing the user typed.
pub(crate) fn codex_title(messages: &[MessageRecord]) -> Option<String> {
    messages
        .iter()
        .find(|m| m.rec_type == "user" && !m.fts_text.is_empty())
        .map(|m| one_line(&m.fts_text, TITLE_CHARS))
}

/// Index all Codex rollout logs under `sessions_dir` into `store`.
pub fn index_codex(
    store: &mut Store,
    sessions_dir: &Path,
    incremental: bool,
) -> Result<IndexStats> {
    let paths = discover_codex(sessions_dir)?;
    index_changed(store, paths, incremental, read_codex, &mut |_, _| {})
}

/// Index every opencode session from its SQLite database (read-only).
/// `db_path` is `None` when opencode is not installed → no-op.
pub fn index_opencode(
    store: &mut Store,
    db_path: Option<&Path>,
    incremental: bool,
) -> Result<IndexStats> {
    let mut stats = IndexStats::default();
    let Some(db_path) = db_path else {
        return Ok(stats);
    };
    // Unchanged sessions (incremental) are not even exported.
    let total = std::cell::Cell::new(0usize);
    let exports = {
        let store = &*store;
        let keep = |id: &str, updated: i64, size: i64| {
            total.set(total.get() + 1);
            let stat = FileStat {
                mtime_ns: updated.saturating_mul(1_000_000),
                size,
            };
            !incremental
                || store
                    .file_stat(&opencode::opencode_file_path(id))
                    .ok()
                    .flatten()
                    != Some(stat)
        };
        opencode::export_sessions(db_path, &keep)?
    };
    stats.files_seen = total.get();
    stats.skipped_unchanged = total.get() - exports.len();
    for e in exports {
        let mut session = opencode::parse_export(&e.bytes)?;
        session.file_size = e.size;
        store.replace_session(&session)?;
        stats.indexed += 1;
    }
    Ok(stats)
}

/// `s` on one line. Over `n` characters it ends after a whole word with "…";
/// a word longer than half the line is split.
fn one_line(s: &str, n: usize) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= n {
        return joined;
    }
    // One more than fits beside the "…": a space there means the last word is whole.
    let head: String = joined.chars().take(n).collect();
    let cut = match head.rfind(' ') {
        Some(i) if head[..i].chars().count() >= n / 2 => &head[..i],
        _ => head.char_indices().last().map_or("", |(i, _)| &head[..i]),
    };
    format!("{}…", cut.trim_end_matches([' ', ',', ';', ':']))
}

fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod subagent_tests {
    use super::*;

    #[test]
    fn a_long_title_ends_after_a_whole_word() {
        assert_eq!(one_line("fix  the\nbuild", 13), "fix the build");
        assert_eq!(one_line("fix the build now", 13), "fix the…");
        assert_eq!(one_line("fix the build now", 14), "fix the build…");
        assert_eq!(one_line("read this, then that", 12), "read this…");
        // No space to cut at: split, and never inside a character.
        assert_eq!(one_line("şşşşşşşşşşşş", 6), "şşşşş…");
        assert_eq!(one_line("a şşşşşşşşşşşş", 8), "a şşşşş…");
    }

    #[test]
    fn session_id_of_agrees_with_the_index() {
        let codex = concat!(
            "{\"type\":\"turn_context\",\"payload\":{}}\n",
            "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/w\"}}\n",
            "{\"type\":\"session_meta\",\"payload\":{\"session_id\":\"first\"}}\n",
            "{\"type\":\"session_meta\",\"payload\":{\"session_id\":\"second\"}}\n",
        );
        let parsed = crate::parser::codex::parse_codex_reader(std::io::Cursor::new(codex));
        assert_eq!(parsed.session_id.as_deref(), Some("first"));
        assert_eq!(session_id_of("codex", "/c/rollout-x.jsonl", codex), "first");
        assert_eq!(
            session_id_of("codex", "/c/rollout-x.jsonl.zst", "{}\n"),
            "rollout-x"
        );
        assert_eq!(session_id_of("claude", "/p/-w/abc.jsonl", ""), "abc");
        assert_eq!(session_id_of("claude", "/p/-w/abc.jsonl.gz", ""), "abc");
        assert_eq!(session_id_of("opencode", "opencode:ses_1", ""), "ses_1");
    }

    #[test]
    fn compressed_codex_rollouts_are_found_once_and_read_like_plain_ones() {
        let dir = tempfile::tempdir().unwrap();
        let day = dir.path().join("2026/11/23");
        std::fs::create_dir_all(&day).unwrap();
        let id = "01a207e2-6533-7582-b3be-0b5d71362256";
        let jsonl = format!(
            "{{\"timestamp\":\"2026-11-23T10:10:07.394Z\",\"type\":\"session_meta\",\"payload\":{{\"session_id\":\"{id}\",\"cwd\":\"/w/p\"}}}}\n"
        );
        let zst = day.join(format!("rollout-2026-11-23T13-10-07-{id}.jsonl.zst"));
        std::fs::write(&zst, zstd::encode_all(jsonl.as_bytes(), 3).unwrap()).unwrap();
        std::fs::write(day.join("notes.zst"), b"x").unwrap();
        assert_eq!(discover_codex(dir.path()).unwrap(), vec![zst.clone()]);
        let parsed = parse_codex_file(&zst).unwrap();
        assert_eq!(parsed.session_id.as_deref(), Some(id));
        assert_eq!(parsed.cwd.as_deref(), Some("/w/p"));

        // Mid-compression both exist: only the plain file is listed.
        let plain = day.join(format!("rollout-2026-11-23T13-10-07-{id}.jsonl"));
        std::fs::write(&plain, &jsonl).unwrap();
        assert_eq!(discover_codex(dir.path()).unwrap(), vec![plain.clone()]);

        // Indexed plain, then compressed by Codex: still one session.
        let mut store = Store::open_in_memory().unwrap();
        index_codex(&mut store, dir.path(), true).unwrap();
        std::fs::remove_file(&plain).unwrap();
        index_codex(&mut store, dir.path(), true).unwrap();
        assert_eq!(store.session_count().unwrap(), 1);

        // A cut-off or empty `.zst` ends the parse instead of looping.
        let full = zstd::encode_all(jsonl.repeat(50).as_bytes(), 3).unwrap();
        std::fs::write(&zst, &full[..full.len() / 2]).unwrap();
        assert!(parse_codex_file(&zst).unwrap().skipped_count() <= 1);
        std::fs::write(&zst, b"").unwrap();
        assert!(parse_codex_file(&zst).unwrap().skipped_count() <= 1);
        assert_eq!(
            index_codex(&mut store, dir.path(), true).unwrap().indexed,
            1
        );
    }

    #[test]
    fn finds_nested_subagents_and_lists_compressed_ones() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir
            .path()
            .join("-p")
            .join("11111111-1111-4111-8111-111111111111")
            .join("subagents");
        std::fs::create_dir_all(sub.join("workflows").join("wf_1")).unwrap();
        std::fs::write(sub.join("agent-a1.jsonl"), "{}\n").unwrap();
        std::fs::write(sub.join("agent-a1.meta.json"), "{}").unwrap();
        std::fs::write(sub.join("agent-a2.jsonl.gz"), "x").unwrap();
        // Compressed next to its plain file: the same transcript.
        std::fs::write(sub.join("agent-a1.jsonl.gz"), "x").unwrap();
        std::fs::write(
            sub.join("workflows").join("wf_1").join("agent-a3.jsonl"),
            "{}\n",
        )
        .unwrap();
        std::fs::write(
            sub.join("workflows").join("wf_1").join("journal.jsonl"),
            "{}\n",
        )
        .unwrap();
        let (found, gz) = discover_subagents(dir.path()).unwrap();
        let names: Vec<_> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["agent-a1.jsonl", "agent-a3.jsonl"]);
        assert_eq!(gz, vec![sub.join("agent-a2.jsonl.gz")]);
        assert!(discover_top_level(dir.path()).unwrap().is_empty());
    }
}
