//! Team recall: passages of past sessions that share rare terms with a
//! prompt. Terms are single tokens, escaped exactly as `wend search` escapes
//! them; rarity is counted on the rows the caller may see, with a bound per
//! term so a common word stops early; only prose rows (user or assistant
//! text) are returned.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// At most this many rare terms are used per request (longest first).
pub const MAX_RARE_TERMS: usize = 32;
/// At most this many terms are probed per request (longest first), rare or
/// not, so a long prompt has a fixed cost.
pub const MAX_PROBES: usize = 64;
/// A term is rare when at most this share of the index's messages hold it.
/// Tuned on the phase 4 tuning set: at 0.002 with a floor of 2 rare terms per
/// hit, the no-history set fired 43 of 50.
/// ponytail: fixed values; retune there.
pub const RARE_SHARE: f64 = 0.0005;
/// ...and always when it is in at most this many messages, however small
/// the index (the absolute floor).
pub const RARE_MIN: i64 = 5;
/// A passage is cut to this many characters around the first rare match.
pub const PASSAGE_CHARS: usize = 400;

/// One prose message that shares rare terms with the prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecallHit {
    pub session_id: String,
    pub source: String,
    pub title: String,
    /// The session's project name.
    pub project: String,
    /// `user` or `assistant`.
    pub role: String,
    /// The message's time (ms since epoch).
    pub ts: Option<i64>,
    pub line_no: i64,
    /// How many of the prompt's rare terms this message holds.
    pub rare: usize,
    /// bm25 over the rare terms (lower is better). Internal only: bm25 uses
    /// whole-index statistics, so it would tell how often a term occurs in
    /// sessions the reader cannot see; it is never serialized.
    #[serde(default, skip_serializing)]
    pub rank: f64,
    pub passage: String,
    /// The transcript path (a server strips it).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file_path: String,
}

/// The prompt's distinct single-token terms (split on every character that
/// is not a letter or digit, so no multi-token phrase and no control
/// character ever reaches FTS; case-folded for deduplication), longest first.
pub fn terms(prompt: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out: Vec<String> = prompt
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.chars().count() >= 2 && seen.insert(t.to_lowercase()))
        .map(str::to_string)
        .collect();
    out.sort_by_key(|t| std::cmp::Reverse(t.chars().count()));
    out
}

/// One term as an FTS5 phrase, as `wend search` writes it: quoted, embedded
/// quotes doubled, so no term can change the query's meaning.
pub fn escape(term: &str) -> String {
    format!("\"{}\"", term.replace('"', "\"\""))
}

