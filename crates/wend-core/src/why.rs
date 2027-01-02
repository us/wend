//! `why`: which session wrote a line. Edit spans are 64-bit hashes of the
//! lines a Claude Code `Edit` / `Write` call introduced; a caller hashes the
//! lines of a committed hunk with the same code and looks them up.
//!
//! Normalization version 1: leading and trailing whitespace trimmed; lines
//! shorter than 8 characters, or made only of punctuation and brackets, are
//! skipped. The hash is the first 8 bytes of SHA-256, big-endian, as an i64.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::model::Block;

/// A redacted secret in stored text; such a line never becomes a span.
const REDACTION_MARKER: &str = "[REDACTED:";
/// Lines shorter than this (after trimming) carry too little to match on.
const MIN_LINE_CHARS: usize = 8;

/// The normalized form of a line, or `None` when the line is skipped.
pub fn normalize(line: &str) -> Option<&str> {
    let t = line.trim();
    if t.chars().count() < MIN_LINE_CHARS
        || t.chars()
            .all(|c| c.is_ascii_punctuation() || c.is_whitespace())
    {
        return None;
    }
    Some(t)
}

/// The first 8 bytes of SHA-256 of `s`, big-endian, as an i64.
pub fn hash64(s: &str) -> i64 {
    let d = Sha256::digest(s.as_bytes());
    i64::from_be_bytes(d[..8].try_into().expect("a SHA-256 digest has 8 bytes"))
}

/// The hash of a line, or `None` when normalization skips it.
pub fn line_hash(line: &str) -> Option<i64> {
    normalize(line).map(hash64)
}

/// The hash of the blamed file's repository-relative path (`src/lib.rs`):
/// backslashes become `/`, a leading `./` is dropped. Which file, without
/// saying where the checkout lives.
pub fn path_hash(rel: &str) -> i64 {
    let rel = rel.replace('\\', "/");
    hash64(rel.strip_prefix("./").unwrap_or(&rel))
}

/// The hash of the absolute checkout root (`/w/repo`): backslashes become
/// `/`, a trailing `/` is dropped.
pub fn root_hash(root: &str) -> i64 {
    let root = root.replace('\\', "/");
    hash64(root.trim_end_matches('/'))
}

/// Is an edit's absolute file path inside the checkout whose root hashes to
/// `root_hash`: does some prefix of it, cut at `/` boundaries, hash to it?
pub fn root_contains(file: &str, root_hash: i64) -> bool {
    let file = file.replace('\\', "/");
    file.match_indices('/')
        .map(|(i, _)| &file[..i])
        .any(|prefix| !prefix.is_empty() && hash64(prefix) == root_hash)
}

/// Does some suffix of an edit's file path, cut at `/` boundaries, hash to
/// `path_hash`? `/w/repo/src/lib.rs` qualifies for `src/lib.rs` wherever the
/// session ran. Accepted ceiling: `vendor/src/lib.rs` qualifies too.
pub fn path_qualifies(file: &str, path_hash: i64) -> bool {
    let file = file.replace('\\', "/");
    let mut rest = file.as_str();
    loop {
        if !rest.is_empty() && hash64(rest) == path_hash {
            return true;
        }
        match rest.find('/') {
            Some(i) => rest = &rest[i + 1..],
            None => return false,
        }
    }
}

/// The parent session of a subagent transcript:
/// `<session>/subagents/**/agent-*.jsonl`. `None` for any other file.
pub fn subagent_parent(transcript: &Path) -> Option<&str> {
    transcript
        .file_name()?
        .to_str()?
        .starts_with("agent-")
        .then_some(())?;
    let folder = transcript
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "subagents"))?;
    folder.parent()?.file_name()?.to_str()
}

/// `file` relative to `project` when inside it, else its base name: what a
/// hit may show without an absolute path.
pub fn relative_file(file: &str, project: Option<&str>) -> String {
    project
        .map(|p| p.trim_end_matches(['/', '\\']))
        .filter(|p| !p.is_empty())
        .and_then(|p| file.strip_prefix(p))
        .and_then(|rest| rest.strip_prefix(['/', '\\']))
        .filter(|rest| !rest.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| file.rsplit(['/', '\\']).next().unwrap_or(file).to_string())
}

/// User text that is not a real request: `<...>` wrappers (command output,
/// reminders), Claude Code's `Caveat:` preambles, skill bodies and system
/// notifications the harness writes into the user turn. Rows parsed with
/// Claude Code's `isMeta` flag are marked by the flag too; this catches the
/// known kinds in rows indexed before the flag was read. A message that is one
/// `<pasted_content>` is the user's own.
pub fn is_meta_text(text: &str) -> bool {
    let t = text.trim();
    (t.starts_with('<') && t.ends_with('>') && !t.starts_with("<pasted_content"))
        || t.starts_with("Caveat:")
        || t.starts_with("Base directory for this skill:")
        || t.starts_with("[SYSTEM NOTIFICATION")
}

