//! Search: compile user input into a safe FTS5 query and run it.
//!
//! User text must never reach `MATCH` raw: quotes, `-`, `:`, `*`, `()` and the
//! `AND/OR/NOT` keywords would error or silently change semantics. We quote each
//! whitespace-separated term (doubling embedded quotes) so every token is a
//! literal, then join the terms with AND (titles) or OR (message bodies).

use crate::error::Result;
pub use crate::store::SearchFilters;
use crate::store::{SearchHit, Store};

/// Compile free-text input into a safe FTS5 MATCH string where every term must
/// appear (AND). Returns `None` if the input has no searchable terms.
pub fn compile_query(input: &str) -> Option<String> {
    join_terms(input, " ")
}

/// Like [`compile_query`], but any term may appear (OR); bm25 still ranks
/// messages that hold more, and rarer, terms first. A natural-language query
/// rarely has all its words in one message, so AND returns nothing for it.
pub fn compile_any_query(input: &str) -> Option<String> {
    join_terms(input, " OR ")
}

fn join_terms(input: &str, sep: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split_whitespace()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(sep))
    }
}

/// Fresh sessions gain up to 20% on their bm25 score, halving every 30 days
/// (measured, see ARCHITECTURE.md "Recency rule"). bm25 is negative (lower is
/// better), so the factor multiplies it toward a better rank.
pub fn recency_factor(last_ts_ms: Option<i64>, now_ms: i64) -> f64 {
    const HALF_LIFE_DAYS: f64 = 30.0;
    const MAX_BOOST: f64 = 0.2;
    let Some(ts) = last_ts_ms else { return 1.0 };
    let age_days = ((now_ms - ts).max(0) as f64) / 86_400_000.0;
    1.0 + MAX_BOOST * 0.5f64.powf(age_days / HALF_LIFE_DAYS)
}

/// Subagent transcripts repeat their parent's prompts and tool output, so at
/// equal relevance the parent session (where the decision was made) ranks
/// first. bm25 is negative: a weight below 1 lowers the rank.
fn source_weight(h: &SearchHit) -> f64 {
    const SUBAGENT_WEIGHT: f64 = 0.6;
    if h.session_id.starts_with("agent-") {
        SUBAGENT_WEIGHT
    } else {
        1.0
    }
}

/// Run a keyword search, returning at most `limit` results: **one per
/// session** (its best-matching message). Returns empty for an empty query.
/// `filters` narrow by role, source, project and time; titles have no role,
/// so the title tier is skipped when a role is set. Body matches are ranked
/// by bm25 with the recency boost relative to `now_ms`.
pub fn search(
    store: &Store,
    query: &str,
    limit: usize,
    filters: &SearchFilters,
    now_ms: i64,
) -> Result<Vec<SearchHit>> {
    let (Some(all_terms), Some(any_term)) = (compile_query(query), compile_any_query(query)) else {
        return Ok(Vec::new());
    };
    // The excerpts are read after the matches: both must see the same index.
    let _snapshot = store.snapshot()?;
    // Tiered merge (corpus-size-independent): title/alias matches first, a
    // strong signal and `name`'s whole purpose, then message-body matches,
    // best first. Titles need every term (OR would float any title holding one
    // common word to the top); bodies need any term, ranked by bm25. Dedup to
    // one result per session. (A fixed additive bm25 boost is fragile because
    // body/title bm25 scales diverge as the corpus grows.)
    let mut seen = std::collections::HashSet::new();
    let mut grouped = Vec::new();

    if filters.role.is_none() {
        for mut hit in store.search_titles_raw(&all_terms, limit, filters)? {
            if seen.insert(hit.session_id.clone()) {
                hit.tier = "title".into();
                hit.score = hit.rank;
                grouped.push(hit);
                if grouped.len() >= limit {
                    return Ok(grouped);
                }
            }
        }
    }

    // Over-fetch body hits so a common term still yields enough distinct
    // sessions after dedup, but cap the raw pull. Must stay >= `limit` and never
    // let min>max (a `clamp(limit, CAP)` panics when limit>CAP).
    const RAW_CAP: usize = 50_000;
    let mut raw_limit = limit.saturating_mul(20).min(RAW_CAP);
    let mut body = loop {
        let body = store.search_raw(&any_term, raw_limit, filters)?;
        let sessions: std::collections::HashSet<_> =
            body.iter().map(|(_, h)| &h.session_id).collect();
        // One talkative session can fill the whole pull: then pull more.
        if sessions.len() >= limit || body.len() < raw_limit || raw_limit >= RAW_CAP {
            break body;
        }
        raw_limit = raw_limit.saturating_mul(10).min(RAW_CAP);
    };
    for (_, h) in &mut body {
        h.tier = "body".into();
        h.score = h.rank * recency_factor(h.last_ts, now_ms) * source_weight(h);
    }
    // Ties: newer session first, then session id, so results are stable.
    body.sort_by(|(_, a), (_, b)| {
        a.score
            .total_cmp(&b.score)
            .then(b.last_ts.cmp(&a.last_ts))
            .then(a.session_id.cmp(&b.session_id))
    });
    for (id, mut hit) in body {
        if seen.insert(hit.session_id.clone()) {
            hit.snippet = store.excerpt(&any_term, id)?;
            grouped.push(hit);
            if grouped.len() >= limit {
                break;
            }
        }
    }
    Ok(grouped)
}

