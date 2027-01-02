//! SQLite-backed index: schema, idempotent per-file writes, and keyword search.
//!
//! One [`Store`] owns a single [`rusqlite::Connection`]. WAL mode allows other
//! processes to read concurrently; within a process all access goes through the
//! one connection (a CLI invocation does one job and exits).

mod keep;
pub mod schema;
mod why;
mod why_shell;
pub use why::{why_subagents, SubagentHit};
pub use why_shell::{FolderInRepo, LocalText};

use crate::error::Result;
use crate::index::AssembledSession;
use crate::search::now_ms;
use crate::why::{is_injected_text, is_meta_text, is_typed_text};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};

/// One keyword-search result row (message-level; grouped to sessions in search step).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SearchHit {
    pub session_id: String,
    pub source: String,
    pub title: String,
    pub project: String,
    pub line_no: i64,
    pub snippet: String,
    /// FTS5 bm25 score (lower is a better match).
    pub rank: f64,
    /// The session's last message time (ms since epoch), for recency.
    #[serde(default)]
    pub last_ts: Option<i64>,
    /// `title` or `body`: which tier of [`crate::search::search`] found it.
    #[serde(default)]
    pub tier: String,
    /// The value `search` ranked by (lower is better): bm25 for titles,
    /// bm25 x recency x source weight for bodies. Lets hits from different
    /// indexes be merged.
    #[serde(default)]
    pub score: f64,
    /// The session's transcript path, so a server can re-check exactly the
    /// file it authorized.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file_path: String,
}

/// Narrow a search. Every field is optional; `Default` matches everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchFilters {
    /// `user` or `assistant` (titles have no role).
    pub role: Option<String>,
    /// `claude`, `codex` or `opencode`.
    pub source: Option<String>,
    /// Substring of the project path or name.
    pub project: Option<String>,
    /// Sessions whose last message is at or after this time (ms since epoch).
    pub since_ms: Option<i64>,
    /// Only sessions whose file path is in this list; `Some(empty)` matches
    /// nothing.
    pub paths: Option<Vec<String>>,
}

impl SearchFilters {
    /// SQL for the session-level filters, appended after a WHERE, with its
    /// parameters (numbered from `first`).
    fn session_sql(&self, first: usize, params: &mut Vec<Box<dyn rusqlite::ToSql>>) -> String {
        let mut sql = String::new();
        let mut n = first;
        if let Some(source) = &self.source {
            sql.push_str(&format!(" AND s.source_kind = ?{n}"));
            params.push(Box::new(source.clone()));
            n += 1;
        }
        if let Some(project) = &self.project {
            sql.push_str(&format!(
                " AND (instr(lower(COALESCE(s.project_path,'')), lower(?{n})) > 0 OR instr(lower(COALESCE(s.project_name,'')), lower(?{n})) > 0)"
            ));
            params.push(Box::new(project.clone()));
            n += 1;
        }
        if let Some(since) = self.since_ms {
            sql.push_str(&format!(" AND s.last_ts >= ?{n}"));
            params.push(Box::new(since));
            n += 1;
        }
        if let Some(paths) = &self.paths {
            // One JSON parameter, any length.
            sql.push_str(&format!(
                " AND s.file_path IN (SELECT value FROM json_each(?{n}))"
            ));
            params.push(Box::new(
                serde_json::to_string(paths).unwrap_or_else(|_| "[]".into()),
            ));
        }
        sql
    }
}

/// File stat used for incremental indexing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStat {
    pub mtime_ns: i64,
    pub size: i64,
}

/// A resolved session reference (for show/resume/name/export).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SessionRef {
    pub pk: i64,
    pub session_id: String,
    pub source: String,
    pub project_path: Option<String>,
    pub title: String,
}

/// A stored message row, for rendering a transcript.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MessageRow {
    pub line_no: i64,
    pub rec_type: String,
    pub role: Option<String>,
    pub ts: Option<i64>,
    pub content_json: String,
    /// Text the harness wrote (hook output, skill bodies, reminders), not
    /// something the user or the assistant said. Absent from older servers.
    #[serde(default)]
    pub is_meta: bool,
}

/// A lightweight session summary, for the topology view.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionBrief {
    pub pk: i64,
    pub session_id: String,
    pub source: String,
    pub project_path: Option<String>,
    pub project_name: Option<String>,
    pub title: String,
    pub last_ts: Option<i64>,
    pub message_count: i64,
}

/// A chunk vector with metadata, for brute-force semantic search.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkVec {
    pub session_id: String,
    pub source: String,
    pub title: String,
    pub project: String,
    /// The chunk's own text (used as the result snippet).
    pub text: String,
    pub vec: Vec<f32>,
}

/// A case awaiting insertion: what the agent had just done, and what the user
/// said back, verbatim.
#[derive(Debug, Clone)]
pub struct NewCase {
    pub situation: String,
    pub reaction: String,
    /// `messages.id` of the reaction, for provenance and its timestamp.
    pub src_message_fk: i64,
}

/// An embedded case, ready to rank.
#[derive(Debug, Clone)]
pub struct CaseVec {
    pub id: i64,
    pub session_id: String,
    pub project: String,
    pub situation: String,
    pub reaction: String,
    pub ts: Option<i64>,
    pub vec: Vec<f32>,
}

/// One raw transcript row, with the fields the turn assembler needs.
#[derive(Debug, Clone)]
pub struct TurnRow {
    pub id: i64,
    pub line_no: i64,
    pub role: String,
    pub ts: Option<i64>,
    pub content_json: String,
    pub is_sidechain: bool,
    pub is_compact_summary: bool,
    pub is_meta: bool,
}

/// A worktree-state record linking a session to its origin repo.
#[derive(Debug, Clone, PartialEq)]
pub struct WorktreeInfo {
    pub session_pk: i64,
    pub original_cwd: Option<String>,
    pub worktree_name: Option<String>,
    pub branch: Option<String>,
    pub continues_session_id: Option<String>,
}