/// Whether a person typed this text of a user turn. The one rule for a search of
/// their own words, `wend messages` and semantic search. The caller has already
/// left out what is not theirs by its shape: a subagent's turn, a compaction
/// summary, and a message that begins with neither text nor a picture (a tool
/// result). `is_meta` is the mark on the row.
pub fn is_typed_text(text: &str, is_meta: bool) -> bool {
    let t = text.trim();
    // A message that begins with a paste or a picture is the person's, whatever
    // follows. Before the mark: old rows carry it on some pastes.
    if t.starts_with("<pasted_content") {
        return true;
    }
    let words = without_image_marks(t);
    if words.len() < t.len() {
        return !words.is_empty();
    }
    // A slash command, not a sentence that begins with a path.
    let command = t
        .split_whitespace()
        .next()
        .and_then(|w| w.strip_prefix('/'))
        .is_some_and(|name| !name.contains('/'));
    !(t.is_empty()
        || is_meta
        || command
        || t.starts_with(['<', '['])
        || is_meta_text(t)
        || is_injected_text(t))
}

/// `text` without the `[Image #1]` marks it begins with.
pub fn without_image_marks(text: &str) -> &str {
    let mut t = text.trim_start();
    while let Some(rest) = t.strip_prefix("[Image #") {
        t = rest
            .split_once(']')
            .map_or("", |(_, words)| words.trim_start());
    }
    t
}

/// Harness traffic in the user turn that carries no tag or flag of its own.
pub fn is_injected_text(t: &str) -> bool {
    const INJECTED: [&str; 6] = [
        "# AGENTS.md instructions",
        "Another Claude session sent a message",
        "Stop hook feedback:",
        "Command running in background",
        "This session is being continued",
        "Caveat: The messages below were generated",
    ];
    INJECTED.iter().any(|p| t.starts_with(p)) || t.contains("\"type\":\"idle_notification\"")
}

/// `text` with the `<pasted_content>` tags Claude Code puts around a paste
/// taken out, and the pasted words kept.
pub fn without_paste_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((at, end)) = ["<pasted_content", "</pasted_content"]
        .iter()
        .filter_map(|tag| rest.find(tag))
        .min()
        .and_then(|at| Some((at, at + rest[at..].find('>')?)))
    {
        out.push_str(&rest[..at]);
        rest = &rest[end + 1..];
    }
    out + rest
}

