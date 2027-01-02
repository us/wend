//! Edit spans in the index: written with each session, backfilled once for
//! indexes from before v7, and looked up by `why`.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};

use super::{schema, SearchFilters, Store, PARSER_VERSION};
use crate::error::Result;
use crate::model::{Block, Routed};
use crate::parser::routing;
use crate::why::{
    is_meta_text, key_cmp, order, path_qualifies, root_contains, without_paste_tags, Key, Span,
    WhyHit, WhyQuery,
};

pub(super) use crate::why::{is_meta_text as is_meta, text_of};

/// The last characters of assistant text kept before an edit.
const BEFORE_CHARS: usize = 600;
/// A user message shorter than this ("go", "yes do it") is a go-ahead; the
/// previous substantive one is shown with it.
const GO_AHEAD_CHARS: usize = 20;

pub(super) fn insert_spans(c: &Connection, session_fk: i64, spans: &[Span]) -> Result<()> {
    let mut stmt = c.prepare_cached(
        "INSERT INTO edit_spans(session_fk, line_no, file, hash) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for s in spans {
        stmt.execute(params![session_fk, s.line_no, s.file, s.hash])?;
    }
    Ok(())
}

fn blocks(content_json: &str) -> Vec<Block> {
    serde_json::from_str(content_json).unwrap_or_default()
}

/// One edit (message line, file) of a session that matched some hashes.
struct Edit {
    line_no: i64,
    file: String,
    ts: Option<i64>,
    hashes: HashSet<i64>,
}

struct Candidate {
    session_fk: i64,
    session_id: String,
    source: String,
    title: String,
    project: String,
    project_path: Option<String>,
    file_path: String,
    last_ts: Option<i64>,
    edits: BTreeMap<(i64, String), Edit>,
}

impl Store {
    /// Fill `edit_spans` for sessions indexed before v7 with the extractor
    /// `replace_session` uses, then stamp v7; then, once, mark `is_meta` from
    /// Claude Code's `isMeta` flag in rows indexed before the flag was read
    /// ([`Store::backfill_meta`], v8). Returns how many sessions got spans:
    /// 0 when the index already had them. Run it where nothing else writes
    /// the index (`wend index`); a server that must not hold its writer lock
    /// that long calls [`Store::backfill_spans_step`] instead.
    pub fn backfill_spans(&mut self) -> Result<usize> {
        let (mut after, mut filled) = (0, 0);
        while let Some((last, n)) = self.backfill_spans_step(after, usize::MAX)? {
            after = last;
            filled += n;
        }
        self.backfill_meta()?;
        Ok(filled)
    }

    /// Set `messages.is_meta` for rows whose transcript line carries Claude
    /// Code's `isMeta: true`, in sessions indexed before the parser read the
    /// flag: each indexed Claude Code transcript still on disk is read, and
    /// its flagged lines' rows are updated in place, so session ids, and the
    /// chunks and vectors keyed to them, are kept (a re-parse would drop
    /// them). A transcript that is gone keeps the text heuristic. Runs once,
    /// on a v7 index, and stamps v8. Returns how many rows it marked.
    pub fn backfill_meta(&mut self) -> Result<usize> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        // Spans first (a v6 index), and once.
        if version != schema::SPANS_VERSION {
            return Ok(0);
        }
        let sessions: Vec<(i64, String)> = self
            .conn
            .prepare("SELECT id, COALESCE(file_path,'') FROM sessions WHERE source_kind='claude'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut marked = 0;
        for (pk, path) in sessions {
            let mut flagged: Vec<i64> = Vec::new();
            lines_with(&path, "isMeta", |line_no, v| {
                if v.get("isMeta").and_then(serde_json::Value::as_bool) == Some(true) {
                    flagged.push(line_no as i64);
                }
            });
            if flagged.is_empty() {
                continue;
            }
            let tx = self.conn.transaction()?;
            for line_no in flagged {
                marked += tx.execute(
                    "UPDATE messages SET is_meta=1
                     WHERE session_fk=?1 AND line_no=?2 AND COALESCE(is_meta,0)=0",
                    params![pk, line_no],
                )?;
            }
            tx.commit()?;
        }
        self.conn
            .pragma_update(None, "user_version", schema::SCHEMA_VERSION)?;
        Ok(marked)
    }