/// Milliseconds since the Unix epoch, for `search`'s `now_ms`.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_keeps_the_matches_and_never_blocks_a_writer() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("projects/-p");
        std::fs::create_dir_all(&project).unwrap();
        let file = project.join("basic_session.jsonl");
        std::fs::write(
            &file,
            include_str!("../../../../fixtures/basic_session.jsonl"),
        )
        .unwrap();
        let db = dir.path().join("index.db");
        let mut writer = Store::open(&db).unwrap();
        crate::index::index_all(&mut writer, &dir.path().join("projects"), false).unwrap();
        let reader = Store::open(&db).unwrap();

        let snapshot = reader.snapshot().unwrap();
        let filters = SearchFilters::default();
        let (id, _) = reader
            .search_raw("gradient", 1, &filters)
            .unwrap()
            .remove(0);
        assert!(writer.delete_session_file(&file.to_string_lossy()).unwrap());
        assert!(reader
            .excerpt("gradient", id)
            .unwrap()
            .contains("[gradient]"));
        drop(snapshot);
        assert!(reader.excerpt("gradient", id).is_err());
    }

    #[test]
    fn quotes_each_term() {
        assert_eq!(compile_query("foo bar").as_deref(), Some("\"foo\" \"bar\""));
    }

    #[test]
    fn escapes_embedded_quotes_and_operators() {
        // a bare `-` or `OR` would be an FTS operator if unquoted; quoting neutralizes it.
        assert_eq!(
            compile_query("foo-bar OR baz").as_deref(),
            Some("\"foo-bar\" \"OR\" \"baz\"")
        );
        assert_eq!(
            compile_query("say \"hi\"").as_deref(),
            Some("\"say\" \"\"\"hi\"\"\"")
        );
    }

    #[test]
    fn any_query_ors_quoted_terms() {
        assert_eq!(
            compile_any_query("foo OR bar").as_deref(),
            Some("\"foo\" OR \"OR\" OR \"bar\"")
        );
    }

    #[test]
    fn empty_query_is_none() {
        assert_eq!(compile_query("   "), None);
        assert_eq!(compile_any_query("   "), None);
    }

    #[test]
    fn recency_boost_is_capped_and_halves_every_30_days() {
        let now = 1_000 * 86_400_000;
        assert!((recency_factor(Some(now), now) - 1.2).abs() < 1e-9);
        assert!((recency_factor(Some(now - 30 * 86_400_000), now) - 1.1).abs() < 1e-9);
        assert!(recency_factor(Some(now - 365 * 86_400_000), now) < 1.001);
        assert_eq!(recency_factor(None, now), 1.0);
        // A clearly better old match still beats a fresh weak one.
        assert!(-10.0 * recency_factor(Some(0), now) < -5.0 * recency_factor(Some(now), now));
    }
}
