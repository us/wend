//! Live search: grep the raw transcripts without an index.
//!
//! The indexed path (`search`) needs `wend index` first and ranks with BM25.
//! This path needs nothing: it discovers the session files, parses them with
//! the same parser the indexer uses, and matches whitespace-separated terms
//! case-insensitively (all terms must appear, as in `search::compile_query`,
//! minus stemming; the indexed path ORs terms because bm25 ranks them, and this
//! path has no ranking). One hit per session, newest session first. Slower than
//! FTS on a huge corpus, instant to use.

use crate::error::Result;
use crate::index::{
    assemble, assemble_codex, discover_codex, discover_top_level, opencode, AssembledSession,
    Sources,
};
use crate::model::{Block, MessageRecord};
use crate::parser::codex::parse_codex_file;
use crate::parser::parse_file;
use crate::store::{FileStat, SearchFilters};
use crate::why::is_typed_text;
use serde::Serialize;

/// One session that matched, with the most recent matching message as context.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LiveHit {
    pub source: String,
    pub session_id: String,
    pub title: String,
    pub project: String,
    /// Role of the matching message (`"user"` / `"assistant"`).
    pub role: String,
    /// One line of the matching message, capped.
    pub snippet: String,
    /// Epoch millis of the matching message, when known.
    pub ts: Option<i64>,
}

/// True when every term appears in `text` (case-insensitive).
pub fn match_terms(text: &str, terms: &[String]) -> bool {
    if terms.is_empty() {
        return false;
    }
    let lower = text.to_lowercase();
    terms.iter().all(|t| lower.contains(t.as_str()))
}

/// Split the query the way `search::compile_query` does, lowercased for
/// substring matching. Empty query → empty terms → no hits.
pub fn live_terms(query: &str) -> Vec<String> {
    query.split_whitespace().map(|t| t.to_lowercase()).collect()
}

/// The indexed path's `TYPED`, on a parsed record.
fn typed(m: &MessageRecord) -> bool {
    !m.is_sidechain
        && !m.is_compact_summary
        && matches!(
            m.blocks.first(),
            Some(Block::Text { .. } | Block::Image { .. })
        )
        && is_typed_text(&m.fts_text, m.is_meta)
}

/// The last message in `messages` that passes the role filter and matches all
/// terms, or `None`. Last match wins: it is the most recent context.
fn last_match<'a>(
    messages: &'a [MessageRecord],
    terms: &[String],
    role: Option<&str>,
) -> Option<&'a MessageRecord> {
    messages
        .iter()
        .rev()
        .filter(|m| {
            matches!(m.role.as_deref(), Some("user") | Some("assistant")) && !m.fts_text.is_empty()
        })
        .filter(|m| role.is_none_or(|r| m.role.as_deref() == Some(r)))
        .filter(|m| role != Some("user") || typed(m))
        .find(|m| match_terms(&m.fts_text, terms))
}

/// The session-level filters, the same rules the indexed path applies in SQL
/// (`SearchFilters::session_sql`): project is a case-insensitive substring of
/// the project path or name, `since_ms` compares the session's last message,
/// and `paths` keeps only the listed files.
fn session_passes(s: &AssembledSession, f: &SearchFilters) -> bool {
    let project_ok = f.project.as_deref().is_none_or(|want| {
        let want = want.to_lowercase();
        [&s.project_path, &s.project_name]
            .iter()
            .any(|v| v.as_deref().unwrap_or("").to_lowercase().contains(&want))
    });
    let since_ok = f
        .since_ms
        .is_none_or(|since| s.last_ts.is_some_and(|t| t >= since));
    let path_ok = f.paths.as_ref().is_none_or(|p| p.contains(&s.file_path));
    project_ok && since_ok && path_ok
}

/// Scan one assembled session into a hit: `None` when the session is
/// filtered out or no message matches. The snippet is the last matching
/// message.
fn hit_for(
    source: &str,
    session: AssembledSession,
    terms: &[String],
    filters: &SearchFilters,
) -> Option<LiveHit> {
    if !session_passes(&session, filters) {
        return None;
    }
    let m = last_match(&session.messages, terms, filters.role.as_deref())?;
    Some(LiveHit {
        source: source.to_string(),
        role: m.role.clone().unwrap_or_default(),
        snippet: snippet(&m.fts_text, terms, 200),
        ts: m.ts,
        session_id: session.session_id,
        title: session.title,
        project: session.project_name.unwrap_or_default(),
    })
}