    /// Mend the rows of messages typed while the agent worked in transcripts an
    /// older parser read: it kept them without their text and as the program's.
    /// In place, as [`Store::backfill_meta`], so chunks and vectors stay. A
    /// transcript read to its end gets the parser's number and is not read for
    /// this again; one that is gone keeps the old one. Returns how many rows it
    /// mended. Run it after the index is up to date, where nothing else writes.
    pub fn backfill_typed(&mut self) -> Result<usize> {
        let files: Vec<String> = self
            .conn
            .prepare(
                "SELECT path FROM session_files
                 WHERE source_kind='claude' AND COALESCE(parser_version,0)<?1",
            )?
            .query_map([PARSER_VERSION], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut mended = 0;
        for path in files {
            let mut typed = Vec::new();
            let whole = lines_with(&path, routing::QUEUED, |line_no, v| {
                if let Routed::Message(m) = routing::route(&v, line_no) {
                    if m.subtype.as_deref() == Some(routing::QUEUED) {
                        typed.push(m);
                    }
                }
            });
            if !whole {
                continue;
            }
            let tx = self.conn.transaction()?;
            for m in typed {
                mended += tx.execute(
                    "UPDATE messages SET type=?3, subtype=?4, role=?5, content_json=?6,
                            text_for_fts=?7, is_meta=?8
                     WHERE line_no=?2 AND type='attachment' AND uuid IS ?9
                       AND session_fk IN (SELECT id FROM sessions WHERE file_path=?1)",
                    params![
                        path,
                        m.line_no as i64,
                        m.rec_type,
                        m.subtype,
                        m.role,
                        serde_json::to_string(&m.blocks).unwrap_or_default(),
                        m.fts_text,
                        is_meta(&text_of(&m.blocks)) as i64,
                        m.uuid,
                    ],
                )?;
            }
            tx.execute(
                "UPDATE session_files SET parser_version=?2 WHERE path=?1",
                params![path, PARSER_VERSION],
            )?;
            tx.commit()?;
        }
        Ok(mended)
    }

    /// One step of [`Store::backfill_spans`]: fill up to `max` sessions whose
    /// row id is above `after`, each in its own transaction (delete then
    /// insert, so a rerun is harmless). Returns the last row id filled and
    /// how many, or `None` once nothing is left: v7 is stamped then (and
    /// `None` at once when it already is). Sessions re-indexed between steps
    /// get new, higher ids, so they are filled again, harmlessly.
    pub fn backfill_spans_step(&mut self, after: i64, max: usize) -> Result<Option<(i64, usize)>> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version >= schema::SPANS_VERSION {
            return Ok(None);
        }
        let sessions: Vec<i64> = self
            .conn
            .prepare(
                "SELECT id FROM sessions WHERE source_kind='claude' AND id>?1 ORDER BY id LIMIT ?2",
            )?
            .query_map(
                params![after, i64::try_from(max).unwrap_or(i64::MAX)],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?;
        let Some(&last) = sessions.last() else {
            self.conn
                .pragma_update(None, "user_version", schema::SPANS_VERSION)?;
            return Ok(None);
        };
        for pk in &sessions {
            let tx = self.conn.transaction()?;
            let rows: Vec<(i64, Vec<Block>)> = tx
                .prepare(
                    "SELECT line_no, COALESCE(content_json,'[]') FROM messages
                     WHERE session_fk=?1 ORDER BY line_no",
                )?
                .query_map(params![pk], |r| {
                    Ok((r.get(0)?, blocks(&r.get::<_, String>(1)?)))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let spans = crate::why::extract_spans(rows.iter().map(|(l, b)| (*l, b.as_slice())));
            tx.execute("DELETE FROM edit_spans WHERE session_fk=?1", params![pk])?;
            insert_spans(&tx, *pk, &spans)?;
            tx.commit()?;
        }
        Ok(Some((last, sessions.len())))
    }

    /// Sessions that wrote some of `q.hashes`, best first by
    /// [`crate::why::order`], at most `q.limit`, each with its best edit and
    /// the passage before it. An edit qualifies when a suffix of its file
    /// path is the blamed file's repository-relative path (`q.path_hash`)
    /// and it is in the asking repository: inside the checkout root
    /// (`q.root_hash`), or in a session `session_repo(transcript path)` vouches
    /// for (it compares repository fingerprints, and is asked only about
    /// sessions that edited a file of that path).
    pub fn why(
        &self,
        q: &WhyQuery,
        filters: &SearchFilters,
        session_repo: &dyn Fn(&str) -> bool,
    ) -> Result<Vec<WhyHit>> {
        if q.hashes.is_empty() || q.limit == 0 {
            return Ok(Vec::new());
        }
        let mut p: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(
            serde_json::to_string(&q.hashes).unwrap_or_else(|_| "[]".into()),
        )];
        let filter_sql = filters.session_sql(2, &mut p);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT s.id, s.session_id, COALESCE(s.source_kind,'claude'), COALESCE(s.title,''),
                    COALESCE(s.project_name,''), s.project_path, COALESCE(s.file_path,''), s.last_ts,
                    e.line_no, e.file, e.hash,
                    (SELECT m.ts FROM messages m WHERE m.session_fk=e.session_fk AND m.line_no=e.line_no LIMIT 1)
             FROM edit_spans e JOIN sessions s ON s.id = e.session_fk
             WHERE e.hash IN (SELECT value FROM json_each(?1)){filter_sql}"
        ))?;
        let mut rows = stmt.query(rusqlite::params_from_iter(p.iter()))?;
        let mut found: HashMap<i64, Candidate> = HashMap::new();
        while let Some(r) = rows.next()? {
            let pk: i64 = r.get(0)?;
            let c = match found.entry(pk) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => e.insert(Candidate {
                    session_fk: pk,
                    session_id: r.get(1)?,
                    source: r.get(2)?,
                    title: r.get(3)?,
                    project: r.get(4)?,
                    project_path: r.get(5)?,
                    file_path: r.get(6)?,
                    last_ts: r.get(7)?,
                    edits: BTreeMap::new(),
                }),
            };
            let (line_no, file): (i64, String) = (r.get(8)?, r.get(9)?);
            let ts: Option<i64> = r.get(11)?;
            c.edits
                .entry((line_no, file.clone()))
                .or_insert_with(|| Edit {
                    line_no,
                    file,
                    ts,
                    hashes: HashSet::new(),
                })
                .hashes
                .insert(r.get(10)?);
        }
        let mut hits: Vec<(i64, WhyHit)> = found
            .into_values()
            .filter_map(|c| best_edit(c, q, session_repo))
            .collect();
        hits.sort_by(|a, b| order(&a.1, &b.1));
        hits.truncate(q.limit);
        for (pk, h) in &mut hits {
            self.fill_passage(*pk, h)?;
        }
        Ok(hits.into_iter().map(|(_, h)| h).collect())
    }

    /// The project folder of the session whose transcript is `file_path`.
    pub fn project_path_of(&self, file_path: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT project_path FROM sessions WHERE file_path=?1 LIMIT 1",
                params![file_path],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// The nearest real user message before the edit (and the previous
    /// substantive one when it is a short go-ahead or was typed mid-turn), and the last assistant
    /// text between it and the edit.
    fn fill_passage(&self, session_fk: i64, h: &mut WhyHit) -> Result<()> {
        let mut stmt = self.conn.prepare(
            "SELECT line_no, COALESCE(role,''), COALESCE(content_json,'[]'), is_meta,
                    COALESCE(is_compact_summary,0), COALESCE(subtype,'')
             FROM messages WHERE session_fk=?1 AND line_no<=?2 ORDER BY line_no DESC",
        )?;
        let mut rows = stmt.query(params![session_fk, h.line_no])?;
        let mut assistant: Vec<String> = Vec::new();
        while let Some(r) = rows.next()? {
            let role: String = r.get(1)?;
            let text = text_of(&blocks(&r.get::<_, String>(2)?));
            if text.is_empty() {
                continue; // tool calls or tool results only
            }
            if role == "assistant" {
                if h.ask.is_none() {
                    assistant.push(text);
                }
                continue;
            }
            let compact: i64 = r.get(4)?;
            let meta = r
                .get::<_, Option<i64>>(3)?
                .map_or_else(|| is_meta_text(&text), |m| m != 0);
            if role != "user" || compact != 0 || meta {
                continue;
            }
            let text = without_paste_tags(&text).trim().to_string();
            // Short, or said in passing while the agent worked: not the request.
            let aside =
                text.chars().count() < GO_AHEAD_CHARS || r.get::<_, String>(5)? == routing::QUEUED;
            if h.ask.is_none() {
                h.ask = Some(text);
                h.ask_line = Some(r.get(0)?);
                if !aside {
                    break;
                }
            } else if !aside {
                h.context = Some(text);
                break;
            }
        }
        assistant.reverse();
        let all = assistant.join("\n");
        let skip = all.chars().count().saturating_sub(BEFORE_CHARS);
        h.before = all.chars().skip(skip).collect();
        Ok(())
    }
}