/// The text blocks of a message, joined by newlines and trimmed.
pub fn text_of(blocks: &[Block]) -> String {
    let parts: Vec<&str> = blocks
        .iter()
        .filter_map(|b| match b {
            Block::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    parts.join("\n").trim().to_string()
}

/// One introduced line of one edit: the message line holding the call, the
/// file as written, the line's hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub line_no: i64,
    pub file: String,
    pub hash: i64,
}

/// The spans of one Claude Code session, from its messages in line order:
/// `Edit` (trimmed `new_string` lines minus trimmed `old_string` lines, as a
/// multiset) and `Write` (every `content` line), counted only when a
/// successful result with the same `tool_use_id` exists in the session.
pub fn extract_spans<'a>(messages: impl IntoIterator<Item = (i64, &'a [Block])>) -> Vec<Span> {
    let mut calls: Vec<(i64, &str, &str, &Value)> = Vec::new();
    let mut ok: HashMap<&str, bool> = HashMap::new();
    for (line_no, blocks) in messages {
        for b in blocks {
            match b {
                Block::ToolUse { id, name, input } if name == "Edit" || name == "Write" => {
                    calls.push((line_no, id, name, input));
                }
                Block::ToolResult {
                    tool_use_id: Some(id),
                    is_error,
                    ..
                } => {
                    // An error anywhere for this call means it did not apply.
                    let e = ok.entry(id.as_str()).or_insert(true);
                    *e &= !is_error;
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for (line_no, id, name, input) in calls {
        if ok.get(id) != Some(&true) {
            continue;
        }
        let Some(file) = input.get("file_path").and_then(Value::as_str) else {
            continue;
        };
        let text = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("");
        let lines: Vec<&str> = if name == "Edit" {
            let mut old: HashMap<&str, usize> = HashMap::new();
            for l in text("old_string").lines() {
                *old.entry(l.trim()).or_default() += 1;
            }
            text("new_string")
                .lines()
                .filter(|l| match old.get_mut(l.trim()) {
                    Some(n) if *n > 0 => {
                        *n -= 1;
                        false
                    }
                    _ => true,
                })
                .collect()
        } else {
            text("content").lines().collect()
        };
        for l in lines {
            if l.contains(REDACTION_MARKER) {
                continue;
            }
            if let Some(hash) = line_hash(l) {
                out.push(Span {
                    line_no,
                    file: file.to_string(),
                    hash,
                });
            }
        }
    }
    out
}

/// What a `why` lookup asks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhyQuery {
    /// Hashes of the target's hunk, the target included.
    pub hashes: Vec<i64>,
    /// The blamed line's hash.
    pub target: i64,
    /// The blame commit's time (ms); `None` for an uncommitted line.
    pub commit_time: Option<i64>,
    /// [`path_hash`] of the blamed file's repository-relative path.
    pub path_hash: Option<i64>,
    /// [`root_hash`] of the checkout's absolute root: an edit inside it is
    /// in this repository whatever folder the session ran in.
    #[serde(default)]
    pub root_hash: Option<i64>,
    pub limit: usize,
}

/// A session that wrote some of the hashed lines, best edit first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WhyHit {
    pub session_id: String,
    pub source: String,
    pub title: String,
    /// The session's project name.
    pub project: String,
    /// The session's project path (absolute; a server strips it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_path: Option<String>,
    /// The transcript path (a server strips it).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file_path: String,
    pub last_ts: Option<i64>,
    /// The chosen edit wrote the blamed line itself.
    pub target: bool,
    /// A suffix of the edited file's path is the blamed file's path, and the
    /// edit is in the asking repository (inside its root, or a session whose
    /// fingerprint matches).
    pub qualified: bool,
    /// The chosen edit happened at or before the commit time.
    pub before_commit: bool,
    /// |edit time - commit time| in ms.
    pub distance_ms: Option<i64>,
    /// Distinct hashes this session matched.
    pub matched: usize,
    /// The message line of the chosen edit.
    pub line_no: i64,
    pub ts: Option<i64>,
    /// The file the edit wrote, as written (a server makes it relative).
    pub file: String,
    /// Later message lines in this session that also wrote the target.
    #[serde(default)]
    pub also: Vec<i64>,
    /// The request before the edit: the nearest real user message.
    pub ask: Option<String>,
    pub ask_line: Option<i64>,
    /// The previous substantive user message, when `ask` is a short go-ahead.
    pub context: Option<String>,
    /// The last 600 characters of assistant text before the edit.
    pub before: String,
}

/// The one ordering for edits inside a session and hits across sessions,
/// members and sources: target match, qualified, written at or before the
/// commit time, closest to it, most distinct matches, newest, session id.
pub fn order(a: &WhyHit, b: &WhyHit) -> Ordering {
    key_cmp(&Key::of(a), &Key::of(b))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Key<'a> {
    pub target: bool,
    pub qualified: bool,
    pub before: bool,
    pub distance: Option<i64>,
    pub matched: usize,
    pub last_ts: Option<i64>,
    pub session_id: &'a str,
}

impl<'a> Key<'a> {
    fn of(h: &'a WhyHit) -> Self {
        Key {
            target: h.target,
            qualified: h.qualified,
            before: h.before_commit,
            distance: h.distance_ms,
            matched: h.matched,
            last_ts: h.last_ts,
            session_id: &h.session_id,
        }
    }
}

pub(crate) fn key_cmp(a: &Key, b: &Key) -> Ordering {
    b.target
        .cmp(&a.target)
        .then(b.qualified.cmp(&a.qualified))
        .then(b.before.cmp(&a.before))
        .then(match (a.distance, b.distance) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        })
        .then(b.matched.cmp(&a.matched))
        .then(b.last_ts.cmp(&a.last_ts))
        .then(a.session_id.cmp(b.session_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn edit(id: &str, name: &str, input: Value) -> Block {
        Block::ToolUse {
            id: id.into(),
            name: name.into(),
            input,
        }
    }

    fn result(id: &str, is_error: bool) -> Block {
        Block::ToolResult {
            tool_use_id: Some(id.into()),
            is_error,
            content: vec![],
        }
    }

    fn hashes(spans: &[Span]) -> Vec<i64> {
        spans.iter().map(|s| s.hash).collect()
    }

    #[test]
    fn normalization_trims_and_skips_short_and_punctuation_lines() {
        assert_eq!(
            normalize("   let total = a + b;  "),
            Some("let total = a + b;")
        );
        assert_eq!(normalize("  short  "), None);
        assert_eq!(normalize("    });  ]);   "), None);
        assert_eq!(normalize("1234567"), None);
        assert_eq!(normalize("12345678"), Some("12345678"));
        assert_eq!(line_hash("  same line here "), line_hash("same line here"));
        assert_ne!(line_hash("same line here"), line_hash("same line there"));
        // Pinned: the client hashes with this code; a change breaks matching.
        assert_eq!(
            hash64("let total = a + b;"),
            i64::from_be_bytes(
                Sha256::digest(b"let total = a + b;")[..8]
                    .try_into()
                    .unwrap()
            )
        );
        assert_eq!(path_hash("src/main.rs"), path_hash(r".\src\main.rs"));
        assert_eq!(path_hash("./src/main.rs"), hash64("src/main.rs"));
    }

    #[test]
    fn a_path_qualifies_by_any_suffix_cut_at_slashes() {
        let rel = path_hash("src/lib.rs");
        // The session ran in a parent folder of the repository.
        assert!(path_qualifies("/w/parent/repo/src/lib.rs", rel));
        assert!(path_qualifies(r"C:\w\repo\src\lib.rs", rel));
        assert!(path_qualifies("src/lib.rs", rel));
        // Accepted ceiling: a vendored copy under the same relative path.
        assert!(path_qualifies("/w/repo/vendor/src/lib.rs", rel));
        // Another file, or a name that only ends the same, never does.
        assert!(!path_qualifies("/w/repo/src/other.rs", rel));
        assert!(!path_qualifies("/w/repo/mysrc/lib.rs", rel));
        assert!(!path_qualifies("/w/repo/src/lib.rs.bak", rel));
        assert!(!path_qualifies("/w/repo/lib.rs", rel));
    }

    #[test]
    fn an_edit_is_inside_the_root_by_any_prefix_cut_at_slashes() {
        let root = root_hash("/w/parent/repo");
        assert_eq!(root, root_hash("/w/parent/repo/"));
        assert!(root_contains("/w/parent/repo/src/lib.rs", root));
        assert!(root_contains("/w/parent/repo/a.rs", root));
        assert!(root_contains(
            r"C:\w\repo\src\lib.rs",
            root_hash(r"C:\w\repo")
        ));
        // Another repository, a sibling sharing the prefix, the root itself.
        assert!(!root_contains("/w/other/src/lib.rs", root));
        assert!(!root_contains("/w/parent/repo2/src/lib.rs", root));
        assert!(!root_contains("/w/parent/repo", root));
    }

    #[test]
    fn edit_counts_only_introduced_lines() {
        let old = "fn old_name() {\n    let keep_this = 1;\n    let keep_this = 1;\n}";
        let new = "fn new_name() {\n        let keep_this = 1;\n    let keep_this = 1;\n    let added_line = 2;\n}";
        let blocks = [
            edit(
                "t1",
                "Edit",
                json!({"file_path": "/w/a.rs", "old_string": old, "new_string": new, "replace_all": true}),
            ),
            result("t1", false),
        ];
        let spans = extract_spans([(3, &blocks[..])]);
        assert_eq!(
            hashes(&spans),
            vec![
                line_hash("fn new_name() {").unwrap(),
                line_hash("let added_line = 2;").unwrap()
            ],
            "a re-indented line is not introduced"
        );
        assert!(spans.iter().all(|s| s.line_no == 3 && s.file == "/w/a.rs"));
    }

    #[test]
    fn write_counts_every_line_and_failed_or_unanswered_calls_count_nothing() {
        let w = json!({"file_path": "/w/b.rs", "content": "first real line\n}\nsecond real line\nkey = [REDACTED:aws]"});
        let ok = [edit("w1", "Write", w.clone()), result("w1", false)];
        assert_eq!(
            hashes(&extract_spans([(1, &ok[..])])),
            vec![
                line_hash("first real line").unwrap(),
                line_hash("second real line").unwrap()
            ],
            "redacted lines are skipped"
        );
        let failed = [edit("w2", "Write", w.clone()), result("w2", true)];
        assert!(extract_spans([(1, &failed[..])]).is_empty());
        let unanswered = [edit("w3", "Write", w)];
        assert!(extract_spans([(1, &unanswered[..])]).is_empty());
    }

    #[test]
    fn relative_files_never_show_an_outside_directory() {
        assert_eq!(relative_file("/w/p/src/a.rs", Some("/w/p")), "src/a.rs");
        assert_eq!(relative_file("/w/p/src/a.rs", Some("/w/p/")), "src/a.rs");
        assert_eq!(relative_file("/w/pq/a.rs", Some("/w/p")), "a.rs");
        assert_eq!(relative_file("/etc/x.conf", None), "x.conf");
        assert_eq!(relative_file(r"C:\w\p\a.rs", Some(r"C:\w\p")), "a.rs");
    }
}