/// `text` cut to [`PASSAGE_CHARS`] characters around the first
/// (case-insensitive) occurrence of any of `terms`; `…` marks a cut.
pub fn cut(text: &str, terms: &[String]) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= PASSAGE_CHARS {
        return text.to_string();
    }
    let low: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let first = terms
        .iter()
        .filter_map(|t| {
            let t: Vec<char> = t.to_lowercase().chars().collect();
            (!t.is_empty())
                .then(|| low.windows(t.len()).position(|w| w == t.as_slice()))
                .flatten()
        })
        .min()
        .unwrap_or(0);
    let start = first
        .saturating_sub(PASSAGE_CHARS / 2)
        .min(chars.len() - PASSAGE_CHARS);
    let end = start + PASSAGE_CHARS;
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_are_distinct_trimmed_and_longest_first() {
        assert_eq!(
            terms("Why did we pick Kafka, kafka? (not \"a\") zookeeperless!"),
            vec!["zookeeperless", "Kafka", "pick", "Why", "did", "not", "we"]
        );
        // Hyphenated or dotted words become single tokens; control
        // characters (a NUL breaks an FTS5 string) are separators.
        assert_eq!(
            terms("event-sourced a.b x\0ray\u{1b}[31mred"),
            vec!["sourced", "31mred", "event", "ray"]
        );
        assert!(terms("\0\u{7}\n").is_empty());
        assert_eq!(escape(r#"say"hi"#), r#""say""hi""#);
    }

    #[test]
    fn passages_are_cut_around_the_first_rare_match() {
        let text = format!(
            "{}needle in the middle{}",
            "x ".repeat(700),
            " y".repeat(700)
        );
        let p = cut(&text, &["NEEDLE".to_string()]);
        assert!(p.contains("needle in the middle"), "{p}");
        assert!(p.starts_with('…') && p.ends_with('…'));
        assert_eq!(p.chars().count(), PASSAGE_CHARS + 2);
        assert_eq!(cut("short text", &["x".into()]), "short text");
        // No match: the start of the text.
        assert!(cut(&"z".repeat(1000), &["q".into()]).starts_with("zzz"));
    }
}

/// Programs whose name starting a line (or an inline code span) makes it a
/// command, not prose.
const COMMANDS: &[&str] = &[
    "apt", "apt-get", "bash", "brew", "bun", "bunx", "cargo", "cat", "cd", "chmod", "chown", "cp",
    "curl", "deno", "docker", "echo", "export", "gh", "git", "go", "kubectl", "ls", "make",
    "mkdir", "mv", "node", "npm", "npx", "pip", "pip3", "pnpm", "psql", "python", "python3", "rm",
    "rustup", "scp", "sh", "sqlite3", "ssh", "sudo", "tar", "unzip", "uv", "wend", "wget", "yarn",
    "yum", "zsh",
];

/// Top-level domains that make a dotted word a host, not a file name.
const TLDS: &[&str] = &[
    "ai", "app", "biz", "co", "com", "de", "dev", "edu", "eu", "fr", "gov", "info", "io", "me",
    "net", "nl", "org", "sh", "uk",
];

/// A passage recall must not inject (the server drops it, the client checks
/// again with this same function): a shell command line, a URL (with or
/// without scheme), fenced code, or inline code that is a command. Inline
/// code naming a symbol (`serde`) is prose. ponytail: word lists, measured
/// on the phase 4 tuning set; extend them there.
pub fn operational(passage: &str) -> bool {
    passage.contains("```")
        || passage.contains("~~~")
        || passage.lines().any(command_line)
        || passage.split('`').skip(1).step_by(2).any(is_command)
        || passage.split_whitespace().any(is_url)
}

/// `name args...` where `name` (or its path's last part) is a known program.
fn is_command(s: &str) -> bool {
    let mut words = s.split_whitespace();
    let first = words.next().unwrap_or("");
    let program = first.rsplit('/').next().unwrap_or(first);
    COMMANDS.contains(&program) && words.next().is_some()
}

/// A prompt-marked line (`$ x`, `% x`), or a line that is a command rather
/// than a sentence about one (no closing punctuation, short).
fn command_line(line: &str) -> bool {
    let t = line.trim();
    if let Some(rest) = t.strip_prefix("$ ").or_else(|| t.strip_prefix("% ")) {
        return !rest.trim().is_empty();
    }
    is_command(t) && !t.ends_with(['.', '!', '?', ':', ',']) && t.split_whitespace().count() <= 12
}

fn is_url(word: &str) -> bool {
    let w = word.trim_matches(|c: char| "()[]<>{}\"'.,;:!?*".contains(c));
    if w.contains("://") || w.starts_with("www.") {
        return true;
    }
    let host = w.split('/').next().unwrap_or("");
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && labels
            .iter()
            .all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && TLDS.contains(&labels[labels.len() - 1].to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod filter_tests {
    use super::operational;

    #[test]
    fn operational_passages_are_dropped_and_prose_is_kept() {
        for bad in [
            "run this:\n$ cargo test --release",
            "then\ngit push origin main\nand wait",
            "use `rm -rf target` to clean",
            "see https://example.com/x for details",
            "it lives at github.com/acme/app now",
            "docs on www.rust-lang.org",
            "the endpoint is api.example.io",
            "```\nfn main() {}\n```",
        ] {
            assert!(operational(bad), "{bad:?}");
        }
        for good in [
            "we picked kraft because zookeeper was one more thing to run",
            "the `serde` derive handles it; see main.rs and lib.go",
            "git is the source of truth here.",
            "We moved the queue to kafka. It keeps ordering per key.",
        ] {
            assert!(!operational(good), "{good:?}");
        }
    }
}