/// One typed message for the flow dump (`wend messages`, self-analysis).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ProseMessage {
    pub session_id: String,
    pub source: String,
    pub project: String,
    pub title: String,
    pub ts: Option<i64>,
    pub line_no: i64,
    pub text: String,
}

/// A stored compaction-boundary row, for recovery.
#[derive(Debug, Clone, PartialEq)]
pub struct BoundaryRow {
    pub line_no: i64,
    pub trigger: Option<String>,
    pub pre_tokens: Option<i64>,
    pub post_tokens: Option<i64>,
    pub logical_parent_uuid: Option<String>,
}

pub struct Store {
    conn: Connection,
}

/// Switch a file to WAL; a no-op once it is. SQLite does not wait for the lock
/// this needs, whatever the busy timeout says, so two first runs at the same
/// time would fail: try again for as long as that timeout.
fn use_wal(conn: &Connection) -> Result<()> {
    let give_up = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        // The mode comes back as a row ("memory" for an in-memory database).
        match conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(())) {
            Err(e)
                if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                    && std::time::Instant::now() < give_up =>
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            done => return Ok(done?),
        }
    }
}

impl Store {
    /// Open (creating if needed) the index at `path`.
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut conn = Connection::open(path)?;
        // Every transaction here writes. Taking the write lock at its start
        // waits for another wend; taking it after a read fails at once.
        conn.set_transaction_behavior(rusqlite::TransactionBehavior::Immediate);
        Self::init(&conn)?;
        #[cfg(unix)]
        restrict_perms(path);
        Ok(Store { conn })
    }

    /// In-memory store for tests.
    pub fn open_in_memory() -> Result<Store> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        Ok(Store { conn })
    }

    fn init(conn: &Connection) -> Result<()> {
        use rusqlite::functions::FunctionFlags;
        // [`is_typed_text`] for [`TYPED`]: a query filters before its LIMIT.
        conn.create_scalar_function(
            "wend_typed",
            2,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| {
                let text = ctx.get_raw(0).as_str().unwrap_or("");
                Ok(is_typed_text(text, ctx.get::<bool>(1)?))
            },
        )?;
        // First: the steps below wait for another wend too.
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        use_wal(conn)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?; // required for ON DELETE CASCADE
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        // 64 MB: with the default of 2 MB a large index is read from the disk
        // again and again while it is written.
        conn.pragma_update(None, "cache_size", -65536)?;
        // Zero what a delete frees (rows, and the FTS segments an `optimize`
        // replaces), so a deleted session's text does not linger in free
        // space.
        conn.pragma_update(None, "secure_delete", true)?;
        schema::migrate(conn)?;
        Ok(())
    }

    /// Return the recorded stat for a file, if it has been indexed.
    pub fn file_stat(&self, file_path: &str) -> Result<Option<FileStat>> {
        match self.conn.query_row(
            "SELECT mtime_ns, size FROM session_files WHERE path=?1",
            params![file_path],
            |r| {
                Ok(FileStat {
                    mtime_ns: r.get(0)?,
                    size: r.get(1)?,
                })
            },
        ) {
            Ok(stat) => Ok(Some(stat)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Idempotently (re)write all rows for one session file in a single
    /// transaction: delete everything keyed to the file, then re-insert.
    pub fn replace_session(&mut self, s: &AssembledSession) -> Result<()> {
        let tx = self.conn.transaction()?;
        write_session(&tx, s)?;
        tx.commit()?;
        Ok(())
    }

    /// [`Store::replace_session`] for a file on the person's own machine, where
    /// the index may hold the only copy: messages the file lost stay, and are
    /// added to `s`. A server uses the other one: it must drop what an upload
    /// no longer holds.
    pub fn update_session(&mut self, s: &mut AssembledSession) -> Result<()> {
        let tx = self.conn.transaction()?;
        keep::keep_lost(&tx, s)?;
        write_session(&tx, s)?;
        tx.commit()?;
        Ok(())
    }

    /// Number of indexed sessions.
    pub fn session_count(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))?)
    }

    /// Number of indexed messages.
    pub fn message_count(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))?)
    }

    /// Session counts per source (`claude` / `codex` / `opencode`), for `doctor`.
    pub fn session_counts_by_source(&self) -> Result<Vec<(String, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT COALESCE(source_kind,'claude'), COUNT(*) FROM sessions
             GROUP BY COALESCE(source_kind,'claude') ORDER BY 1",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Number of foreign-key violations (should always be 0).
    pub fn foreign_key_violations(&self) -> Result<usize> {
        let mut stmt = self.conn.prepare("PRAGMA foreign_key_check")?;
        let count = stmt.query_map([], |_| Ok(()))?.count();
        Ok(count)
    }

    /// Run the FTS5 `integrity-check`; errors if the external-content index has
    /// drifted from the `messages` table.
    pub fn fts_integrity_check(&self) -> Result<()> {
        self.conn.execute(
            "INSERT INTO messages_fts(messages_fts, rank) VALUES('integrity-check', 1)",
            [],
        )?;
        Ok(())
    }

    /// The transcript path a session was indexed from.
    pub fn session_file_path(&self, session_pk: i64) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT file_path FROM sessions WHERE id=?1",
                params![session_pk],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Remove every row indexed from one transcript file (the inverse of
    /// [`Store::replace_session`]). Returns whether a session existed.
    ///
    /// An FTS5 delete only writes a marker: the deleted text's tokens stay in
    /// the segments (and in every `VACUUM INTO` copy) until a merge reaches
    /// them. `optimize` merges every segment now, which also drops what
    /// earlier replaces left. It costs about 0.25 s per 100k messages (debug
    /// build), so it runs here, on a real deletion, and never on a re-index.
    // ponytail: one optimize per call; a batch delete would want one per batch.
    pub fn delete_session_file(&mut self, file_path: &str) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let n = tx.execute(
            "DELETE FROM sessions WHERE file_path=?1",
            params![file_path],
        )?;
        tx.execute(
            "DELETE FROM relations WHERE source_path=?1",
            params![file_path],
        )?;
        if n > 0 {
            tx.execute_batch(
                "INSERT INTO messages_fts(messages_fts) VALUES('optimize');
                 INSERT INTO sessions_fts(sessions_fts) VALUES('optimize');",
            )?;
        }
        tx.commit()?;
        Ok(n > 0)
    }

    /// Drop the second row of a transcript that was indexed under two paths,
    /// `others` being (other, read) folder pairs. Only a row whose file is
    /// there, is the same file as the one indexed under the read path, and has
    /// no message and no name that row lacks: the index may be the only copy.
    // No FTS optimize, unlike a real deletion: the same text stays indexed.
    pub fn drop_linked_doubles(&mut self, others: &[(PathBuf, PathBuf)]) -> Result<()> {
        if others.is_empty() {
            return Ok(());
        }
        let rows: Vec<(i64, String)> = self
            .conn
            .prepare("SELECT id, file_path FROM sessions")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let real = |p: &Path| std::fs::canonicalize(p).ok();
        let doubles: Vec<(i64, String, PathBuf)> = rows
            .into_iter()
            .filter_map(|(pk, path)| {
                let read = others.iter().find_map(|(other, read)| {
                    let rest = Path::new(&path).strip_prefix(other).ok()?;
                    Some(read.join(rest))
                })?;
                let file = real(Path::new(&path))?;
                (real(&read)? == file).then_some((pk, path, read))
            })
            .collect();
        // The usual case, and it must not wait for another writer.
        if doubles.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        for (pk, path, read) in doubles {
            let Some(kept) = tx
                .query_row(
                    "SELECT id FROM sessions WHERE file_path=?1",
                    params![read.to_string_lossy()],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
            else {
                continue;
            };
            let more: bool = tx.query_row(
                "SELECT EXISTS(
                     SELECT ts, uuid, CASE WHEN uuid IS NULL THEN type END,
                            CASE WHEN uuid IS NULL THEN content_json END
                     FROM messages WHERE session_fk=?1
                     EXCEPT
                     SELECT ts, uuid, CASE WHEN uuid IS NULL THEN type END,
                            CASE WHEN uuid IS NULL THEN content_json END
                     FROM messages WHERE session_fk=?2)
                 OR EXISTS(
                     SELECT 1 FROM sessions d JOIN sessions k ON k.id=?2
                     WHERE d.id=?1 AND d.custom_title <> k.custom_title)",
                params![pk, kept],
                |r| r.get(0),
            )?;
            if more {
                continue;
            }
            // A name the user gave lives in the row only.
            tx.execute(
                "UPDATE sessions SET (custom_title, title) =
                     (SELECT custom_title, title FROM sessions WHERE id=?1)
                 WHERE id=?2 AND custom_title IS NULL
                   AND (SELECT custom_title FROM sessions WHERE id=?1) IS NOT NULL",
                params![pk, kept],
            )?;
            tx.execute("DELETE FROM sessions WHERE id=?1", params![pk])?;
            tx.execute("DELETE FROM relations WHERE source_path=?1", params![path])?;
            tx.execute("DELETE FROM session_files WHERE path=?1", params![path])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Find sessions whose id starts with `id_prefix` (most recent first).
    /// Returns up to `limit` candidates so the caller can disambiguate.
    pub fn find_sessions(&self, id_prefix: &str, limit: usize) -> Result<Vec<SessionRef>> {
        // Escape LIKE metacharacters so `_`/`%` in the prefix are literals; the
        // trailing `%` is our wildcard. Explicit ESCAPE keeps it correct.
        let escaped = id_prefix
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("{escaped}%");
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, COALESCE(source_kind,'claude'), project_path, COALESCE(title,'')
             FROM sessions WHERE session_id LIKE ?1 ESCAPE '\\'
             ORDER BY last_ts DESC NULLS LAST LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![pattern, limit as i64], |r| {
            Ok(SessionRef {
                pk: r.get(0)?,
                session_id: r.get(1)?,
                source: r.get(2)?,
                project_path: r.get(3)?,
                title: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Raw title/alias search over `sessions_fts` (best-first). One row per
    /// session already (titles are session-level). `line_no` is 0. A session
    /// named only by its first prompt is left to the body search.
    pub fn search_titles_raw(
        &self,
        match_query: &str,
        limit: usize,
        filters: &SearchFilters,
    ) -> Result<Vec<SearchHit>> {
        let mut params: Vec<Box<dyn rusqlite::ToSql>> =
            vec![Box::new(match_query.to_string()), Box::new(limit as i64)];
        let filter_sql = filters.session_sql(3, &mut params);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT s.session_id, COALESCE(s.source_kind,'claude'), COALESCE(s.title,''), COALESCE(s.project_name,''),
                    0 AS line_no,
                    snippet(sessions_fts, 0, '[', ']', '…', 12),
                    bm25(sessions_fts) AS rank,
                    s.last_ts, COALESCE(s.file_path,'')
             FROM sessions_fts
             JOIN sessions s ON s.id = sessions_fts.rowid
             WHERE sessions_fts MATCH ?1
               AND COALESCE(s.ai_title, s.custom_title) IS NOT NULL{filter_sql}
             ORDER BY rank
             LIMIT ?2",
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), hit_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Load a session's messages in line order (for `show`/`export`).
    pub fn session_messages(&self, session_pk: i64) -> Result<Vec<MessageRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT line_no, type, role, ts, COALESCE(content_json,'[]'), COALESCE(is_meta,0)
             FROM messages WHERE session_fk=?1 ORDER BY line_no",
        )?;
        let rows = stmt.query_map(params![session_pk], |r| {
            Ok(MessageRow {
                line_no: r.get(0)?,
                rec_type: r.get(1)?,
                role: r.get(2)?,
                ts: r.get(3)?,
                content_json: r.get(4)?,
                is_meta: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// All message uuids for a session (used by recovery to detect cross-file
    /// boundaries: a `logical_parent_uuid` not present here lives in another file).
    pub fn session_message_uuids(
        &self,
        session_pk: i64,
    ) -> Result<std::collections::HashSet<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT uuid FROM messages WHERE session_fk=?1 AND uuid IS NOT NULL")?;
        let rows = stmt.query_map(params![session_pk], |r| r.get::<_, String>(0))?;
        let mut set = std::collections::HashSet::new();
        for r in rows {
            set.insert(r?);
        }
        Ok(set)
    }

    /// Session pks that have no chunks yet (need chunking before embedding).
    /// Session pks with no chunks **of this kind** yet.
    ///
    /// Kind-aware on purpose: it used to test for any chunk at all, so once a
    /// session had cases it would never be prose-chunked again (or vice versa),
    /// silently shrinking whichever index ran second.
    pub fn sessions_without_chunks(&self, kind: &str) -> Result<Vec<i64>> {
        // Chronological: case building dedups reactions globally and keeps the
        // first one it sees, so "first seen" has to mean "said earliest".
        // Unordered, a later restatement processed first would suppress the
        // original — and once suppressed it never reappears.
        let mut stmt = self.conn.prepare(
            "SELECT id FROM sessions
             WHERE id NOT IN (SELECT session_fk FROM chunks WHERE kind = ?1)
             ORDER BY first_ts ASC NULLS LAST, id ASC",
        )?;
        let rows = stmt.query_map(params![kind], |r| r.get(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Ordered text of the user's OWN prompts for a session (assistant/tool/log/
    /// boilerplate excluded, see [`is_typed_text`]): the input to chunking. What
    /// you asked defines the topic and keeps the embed corpus small and fast.
    pub fn semantic_messages(&self, session_pk: i64) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT m.text_for_fts FROM messages m
             WHERE m.session_fk=?1 AND m.role='user' AND {TYPED}
             ORDER BY m.line_no",
        ))?;
        let rows = stmt.query_map(params![session_pk], |r| r.get(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Dump typed prose messages for one `role` across ALL sessions, in flow
    /// order (session by first activity, then line order). For the user, what
    /// they typed (see [`is_typed_text`]). For another role: no subagent turns
    /// (`is_sidechain`), a first block of text, and no text that begins like a
    /// marker, a tag or a slash command. `limit` caps the total; `None` dumps
    /// everything. `source` restricts to one agent product.
    /// `tail` returns the `limit` newest messages by their own time, whatever
    /// session they are in, oldest of them first; requires `limit` to mean anything.
    pub fn list_prose_messages(
        &self,
        role: &str,
        limit: Option<usize>,
        source: Option<&str>,
        tail: bool,
    ) -> Result<Vec<ProseMessage>> {
        let order = if tail {
            // By the message: a session opened early may hold the newest one.
            "ORDER BY COALESCE(m.ts, s.first_ts) DESC NULLS LAST, s.id DESC, m.line_no DESC"
        } else {
            "ORDER BY s.first_ts, s.id, m.line_no"
        };
        let prose = if role == "user" {
            TYPED
        } else {
            "m.text_for_fts <> '' AND m.is_sidechain = 0
               AND m.content_json LIKE '[{\"kind\":\"text\"%'
               AND m.text_for_fts NOT LIKE '<%' AND m.text_for_fts NOT LIKE '/%'
               AND m.text_for_fts NOT LIKE '[%'"
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT s.session_id, COALESCE(s.source_kind,'claude'), COALESCE(s.project_name,''), COALESCE(s.title,''),
                    m.ts, m.line_no, m.text_for_fts
             FROM messages m JOIN sessions s ON s.id = m.session_fk
             WHERE m.role = ?1 AND (?2 IS NULL OR s.source_kind = ?2) AND {prose}
             {order} LIMIT ?3"
        ))?;
        // -1 is no limit.
        let limit = limit.map_or(-1, |n| i64::try_from(n).unwrap_or(i64::MAX));
        let rows = stmt.query_map(params![role, source, limit], |r| {
            Ok(ProseMessage {
                session_id: r.get(0)?,
                source: r.get(1)?,
                project: r.get(2)?,
                title: r.get(3)?,
                ts: r.get(4)?,
                line_no: r.get(5)?,
                text: r.get(6)?,
            })
        })?;
        let mut out = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        if tail {
            // The query ran newest-first for the limit.
            out.reverse();
        }
        Ok(out)
    }

    /// Insert a chunk, returning its id.
    /// Insert one session's complete chunk set in a single transaction.
    ///
    /// Atomic on purpose: [`Self::sessions_without_chunks`] only resurfaces
    /// sessions with *zero* chunk rows, so a crash partway through a row-at-a-time
    /// insert would leave that session permanently half-chunked: it never looks
    /// unfinished again, and the rest of its messages stay unsearchable forever.
    pub fn insert_session_chunks(&mut self, session_pk: i64, texts: &[String]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO chunks(session_fk, ordinal, text, kind) VALUES (?1,?2,?3,'prose')",
            )?;
            for (ordinal, text) in texts.iter().enumerate() {
                stmt.execute(params![session_pk, ordinal as i64, text])?;
            }
        }
        tx.commit()?;
        Ok(texts.len())
    }

    /// Insert one session's complete case set in a single transaction.
    ///
    /// Atomic for the same reason prose chunking is: [`Self::sessions_without_chunks`]
    /// only resurfaces sessions with zero rows of the kind, so a half-written
    /// session would never look unfinished again.
    pub fn insert_session_cases(&mut self, session_pk: i64, cases: &[NewCase]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO chunks(session_fk, ordinal, text, kind, payload, src_message_fk)
                 VALUES (?1,?2,?3,'case',?4,?5)",
            )?;
            for (ordinal, c) in cases.iter().enumerate() {
                stmt.execute(params![
                    session_pk,
                    ordinal as i64,
                    c.situation,
                    c.reaction,
                    c.src_message_fk
                ])?;
            }
        }
        tx.commit()?;
        Ok(cases.len())
    }

    /// Every embedded case, with the payload and provenance `ChunkVec` lacks.
    pub fn case_vectors(&self, model: &str) -> Result<Vec<CaseVec>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id, s.session_id, COALESCE(s.project_name,''), c.text,
                    COALESCE(c.payload,''), m.ts, v.vec
             FROM chunk_vectors v
             JOIN chunks c   ON c.id = v.chunk_fk
             JOIN sessions s ON s.id = c.session_fk
             LEFT JOIN messages m ON m.id = c.src_message_fk
             WHERE v.model IS ?1 AND c.kind = 'case'",
        )?;
        let rows = stmt.query_map(params![model], |r| {
            let blob: Vec<u8> = r.get(6)?;
            Ok(CaseVec {
                id: r.get(0)?,
                session_id: r.get(1)?,
                project: r.get(2)?,
                situation: r.get(3)?,
                reaction: r.get(4)?,
                ts: r.get(5)?,
                vec: bytes_to_f32(&blob),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Every reaction already stored as a case, for cross-session dedup.
    pub fn existing_case_reactions(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT COALESCE(payload,'') FROM chunks WHERE kind='case'")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Raw rows for one session, in line order, for the turn assembler.
    ///
    /// Distinct from [`Self::session_messages`] because the assembler needs the
    /// row id (case provenance) and `is_sidechain` (so subagent turns are not
    /// spliced into a main-thread case), neither of which that accessor exposes.
    pub fn session_turn_rows(&self, session_pk: i64) -> Result<Vec<TurnRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, line_no, COALESCE(role,''), ts, COALESCE(content_json,'[]'),
                    COALESCE(is_sidechain,0), COALESCE(is_compact_summary,0),
                    COALESCE(is_meta,0)
             FROM messages WHERE session_fk=?1 ORDER BY line_no",
        )?;
        let rows = stmt.query_map(params![session_pk], |r| {
            Ok(TurnRow {
                id: r.get(0)?,
                line_no: r.get(1)?,
                role: r.get(2)?,
                ts: r.get(3)?,
                content_json: r.get(4)?,
                is_sidechain: r.get::<_, i64>(5)? != 0,
                is_compact_summary: r.get::<_, i64>(6)? != 0,
                is_meta: r.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Chunks that still need an embedding under `model` (id + text). Resume-safe.
    ///
    /// Covers both "never embedded" and "embedded by a different model", so
    /// switching backends re-embeds instead of silently mixing incompatible
    /// vector spaces. `IS NOT` rather than `<>` so a NULL `model` also counts as
    /// stale (SQLite's `<>` yields NULL there, which would never match).
    ///
    /// `kind` filters to one chunk kind; `None` means every kind, which is what
    /// the backfill wants; miss it and one kind is never embedded and never
    /// costed.
    ///
    /// Loads every pending row at once: only use this when the caller knows the
    /// backlog is small (tests, estimates). The backfill must use
    /// [`Self::chunks_needing_vectors_after`] and page through, or a 78k-chunk
    /// backlog sits in RAM next to the ONNX arenas.
    pub fn chunks_needing_vectors(
        &self,
        model: &str,
        kind: Option<&str>,
    ) -> Result<Vec<(i64, String)>> {
        self.chunks_needing_vectors_after(model, kind, 0, usize::MAX)
    }

    /// How many chunks still need an embedding under `model` (`None` = every
    /// kind). For pre-flight estimates: counts without loading any text.
    pub fn chunks_needing_vectors_count(&self, model: &str, kind: Option<&str>) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM chunks c
             LEFT JOIN chunk_vectors v ON v.chunk_fk = c.id
             WHERE (v.chunk_fk IS NULL OR v.model IS NOT ?1)
               AND (?2 IS NULL OR c.kind = ?2)",
            params![model, kind],
            |r| r.get(0),
        )?)
    }

    /// How many sessions hold a chunk that still needs an embedding under `model`.
    pub fn sessions_needing_vectors_count(&self, model: &str) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(DISTINCT c.session_fk) FROM chunks c
             LEFT JOIN chunk_vectors v ON v.chunk_fk = c.id
             WHERE v.chunk_fk IS NULL OR v.model IS NOT ?1",
            params![model],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    /// One page of chunks still needing an embedding: ids above `after_id`,
    /// at most `limit` rows, oldest chunk first. Stable across resumes: a
    /// kill + rerun continues where it stopped instead of reloading everything.
    pub fn chunks_needing_vectors_after(
        &self,
        model: &str,
        kind: Option<&str>,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<(i64, String)>> {
        // SQLite treats a negative LIMIT as "no limit".
        let lim: i64 = limit.try_into().unwrap_or(-1);
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.text FROM chunks c
             LEFT JOIN chunk_vectors v ON v.chunk_fk = c.id
             WHERE (v.chunk_fk IS NULL OR v.model IS NOT ?1)
               AND (?2 IS NULL OR c.kind = ?2)
               AND c.id > ?3
             ORDER BY c.id LIMIT ?4",
        )?;
        let rows = stmt.query_map(params![model, kind, after_id, lim], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Store a batch of chunk vectors in a single transaction.
    ///
    /// Batched because a full backfill is ~20k rows and autocommit-per-row is
    /// the dominant cost. The transaction deliberately covers only these writes,
    /// never the network call that produced them; holding a write txn open
    /// across a multi-second retry backoff buys nothing.
    pub fn store_chunk_vectors_batch(
        &mut self,
        model: &str,
        vectors: &[(i64, Vec<f32>)],
    ) -> Result<usize> {
        let ts = now_ms();
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO chunk_vectors(chunk_fk, dim, dtype, vec, model, built_at)
                 VALUES (?1,?2,'f32',?3,?4,?5)
                 ON CONFLICT(chunk_fk) DO UPDATE SET
                    dim=excluded.dim, vec=excluded.vec,
                    model=excluded.model, built_at=excluded.built_at",
            )?;
            for (chunk_id, vec) in vectors {
                let blob: Vec<u8> = vec.iter().flat_map(|f| f.to_le_bytes()).collect();
                stmt.execute(params![chunk_id, vec.len() as i64, blob, model, ts])?;
            }
        }
        tx.commit()?;
        Ok(vectors.len())
    }

    /// Number of chunks embedded under `model` (`None` = every model).
    pub fn chunk_vector_count(&self, model: Option<&str>) -> Result<i64> {
        Ok(match model {
            Some(m) => self.conn.query_row(
                "SELECT COUNT(*) FROM chunk_vectors WHERE model IS ?1",
                params![m],
                |r| r.get(0),
            )?,
            None => self
                .conn
                .query_row("SELECT COUNT(*) FROM chunk_vectors", [], |r| r.get(0))?,
        })
    }

    /// All chunk vectors + metadata for `model`, for brute-force semantic search.
    ///
    /// Filtering by model is a correctness requirement, not a nicety: `dot()`
    /// zips to the shorter of the two vectors, so scoring a 1024-d query against
    /// a leftover 384-d vector yields a plausible-looking but meaningless number
    /// rather than an error.
    /// `kind` keeps cases out of ordinary prose search and vice versa; without
    /// it `wend search --semantic` would start returning situation text.
    /// Only sessions that pass the session-level `filters` (source, project,
    /// since, paths); `role` does not apply, a chunk spans both sides.
    pub fn all_chunk_vectors(
        &self,
        model: &str,
        kind: &str,
        filters: &SearchFilters,
    ) -> Result<Vec<ChunkVec>> {
        let mut params: Vec<Box<dyn rusqlite::ToSql>> =
            vec![Box::new(model.to_string()), Box::new(kind.to_string())];
        let filter_sql = filters.session_sql(3, &mut params);
        let mut stmt = self.conn.prepare(&format!(
            "SELECT s.session_id, COALESCE(s.source_kind,'claude'), COALESCE(s.title,''), COALESCE(s.project_name,''), c.text, v.vec
             FROM chunk_vectors v JOIN chunks c ON c.id=v.chunk_fk JOIN sessions s ON s.id=c.session_fk
             WHERE v.model IS ?1 AND c.kind = ?2{filter_sql}"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
            let blob: Vec<u8> = r.get(5)?;
            Ok(ChunkVec {
                session_id: r.get(0)?,
                source: r.get(1)?,
                title: r.get(2)?,
                project: r.get(3)?,
                text: r.get(4)?,
                vec: bytes_to_f32(&blob),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// All sessions as lightweight summaries (most recent first) for topology.
    pub fn all_sessions(&self) -> Result<Vec<SessionBrief>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, COALESCE(source_kind,'claude'), project_path, project_name, COALESCE(title,''),
                    last_ts, COALESCE(message_count,0)
             FROM sessions ORDER BY last_ts DESC NULLS LAST",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SessionBrief {
                pk: r.get(0)?,
                session_id: r.get(1)?,
                source: r.get(2)?,
                project_path: r.get(3)?,
                project_name: r.get(4)?,
                title: r.get(5)?,
                last_ts: r.get(6)?,
                message_count: r.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// All worktree-state records (one or more per worktree session).
    pub fn all_worktrees(&self) -> Result<Vec<WorktreeInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT session_fk, original_cwd, worktree_name, branch, continues_session_id
             FROM worktrees",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(WorktreeInfo {
                session_pk: r.get(0)?,
                original_cwd: r.get(1)?,
                worktree_name: r.get(2)?,
                branch: r.get(3)?,
                continues_session_id: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Load a session's compaction boundaries in line order (for recovery).
    pub fn session_boundaries(&self, session_pk: i64) -> Result<Vec<BoundaryRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT line_no, trigger, pre_tokens, post_tokens, logical_parent_uuid
             FROM boundaries WHERE session_fk=?1 ORDER BY line_no",
        )?;
        let rows = stmt.query_map(params![session_pk], |r| {
            Ok(BoundaryRow {
                line_no: r.get(0)?,
                trigger: r.get(1)?,
                pre_tokens: r.get(2)?,
                post_tokens: r.get(3)?,
                logical_parent_uuid: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Set a user alias (custom title). The `sessions_au` trigger keeps the FTS
    /// title index in sync.
    pub fn set_custom_title(&mut self, session_pk: i64, alias: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE sessions SET custom_title=?2, title=?2 WHERE id=?1",
            params![session_pk, alias],
        )?;
        Ok(())
    }

    /// Raw keyword search: message-level hits ordered best-first (bm25 asc).
    /// `match_query` must already be a valid FTS5 query string (use
    /// [`crate::search::compile_any_query`]). Grouping to one-per-session happens in
    /// [`crate::search::search`]: FTS5 aux functions can't be nested in SQL
    /// aggregates, so dedup is done in Rust over this ordered stream.
    /// `role`, when set (`"user"` / `"assistant"`), restricts hits to messages
    /// with that role: the prose you typed vs. what the model said. Tool
    /// results and program text share the user's turn; `"user"` leaves them
    /// out (see [`is_typed_text`]).
    ///
    /// Each hit comes with its message id and an empty `snippet`: SQLite would
    /// cut an excerpt of every match before it sorts. Fill the ones you show
    /// with [`Store::excerpt`].
    pub fn search_raw(
        &self,
        match_query: &str,
        limit: usize,
        filters: &SearchFilters,
    ) -> Result<Vec<(i64, SearchHit)>> {
        let mut params: Vec<Box<dyn rusqlite::ToSql>> =
            vec![Box::new(match_query.to_string()), Box::new(limit as i64)];
        let mut filter_sql = String::new();
        if let Some(role) = &filters.role {
            filter_sql.push_str(" AND m.role = ?3");
            params.push(Box::new(role.clone()));
            if role == "user" {
                filter_sql.push_str(" AND ");
                filter_sql.push_str(TYPED);
            }
        }
        filter_sql.push_str(&filters.session_sql(params.len() + 1, &mut params));
        let mut stmt = self.conn.prepare(&format!(
            "SELECT s.session_id, COALESCE(s.source_kind,'claude'), COALESCE(s.title,''), COALESCE(s.project_name,''),
                    m.line_no,
                    '',
                    bm25(messages_fts) AS rank,
                    s.last_ts, COALESCE(s.file_path,''), m.id
             FROM messages_fts
             JOIN messages m ON m.id = messages_fts.rowid
             JOIN sessions s ON s.id = m.session_fk
             WHERE messages_fts MATCH ?1{filter_sql}
             ORDER BY rank
             LIMIT ?2"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
            Ok((r.get(9)?, hit_from_row(r)?))
        })?;
        let mut hits = Vec::new();
        for row in rows {
            hits.push(row?);
        }
        Ok(hits)
    }

    /// Until it is dropped, every read sees the index as it is now, whatever
    /// another process writes meanwhile. It takes no write lock, unlike the
    /// other transactions of this connection.
    pub(crate) fn snapshot(&self) -> Result<rusqlite::Transaction<'_>> {
        Ok(rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Deferred,
        )?)
    }

    /// The part of one message that matches, with the matched words in brackets.
    pub fn excerpt(&self, match_query: &str, message_id: i64) -> Result<String> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT snippet(messages_fts, 0, '[', ']', '…', 12)
             FROM messages_fts WHERE messages_fts MATCH ?1 AND rowid = ?2",
        )?;
        Ok(stmt.query_row(params![match_query, message_id], |r| r.get(0))?)
    }
}

/// Delete everything keyed to the file of `s`, then insert it again.
fn write_session(tx: &Connection, s: &AssembledSession) -> Result<()> {
    let now = now_ms();

    // CASCADE clears messages/boundaries/boundary_messages/workflows/worktrees;
    // FTS triggers fire on the cascaded message deletes. relations has no FK.
    // Preserve a user-set alias (custom_title) across a full re-index — it
    // lives only in the DB, not in the .jsonl, so a plain DELETE+reinsert
    // would otherwise wipe it (data-loss footgun).
    // The name carries over from the compressed form, or to it.
    let sibling = sibling(s);
    let existing_custom: Option<String> = tx
        .query_row(
            "SELECT custom_title FROM sessions
                 WHERE custom_title IS NOT NULL
                   AND (file_path=?1 OR (file_path=?2 AND session_id=?3))
                 ORDER BY file_path=?1 DESC LIMIT 1",
            params![s.file_path, sibling, s.session_id],
            |r| r.get(0),
        )
        .optional()?;
    let custom_title = s.custom_title.clone().or(existing_custom);
    let title = custom_title.clone().unwrap_or_else(|| s.title.clone());

    tx.execute(
        "DELETE FROM sessions WHERE file_path=?1",
        params![s.file_path],
    )?;
    if tx.execute(
        "DELETE FROM sessions WHERE file_path=?1 AND session_id=?2",
        params![sibling, s.session_id],
    )? > 0
    {
        tx.execute(
            "DELETE FROM relations WHERE source_path=?1",
            params![sibling],
        )?;
        // Or that file would count as unchanged when it comes back.
        tx.execute("DELETE FROM session_files WHERE path=?1", params![sibling])?;
    }
    tx.execute(
        "DELETE FROM relations WHERE source_path=?1",
        params![s.file_path],
    )?;

    tx.execute(
        "INSERT INTO sessions(session_id, source_kind, file_path, project_path, project_name,
                git_branch, first_ts, last_ts, ai_title, custom_title, title,
                message_count, has_compaction, indexed_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
        params![
            s.session_id,
            s.source_kind,
            s.file_path,
            s.project_path,
            s.project_name,
            s.git_branch,
            s.first_ts,
            s.last_ts,
            s.ai_title,
            custom_title,
            title,
            s.messages.len() as i64,
            s.has_compaction as i64,
            now
        ],
    )?;
    let session_fk = tx.last_insert_rowid();

    {
        // Rows go in a thousand at a time, by way of a table in memory: the
        // full-text index writes a segment of its own for every statement that
        // fires its trigger, and merging one per message was most of the work.
        tx.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS new_messages(session_fk, uuid, parent_uuid, line_no,
                    source_file, type, subtype, role, ts, cwd, content_json, text_for_fts,
                    is_sidechain, is_compact_summary, is_meta)",
        )?;
        let mut stmt = tx.prepare_cached(
            "INSERT INTO temp.new_messages
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
        )?;
        for rows in s.messages.chunks(1000) {
            for m in rows {
                let content_json = serde_json::to_string(&m.blocks).unwrap_or_default();
                // The harness flag, or meta-looking text (rows without the flag).
                let is_meta = m.is_meta
                    || (m.role.as_deref() == Some("user")
                        && why::is_meta(&why::text_of(&m.blocks)));
                stmt.execute(params![
                    session_fk,
                    m.uuid,
                    m.parent_uuid,
                    m.line_no as i64,
                    s.file_path,
                    m.rec_type,
                    m.subtype,
                    m.role,
                    m.ts,
                    m.cwd,
                    content_json,
                    m.fts_text,
                    m.is_sidechain as i64,
                    m.is_compact_summary as i64,
                    is_meta as i64
                ])?;
            }
            tx.execute(
                "INSERT INTO messages(session_fk, uuid, parent_uuid, line_no, source_file,
                        type, subtype, role, ts, cwd, content_json, text_for_fts,
                        is_sidechain, is_compact_summary, is_meta)
                     SELECT * FROM temp.new_messages ORDER BY rowid",
                [],
            )?;
            tx.execute("DELETE FROM temp.new_messages", [])?;
        }
    }
    // Edit spans (`why`): Claude Code only, the one source with edit data.
    if s.source_kind == "claude" {
        let spans = crate::why::extract_spans(
            s.messages
                .iter()
                .map(|m| (m.line_no as i64, m.blocks.as_slice())),
        );
        why::insert_spans(tx, session_fk, &spans)?;
    }
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO boundaries(session_fk, line_no, uuid, parent_uuid, logical_parent_uuid,
                    logical_parent_file, trigger, pre_tokens, post_tokens, ts)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        )?;
        for b in &s.boundaries {
            stmt.execute(params![
                session_fk,
                b.line_no as i64,
                b.uuid,
                b.parent_uuid,
                b.logical_parent_uuid,
                Option::<String>::None,
                b.trigger,
                b.pre_tokens,
                b.post_tokens,
                b.ts
            ])?;
        }
    }
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO worktrees(session_fk, original_cwd, worktree_path, worktree_name,
                    branch, original_branch, original_head, continues_session_id, link_confidence)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        )?;
        for w in &s.worktrees {
            stmt.execute(params![
                session_fk,
                w.original_cwd,
                w.worktree_path,
                w.worktree_name,
                w.branch,
                w.original_branch,
                w.original_head,
                w.continues_session_id,
                Option::<String>::None
            ])?;
        }
    }
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO relations(parent_fk, child_fk, relation_type, evidence, confidence,
                    source_path, tool_use_id, workflow_id)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        )?;
        for br in &s.bridges {
            stmt.execute(params![
                session_fk,
                Option::<i64>::None,
                "bridge",
                br.bridge_session_id,
                "explicit",
                s.file_path,
                Option::<String>::None,
                Option::<String>::None
            ])?;
        }
    }

    tx.execute(
        "INSERT INTO session_files(path, source_kind, mtime_ns, size, parser_version,
                scan_started_at, scan_finished_at)
             VALUES (?1,?2,?3,?4,?5,?6,?6)
             ON CONFLICT(path) DO UPDATE SET
                mtime_ns=excluded.mtime_ns, size=excluded.size,
                parser_version=excluded.parser_version, scan_finished_at=excluded.scan_finished_at",
        params![
            s.file_path,
            s.source_kind,
            s.file_mtime_ns,
            s.file_size,
            PARSER_VERSION,
            now
        ],
    )?;

    Ok(())
}

/// A transcript and its compressed form (Codex writes `.zst`, people gzip
/// Claude Code's) are one session: the other path of the two.
fn sibling(s: &AssembledSession) -> String {
    [".zst", ".gz"]
        .iter()
        .find_map(|ext| s.file_path.strip_suffix(ext))
        .map(String::from)
        .unwrap_or_else(|| {
            let ext = if s.source_kind == "codex" {
                "zst"
            } else {
                "gz"
            };
            format!("{}.{ext}", s.file_path)
        })
}

/// SQL for "a person typed this message" (`messages m`, its role checked by the
/// caller). See [`is_typed_text`].
const TYPED: &str = "m.is_sidechain = 0 AND COALESCE(m.is_compact_summary,0) = 0
    AND (m.content_json LIKE '[{\"kind\":\"text\"%'
         OR m.content_json LIKE '[{\"kind\":\"image\"%')
    AND wend_typed(m.text_for_fts, COALESCE(m.is_meta,0))";

/// Bump when the parser's output changes. Recorded per file in
/// `session_files`, so a caller can find what an older parser wrote. An
/// incremental index does not re-parse for it: that would drop the chunks and
/// vectors keyed to every session (`wend index` does it on purpose). Rows worth
/// it are mended in place instead ([`Store::backfill_typed`]).
/// 2: titles from the first typed prompt, attachments marked `is_meta`.
/// 3: such a title keeps up to 200 characters and ends after a whole word.
/// 4: messages typed while the agent worked are the person's own.
pub const PARSER_VERSION: i64 = 4;

/// Build a [`SearchHit`] from a search row (columns in the shared select order).
fn hit_from_row(r: &rusqlite::Row) -> rusqlite::Result<SearchHit> {
    Ok(SearchHit {
        session_id: r.get(0)?,
        source: r.get(1)?,
        title: r.get(2)?,
        project: r.get(3)?,
        line_no: r.get(4)?,
        snippet: r.get(5)?,
        rank: r.get(6)?,
        last_ts: r.get(7)?,
        tier: String::new(),
        score: 0.0,
        file_path: r.get(8)?,
    })
}

/// Decode a little-endian f32 BLOB back into a vector.
fn bytes_to_f32(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

#[cfg(unix)]
fn restrict_perms(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    // Best-effort: the index aggregates secrets, so keep it user-only.
    if let Ok(meta) = std::fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(0o600);
        let _ = std::fs::set_permissions(path, perms);
    }
}

impl Store {
    /// Compaction summaries for a session, oldest first.
    ///
    /// Claude Code writes one whenever a session runs out of context; each is a
    /// structured account of the goal and what is still open. They have always
    /// been stored and never read.
    pub fn compact_summaries(&self, session_pk: i64) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT text_for_fts FROM messages
             WHERE session_fk=?1 AND is_compact_summary=1 AND text_for_fts<>''
             ORDER BY line_no",
        )?;
        let rows = stmt.query_map(params![session_pk], |r| r.get(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// The first thing the user actually typed in a session.
    ///
    /// The fallback when there is no compaction summary, and the only claim that
    /// can be made honestly without one: this is what they opened with.
    pub fn first_spoken_message(&self, session_pk: i64) -> Result<Option<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT text_for_fts FROM messages
             WHERE session_fk=?1 AND type='user' AND is_sidechain=0
               AND COALESCE(is_compact_summary,0)=0 AND COALESCE(is_meta,0)=0
               AND content_json LIKE '[{\"kind\":\"text\"%' AND text_for_fts<>''
               AND text_for_fts NOT LIKE '<%' AND text_for_fts NOT LIKE '/%'
               AND text_for_fts NOT LIKE '[request interrupted%'
               AND text_for_fts NOT GLOB '[[]image: *'
             ORDER BY line_no",
        )?;
        let mut rows = stmt.query_map(params![session_pk], |r| r.get::<_, String>(0))?;
        // By text too, as in `list_prose_messages`.
        rows.find(|t| {
            !t.as_ref()
                .is_ok_and(|t| is_meta_text(t) || is_injected_text(t))
        })
        .transpose()
        .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    /// SQLite before 3.54 can return uninitialized memory for a crafted database
    /// and WAL pair (RUSTSEC-2026-0459); wend also opens files other tools write.
    #[test]
    fn bundled_sqlite_has_the_wal_fix() {
        assert!(
            rusqlite::version_number() >= 3_054_000,
            "{}",
            rusqlite::version()
        );
    }
}