/// Call `f` with the number (the parser's own: 1-based physical lines) and the
/// value of each line of a transcript that holds `word`. False when it could not
/// be read to its end.
fn lines_with(path: &str, word: &str, mut f: impl FnMut(usize, serde_json::Value)) -> bool {
    let Ok(file) = crate::parser::open_transcript(std::path::Path::new(path)) else {
        return false;
    };
    for (i, line) in std::io::BufRead::lines(file).enumerate() {
        let line = match line {
            Ok(l) => l,
            // As the parser: only a bad UTF-8 line is consumed; any other read
            // error (EIO, a directory) repeats forever.
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => continue,
            Err(_) => return false,
        };
        if !line.contains(word) {
            continue;
        }
        if let Ok(v) = crate::parser::json_line(&line) {
            f(i + 1, v);
        }
    }
    true
}

/// The session's best edit by the one sort key, as a hit (passage empty).
fn best_edit(
    c: Candidate,
    q: &WhyQuery,
    session_repo: &dyn Fn(&str) -> bool,
) -> Option<(i64, WhyHit)> {
    let edits_path = |e: &Edit| q.path_hash.is_some_and(|h| path_qualifies(&e.file, h));
    let session_in_repo = c.edits.values().any(edits_path) && session_repo(&c.file_path);
    let score = |e: &Edit| {
        let target = e.hashes.contains(&q.target);
        let qualified = edits_path(e)
            && (session_in_repo || q.root_hash.is_some_and(|h| root_contains(&e.file, h)));
        let (before, distance) = match (e.ts, q.commit_time) {
            (Some(t), Some(ct)) => (t <= ct, Some((t - ct).abs())),
            (_, None) => (true, None),
            (None, Some(_)) => (false, None),
        };
        (target, qualified, before, distance)
    };
    let key = |e: &Edit| {
        let (target, qualified, before, distance) = score(e);
        (
            Key {
                target,
                qualified,
                before,
                distance,
                matched: e.hashes.len(),
                last_ts: c.last_ts,
                session_id: "",
            },
            e.line_no,
        )
    };
    // Ties keep the earliest edit.
    let best = c.edits.values().min_by(|a, b| {
        let (ka, la) = key(a);
        let (kb, lb) = key(b);
        key_cmp(&ka, &kb).then(la.cmp(&lb))
    })?;
    let (target, qualified, before_commit, distance_ms) = score(best);
    let mut also: Vec<i64> = c
        .edits
        .values()
        .filter(|e| e.line_no != best.line_no && e.hashes.contains(&q.target))
        .map(|e| e.line_no)
        .collect();
    also.sort_unstable();
    also.dedup();
    let matched = c
        .edits
        .values()
        .flat_map(|e| e.hashes.iter())
        .collect::<HashSet<_>>()
        .len();
    Some((
        c.session_fk,
        WhyHit {
            session_id: c.session_id,
            source: c.source,
            title: c.title,
            project: c.project,
            project_path: c.project_path,
            file_path: c.file_path,
            last_ts: c.last_ts,
            target,
            qualified,
            before_commit,
            distance_ms,
            matched,
            line_no: best.line_no,
            ts: best.ts,
            file: best.file.clone(),
            also,
            ask: None,
            ask_line: None,
            context: None,
            before: String::new(),
        },
    ))
}