fn dummy_stat() -> FileStat {
    FileStat {
        mtime_ns: 0,
        size: 0,
    }
}

/// Search the raw transcripts: Claude files, Codex rollout logs, and the
/// opencode database (read-only, no wend index involved). Every field of
/// `filters` applies, as in the indexed search. Returns at most `limit` hits,
/// newest first.
pub fn search_live(
    sources: &Sources,
    query: &str,
    limit: usize,
    filters: &SearchFilters,
) -> Result<Vec<LiveHit>> {
    use rayon::prelude::*;

    let terms = live_terms(query);
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let want = |name: &str| filters.source.as_deref().is_none_or(|s| s == name);

    let mut hits = Vec::new();

    if want("claude") {
        let mut claude: Vec<LiveHit> = discover_top_level(sources.claude)?
            .into_par_iter()
            .filter_map(|path| {
                let parsed = parse_file(&path).ok()?;
                let file_path = path.to_string_lossy().into_owned();
                let session_id = path.file_stem().map(|s| s.to_string_lossy().into_owned())?;
                let fallback = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|s| s.to_string_lossy().into_owned());
                let session = assemble(parsed, file_path, session_id, dummy_stat(), fallback);
                hit_for("claude", session, &terms, filters)
            })
            .collect();
        hits.append(&mut claude);
    }

    if want("codex") {
        let mut codex: Vec<LiveHit> = discover_codex(sources.codex)?
            .into_par_iter()
            .filter_map(|path| {
                let parsed = parse_codex_file(&path).ok()?;
                let file_path = path.to_string_lossy().into_owned();
                let fallback = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|s| s.to_string_lossy().into_owned());
                let session = assemble_codex(parsed, file_path, dummy_stat(), fallback);
                hit_for("codex", session, &terms, filters)
            })
            .collect();
        hits.append(&mut codex);
    }

    if want("opencode") {
        if let Some(db) = sources.opencode_db {
            for session in opencode::read_opencode_sessions(db)? {
                if let Some(hit) = hit_for("opencode", session, &terms, filters) {
                    hits.push(hit);
                }
            }
        }
    }

    // Newest session first; hits without a timestamp sort last, stably.
    hits.sort_by_key(|a| std::cmp::Reverse(a.ts));
    hits.truncate(limit);
    Ok(hits)
}

/// `n` characters of `s` on one line, from a little before the first match.
fn snippet(s: &str, terms: &[String], n: usize) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let len = joined.chars().count();
    let lower = joined.to_lowercase();
    // Lower case may be longer than the text: at worst the window is a bit off.
    let hit = terms
        .iter()
        .filter_map(|t| lower.find(t.as_str()))
        .min()
        .map_or(0, |at| lower[..at].chars().count());
    let from = hit.saturating_sub(n / 4).min(len.saturating_sub(n));
    joined.chars().skip(from).take(n).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_match_case_insensitively_and_conjunctively() {
        let terms = live_terms("Foo BAR");
        assert!(match_terms("foo and bar here", &terms));
        assert!(!match_terms("only foo here", &terms));
        assert!(!match_terms("nothing", &terms));
    }

    #[test]
    fn the_snippet_shows_the_match() {
        let text = format!(
            "{}the Okapi  term {}",
            "long start ".repeat(40),
            "and on ".repeat(60)
        );
        let s = snippet(&text, &live_terms("okapi"), 200);
        assert!(s.contains("the Okapi term"), "{s}");
        assert_eq!(s.chars().count(), 200);
        assert_eq!(
            snippet("short okapi", &live_terms("okapi"), 200),
            "short okapi"
        );
        assert_eq!(
            snippet(&"İ".repeat(300), &live_terms("i"), 10)
                .chars()
                .count(),
            10
        );
    }

    #[test]
    fn empty_query_matches_nothing() {
        assert!(live_terms("   ").is_empty());
        assert!(!match_terms("anything", &[]));
    }
}
