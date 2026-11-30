//! `Store::recall`: prose passages sharing rare terms with a prompt.

use std::collections::{HashMap, HashSet};

use super::{SearchFilters, Store};
use crate::error::Result;
use crate::model::Block;
use crate::recall::{
    cut, escape, operational, terms, RecallHit, MAX_PROBES, MAX_RARE_TERMS, PASSAGE_CHARS,
    RARE_MIN, RARE_SHARE,
};
use crate::why::{is_meta_text, text_of};

/// Visible rowid ranges at most this many are asked one by one (FTS seeks
/// into each); more are covered by one scan of the term's rows checked
/// against them. ponytail: measured with the `worst_case_prompt_cost`
/// bench; retune there.
const RANGE_QUERIES: usize = 32;

/// The visible messages joined to their FTS rows, for the final query.
const VISIBLE: &str = "FROM messages_fts
     JOIN messages m ON m.id = messages_fts.rowid
     JOIN sessions s ON s.id = m.session_fk";

impl Store {
    /// Up to `limit` prose messages, one per session, that hold rare terms
    /// of `prompt`. Everything is measured on the rows `filters` let the
    /// caller see, never the rest of the index (a term in an unshared
    /// session must not change the answer): rare means in at most
    /// `max(RARE_MIN, RARE_SHARE x visible messages)` of them, counted with
    /// that bound so a common term stops early. Terms are single tokens,
    /// probed longest first (at most [`MAX_PROBES`]); a term with the stem
    /// of one already probed is skipped; at most [`MAX_RARE_TERMS`] are kept.
    /// A hit holds at least 3 of them when the query has 3 or more, else 2;
    /// a query with one rare term recalls nothing. Prose means role
    /// user or assistant, every block text, not meta, not a compaction
    /// summary, and not operational (commands, URLs, code: checked on the
    /// whole message, before the per-session pick). Ordered by rare-term
    /// count, then bm25.
    pub fn recall(
        &self,
        prompt: &str,
        filters: &SearchFilters,
        limit: usize,
    ) -> Result<Vec<RecallHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        // One read snapshot for the ranges, the postings and the final query
        // (a write between them could otherwise mix two states). Dropped,
        // it rolls back: recall writes only its temp stem table.
        let _snapshot = self.conn.unchecked_transaction()?;
        // Everything is counted on the visible messages: as exact rowid
        // ranges, their size is the denominator.
        let ranges = self.visible_ranges(filters)?;
        let total: i64 = ranges.iter().map(|(a, b)| b - a + 1).sum();
        let threshold = RARE_MIN.max((total as f64 * RARE_SHARE).ceil() as i64);
        let probes: Vec<String> = terms(prompt).into_iter().take(MAX_PROBES).collect();
        let stems = self.stems(&probes)?;
        let mut probed = HashSet::new();
        let mut rare: Vec<String> = Vec::new();
        let mut held: HashMap<i64, usize> = HashMap::new();
        for (term, stem) in probes.into_iter().zip(stems) {
            // `migrate` and `migrations` are one term to FTS: count it once.
            if !probed.insert(stem) {
                continue;
            }
            // A rare term's visible rows are few by definition: fetch them,
            // bounded, and count, match and choose candidates from them.
            let rows = self.visible_postings(&escape(&term), &ranges, threshold + 1)?;
            if rows.is_empty() || rows.len() as i64 > threshold {
                continue;
            }
            for id in rows {
                *held.entry(id).or_default() += 1;
            }
            rare.push(term);
            if rare.len() == MAX_RARE_TERMS {
                break;
            }
        }
        // Three rare terms when the query has three or more, else two: a
        // query with one rare term recalls nothing.
        let need = if rare.len() >= 3 { 3 } else { 2 };
        let candidates: Vec<i64> = held
            .iter()
            .filter(|(_, n)| **n >= need)
            .map(|(id, _)| *id)
            .collect();
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let any_rare = rare
            .iter()
            .map(|t| escape(t))
            .collect::<Vec<_>>()
            .join(" OR ");
        let mut p: Vec<Box<dyn rusqlite::ToSql>> = vec![
            Box::new(any_rare),
            Box::new(serde_json::to_string(&candidates).unwrap_or_else(|_| "[]".into())),
        ];
        let scope = filters.session_sql(3, &mut p);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT m.id, s.session_id, COALESCE(s.source_kind,'claude'), COALESCE(s.title,''),
                    COALESCE(s.project_name,''), COALESCE(s.file_path,''), m.role, m.ts, m.line_no,
                    COALESCE(m.content_json,'[]'), bm25(messages_fts)
             {VISIBLE}
             WHERE messages_fts MATCH ?1
               AND messages_fts.rowid IN (SELECT value FROM json_each(?2))
               AND m.role IN ('user','assistant')
               AND COALESCE(m.is_compact_summary,0) = 0
               AND COALESCE(m.is_meta,0) = 0{scope}"
        ))?;
        let mut rows = stmt.query(rusqlite::params_from_iter(p.iter()))?;
        let mut best: HashMap<String, RecallHit> = HashMap::new();
        while let Some(r) = rows.next()? {
            let blocks: Vec<Block> =
                serde_json::from_str(&r.get::<_, String>(9)?).unwrap_or_default();
            // Prose only: tool calls, tool results, thinking are not.
            if blocks.is_empty() || !blocks.iter().all(|b| matches!(b, Block::Text { .. })) {
                continue;
            }
            let text = text_of(&blocks);
            let role: String = r.get(6)?;
            // Meta text in rows indexed before the `isMeta` flag was read;
            // operational content anywhere in the message, not only in the cut.
            if text.is_empty() || (role == "user" && is_meta_text(&text)) || operational(&text) {
                continue;
            }
            let hit = RecallHit {
                session_id: r.get(1)?,
                source: r.get(2)?,
                title: r.get(3)?,
                project: r.get(4)?,
                file_path: r.get(5)?,
                role,
                ts: r.get(7)?,
                line_no: r.get(8)?,
                rare: held.get(&r.get::<_, i64>(0)?).copied().unwrap_or(0),
                rank: r.get(10)?,
                passage: cut(&text, &rare),
            };
            match best.get(&hit.session_id) {
                Some(b) if !better(&hit, b) => {}
                _ => {
                    best.insert(hit.session_id.clone(), hit);
                }
            }
        }
        let mut hits: Vec<RecallHit> = best.into_values().collect();
        hits.sort_by(|a, b| {
            if better(a, b) {
                std::cmp::Ordering::Less
            } else if better(b, a) {
                std::cmp::Ordering::Greater
            } else {
                a.session_id.cmp(&b.session_id)
            }
        });
        hits.truncate(limit);
        debug_assert!(hits
            .iter()
            .all(|h| h.passage.chars().count() <= PASSAGE_CHARS + 2));
        Ok(hits)
    }

    /// The visible messages as sorted, disjoint rowid ranges that hold only
    /// visible messages. A session's messages are written together, so its
    /// ids are usually one run (checked: `count == max - min + 1`); a session
    /// whose ids are not is split into its runs. Adjacent ranges merge.
    fn visible_ranges(&self, filters: &SearchFilters) -> Result<Vec<(i64, i64)>> {
        let mut p: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        let scope = filters.session_sql(1, &mut p);
        let per_session: Vec<(i64, i64, i64, i64)> = self
            .conn
            .prepare(&format!(
                "SELECT s.id, min(m.id), max(m.id), count(*)
                 FROM messages m JOIN sessions s ON s.id = m.session_fk
                 WHERE 1=1{scope} GROUP BY s.id"
            ))?
            .query_map(rusqlite::params_from_iter(p.iter()), |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut ranges: Vec<(i64, i64)> = Vec::new();
        let mut ids = self
            .conn
            .prepare_cached("SELECT id FROM messages WHERE session_fk=?1 ORDER BY id")?;
        for (session, lo, hi, n) in per_session {
            if hi - lo + 1 == n {
                ranges.push((lo, hi));
                continue;
            }
            let mut run: Option<(i64, i64)> = None;
            for id in ids.query_map([session], |r| r.get::<_, i64>(0))? {
                let id = id?;
                run = match run {
                    Some((a, b)) if id == b + 1 => Some((a, id)),
                    Some(done) => {
                        ranges.push(done);
                        Some((id, id))
                    }
                    None => Some((id, id)),
                };
            }
            ranges.extend(run);
        }
        ranges.sort_unstable();
        let mut merged: Vec<(i64, i64)> = Vec::with_capacity(ranges.len());
        for (a, b) in ranges {
            match merged.last_mut() {
                Some(last) if a == last.1 + 1 => last.1 = b,
                _ => merged.push((a, b)),
            }
        }
        Ok(merged)
    }

    /// Up to `bound` visible rows (as `ranges`) holding the FTS phrase
    /// `phrase`. Few ranges: FTS seeks into each. Many: one scan of the
    /// term's rows across their whole span, each checked against `ranges`.
    /// Either way it stops at `bound`.
    fn visible_postings(
        &self,
        phrase: &str,
        ranges: &[(i64, i64)],
        bound: i64,
    ) -> Result<Vec<i64>> {
        let mut out = Vec::new();
        let (Some(first), Some(last)) = (ranges.first(), ranges.last()) else {
            return Ok(out);
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT rowid FROM messages_fts
             WHERE messages_fts MATCH ?1 AND rowid BETWEEN ?2 AND ?3 LIMIT ?4",
        )?;
        if ranges.len() <= RANGE_QUERIES {
            for &(a, b) in ranges {
                let left = bound - out.len() as i64;
                for id in stmt.query_map(rusqlite::params![phrase, a, b, left], |r| r.get(0))? {
                    out.push(id?);
                }
                if out.len() as i64 >= bound {
                    break;
                }
            }
            return Ok(out);
        }
        let mut rows = stmt.query(rusqlite::params![phrase, first.0, last.1, i64::MAX])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let inside = ranges
                .get(ranges.partition_point(|&(_, b)| b < id))
                .is_some_and(|&(a, _)| a <= id);
            if inside {
                out.push(id);
                if out.len() as i64 >= bound {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Each term's stem as `messages_fts` stores it, from SQLite's own porter
    /// tokenizer (a temp FTS5 table with the index's tokenizer, read through
    /// fts5vocab), so stems never drift from what MATCH does.
    fn stems(&self, terms: &[String]) -> Result<Vec<String>> {
        self.conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS temp.recall_terms
               USING fts5(t, tokenize='porter unicode61 remove_diacritics 1');
             CREATE VIRTUAL TABLE IF NOT EXISTS temp.recall_stems
               USING fts5vocab(temp, recall_terms, instance);
             DELETE FROM temp.recall_terms;",
        )?;
        let mut insert = self
            .conn
            .prepare_cached("INSERT INTO temp.recall_terms(rowid, t) VALUES (?1, ?2)")?;
        for (i, t) in terms.iter().enumerate() {
            insert.execute(rusqlite::params![i as i64, t])?;
        }
        let mut stems: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();
        let mut read = self
            .conn
            .prepare_cached("SELECT doc, term FROM temp.recall_stems")?;
        for row in read.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
            let (doc, stem) = row?;
            if let Some(s) = stems.get_mut(doc as usize) {
                *s = stem;
            }
        }
        Ok(stems)
    }
}

/// More rare terms first, then the better (lower) bm25.
fn better(a: &RecallHit, b: &RecallHit) -> bool {
    a.rare > b.rare || (a.rare == b.rare && a.rank < b.rank)
}
