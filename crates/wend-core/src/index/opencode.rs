//! Opencode sessions (`~/.local/share/opencode/opencode.db`).
//!
//! Opencode keeps every session in a SQLite database: `session` rows carry the
//! id, working directory and title; `message` rows carry the role; `part` rows
//! carry the content (`text` prose, `reasoning`, `tool` calls, `patch` file
//! lists, `file` attachments). We read that database **read-only** and fold
//! each message's parts into one [`AssembledSession`] message, mirroring the
//! Claude Code shape (prose is searchable, reasoning/images are kept but not
//! indexed, tool calls keep their name only).

use crate::index::AssembledSession;
use crate::model::{Block, MessageRecord};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// Synthetic `file_path` prefix for opencode sessions (they live in a
/// database, not in files). Never collides with real transcript paths.
pub fn opencode_file_path(session_id: &str) -> String {
    format!("opencode:{session_id}")
}

/// Read every opencode session from `db_path` (opened read-only; the live
/// opencode process is never disturbed). Sessions are returned oldest-first.
/// This is export + parse, the same path a cloud upload takes.
pub fn read_opencode_sessions(db_path: &Path) -> crate::error::Result<Vec<AssembledSession>> {
    export_sessions(db_path, &|_, _, _| true)?
        .into_iter()
        .map(|e| parse_export(&e.bytes))
        .collect()
}

/// One opencode session as a self-contained JSONL document: a
/// `{"opencode_session":...}` line, then one `{"opencode_message":...}` line
/// per message, parts kept as parsed JSON so a scrubber sees their structure.
pub struct Export {
    pub id: String,
    /// Milliseconds since the epoch; changes whenever the session does.
    pub time_updated: i64,
    /// How many `session_part` rows it has. Stands in for a file size, so a
    /// session read before wend knew those rows counts as changed once.
    pub size: i64,
    pub bytes: Vec<u8>,
}

/// Export the sessions `keep(id, time_updated, size)` accepts (callers skip
/// unchanged ones before any message is read). Handles opencode's v1
/// (`session`/`message`/`part`) and v2 (`session_v2`/`session_message`)
/// schemas.
pub fn export_sessions(
    db_path: &Path,
    keep: &dyn Fn(&str, i64, i64) -> bool,
) -> crate::error::Result<Vec<Export>> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // During opencode's migration both schemas can hold sessions: read both,
    // v2 first, each id once.
    let mut sessions: Vec<(RawSession, bool)> = Vec::new();
    if has_table(&conn, "session_v2")? {
        let v2 = list_sessions(
            &conn,
            "SELECT id, directory, COALESCE(title,''), time_updated, time_compacting FROM session_v2 ORDER BY time_created",
        )?;
        sessions.extend(v2.into_iter().map(|s| (s, true)));
    }
    if has_table(&conn, "session")? {
        let seen: std::collections::HashSet<String> =
            sessions.iter().map(|(s, _)| s.id.clone()).collect();
        let v1 = list_sessions(
            &conn,
            "SELECT id, directory, COALESCE(title,''), time_updated, time_compacting FROM session ORDER BY time_created",
        )?;
        sessions.extend(
            v1.into_iter()
                .filter(|s| !seen.contains(&s.id))
                .map(|s| (s, false)),
        );
    }
    let has_parts = has_table(&conn, "session_part")?;
    let mut out = Vec::new();
    for (s, v2) in sessions {
        // Counted before the messages are read: a part written in between
        // makes the session count as changed next time, never as read.
        let size = if v2 && has_parts {
            part_count(&conn, &s.id)?
        } else {
            0
        };
        if !keep(&s.id, s.time_updated, size) {
            continue;
        }
        let messages = if v2 {
            read_v2_messages(&conn, &s.id, has_parts)?
        } else {
            read_messages(&conn, &s.id)?
        };
        let mut bytes = serde_json::to_vec(&serde_json::json!({ "opencode_session": s }))?;
        bytes.push(b'\n');
        for m in &messages {
            serde_json::to_writer(&mut bytes, &serde_json::json!({ "opencode_message": m }))?;
            bytes.push(b'\n');
        }
        out.push(Export {
            id: s.id.clone(),
            time_updated: s.time_updated,
            size,
            bytes,
        });
    }
    Ok(out)
}

/// Rebuild a session from an [`Export`] (after scrubbing, on the server).
pub fn parse_export(bytes: &[u8]) -> crate::error::Result<AssembledSession> {
    let mut session: Option<RawSession> = None;
    let mut messages = Vec::new();
    for line in bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let mut v: Value = serde_json::from_slice(line)?;
        if let Some(s) = v.get_mut("opencode_session") {
            session = Some(serde_json::from_value(s.take())?);
        } else if let Some(m) = v.get_mut("opencode_message") {
            messages.push(serde_json::from_value(m.take())?);
        }
    }
    let session = session.ok_or_else(|| {
        crate::error::Error::InvalidData("opencode export has no session line".into())
    })?;
    Ok(assemble_opencode(session, messages))
}

fn list_sessions(conn: &Connection, sql: &str) -> crate::error::Result<Vec<RawSession>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| {
        Ok(RawSession {
            id: r.get(0)?,
            directory: r.get(1)?,
            title: r.get(2)?,
            time_updated: r.get(3)?,
            time_compacting: r.get::<_, Option<i64>>(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn has_table(conn: &Connection, name: &str) -> crate::error::Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
            [name],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// v2 messages: `session_message` rows ordered by `seq`; user rows carry
/// `text`, assistant rows `content` blocks; system and idle rows are not
/// transcript. Since opencode 2.4.0 the blocks are `session_part` rows.
fn read_v2_messages(
    conn: &Connection,
    session_id: &str,
    has_parts: bool,
) -> crate::error::Result<Vec<RawMessage>> {
    let mut parts = if has_parts {
        part_rows(conn, session_id)?
    } else {
        HashMap::new()
    };
    let mut stmt = conn.prepare_cached(
        "SELECT type, time_created, data, id FROM session_message
         WHERE session_id=?1 AND type IN ('user','assistant') ORDER BY seq",
    )?;
    let rows = stmt.query_map([session_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    // A malformed row is skipped; it never drops the whole session.
    for (role, ts, data, id) in rows.flatten() {
        let v: Value = crate::parser::json_line(&data).unwrap_or(Value::Null);
        out.push(v2_message(
            role,
            ts,
            &v,
            parts.remove(&id).unwrap_or_default(),
        ));
    }
    Ok(out)
}

fn part_count(conn: &Connection, session_id: &str) -> crate::error::Result<i64> {
    Ok(conn
        .prepare_cached("SELECT count(*) FROM session_part WHERE session_id=?1")?
        .query_row([session_id], |r| r.get(0))?)
}

/// A session's `session_part` rows by message, in order.
fn part_rows(
    conn: &Connection,
    session_id: &str,
) -> crate::error::Result<HashMap<String, Vec<Value>>> {
    let mut stmt = conn.prepare_cached(
        "SELECT message_id, data FROM session_part WHERE session_id=?1 ORDER BY message_id, ordinal",
    )?;
    let rows = stmt.query_map([session_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    for (message, data) in rows.flatten() {
        if let Ok(part) = crate::parser::json_line(&data) {
            out.entry(message).or_default().push(part);
        }
    }
    Ok(out)
}

/// One v2 message as the shared `RawMessage`: a user message is its `text`,
/// an assistant message its part rows, then its `content` blocks (opencode's
/// own order; an older opencode can add content to a message that has rows).
fn v2_message(role: String, ts: i64, data: &Value, mut parts: Vec<Value>) -> RawMessage {
    let time_created = data
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(Value::as_i64)
        .unwrap_or(ts);
    match data.get("content").and_then(Value::as_array) {
        Some(blocks) => parts.extend(blocks.iter().cloned()),
        None => parts.extend(
            data.get("text")
                .and_then(Value::as_str)
                .map(|t| serde_json::json!({ "type": "text", "text": t })),
        ),
    }
    RawMessage {
        role,
        time_created,
        parts,
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RawSession {
    id: String,
    directory: String,
    title: String,
    time_updated: i64,
    time_compacting: Option<i64>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct RawMessage {
    role: String,
    time_created: i64,
    parts: Vec<Value>,
}

fn read_messages(conn: &Connection, session_id: &str) -> crate::error::Result<Vec<RawMessage>> {
    let mut ids: Vec<(String, String, i64)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, data, time_created FROM message
             WHERE session_id=?1 ORDER BY time_created, id",
        )?;
        let rows = stmt.query_map([session_id], |r| {
            let id: String = r.get(0)?;
            let data: String = r.get(1)?;
            let ts: i64 = r.get(2)?;
            Ok((id, data, ts))
        })?;
        for row in rows {
            ids.push(row?);
        }
    }
    let mut out = Vec::with_capacity(ids.len());
    for (mid, data, ts) in ids {
        let v: Value = crate::parser::json_line(&data).unwrap_or(Value::Null);
        let role = v
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("assistant")
            .to_string();
        let time_created = v
            .get("time")
            .and_then(|t| t.get("created"))
            .and_then(Value::as_i64)
            .unwrap_or(ts);
        let mut parts: Vec<(i64, String, Value)> = Vec::new();
        {
            let mut pstmt = conn.prepare(
                "SELECT data, time_created FROM part
                 WHERE message_id=?1 ORDER BY time_created, id",
            )?;
            let prows = pstmt.query_map([mid.as_str()], |r| {
                let data: String = r.get(0)?;
                let pts: i64 = r.get(1)?;
                Ok((pts, data))
            })?;
            for row in prows {
                let (pts, data) = row?;
                let pv: Value = crate::parser::json_line(&data).unwrap_or(Value::Null);
                parts.push((pts, data, pv));
            }
        }
        // Sort defensively by timestamp (the ORDER BY above already does).
        parts.sort_by_key(|(pts, _, _)| *pts);
        out.push(RawMessage {
            role,
            time_created,
            parts: parts.into_iter().map(|(_, _, v)| v).collect(),
        });
    }
    Ok(out)
}

fn assemble_opencode(s: RawSession, messages: Vec<RawMessage>) -> AssembledSession {
    let project_name = Path::new(&s.directory)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    let mut records: Vec<MessageRecord> = Vec::new();
    let mut first_ts: Option<i64> = None;
    let mut last_ts: Option<i64> = None;
    for (idx, m) in messages.into_iter().enumerate() {
        let ts = Some(m.time_created);
        first_ts = Some(first_ts.map_or(m.time_created, |f: i64| f.min(m.time_created)));
        last_ts = Some(last_ts.map_or(m.time_created, |l: i64| l.max(m.time_created)));
        let rec_type = match m.role.as_str() {
            "user" => "user",
            _ => "assistant",
        };
        let mut fts_parts: Vec<String> = Vec::new();
        let mut blocks: Vec<Block> = Vec::new();
        for p in &m.parts {
            let (fts, block) = map_part(p);
            if !fts.is_empty() {
                fts_parts.push(fts);
            }
            if let Some(b) = block {
                blocks.push(b);
            }
        }
        // Skip pure-protocol messages (step markers with no content) but keep
        // empty prose shells out too: no blocks and no text → no row.
        if blocks.is_empty() && fts_parts.is_empty() {
            continue;
        }
        records.push(MessageRecord {
            uuid: None,
            parent_uuid: None,
            line_no: idx + 1,
            rec_type: rec_type.to_string(),
            subtype: None,
            role: Some(rec_type.to_string()),
            ts,
            cwd: Some(s.directory.clone()),
            is_sidechain: false,
            is_compact_summary: false,
            is_meta: false,
            blocks,
            fts_text: fts_parts.join("\n"),
        });
    }
    // Renumber surviving rows so `show` numbering stays dense.
    for (i, m) in records.iter_mut().enumerate() {
        m.line_no = i + 1;
    }
    let title = s.title.clone();
    AssembledSession {
        session_id: s.id.clone(),
        source_kind: "opencode".to_string(),
        file_path: opencode_file_path(&s.id),
        project_path: Some(s.directory),
        project_name,
        git_branch: None,
        first_ts,
        last_ts,
        ai_title: Some(title.clone()),
        custom_title: None,
        title,
        has_compaction: s.time_compacting.is_some(),
        messages: records,
        superseded: Vec::new(),
        boundaries: Vec::new(),
        worktrees: Vec::new(),
        bridges: Vec::new(),
        file_mtime_ns: s.time_updated.saturating_mul(1_000_000),
        file_size: 0,
    }
}

/// Map one opencode part to `(fts_text, block)`. Reasoning and images are
/// kept for rendering but excluded from search; tool calls keep their name
/// only (arguments/outputs can be huge); patches keep file paths only.
fn map_part(p: &Value) -> (String, Option<Block>) {
    let ty = p.get("type").and_then(Value::as_str).unwrap_or("");
    match ty {
        "text" => {
            let text = p.get("text").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                (String::new(), None)
            } else {
                (
                    text.to_string(),
                    Some(Block::Text {
                        text: text.to_string(),
                    }),
                )
            }
        }
        "reasoning" => {
            let text = p
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            (String::new(), Some(Block::Thinking { text }))
        }
        "tool" => {
            // v1 parts carry `tool` / `callID`, v2 content blocks `name` / `id`.
            let name = p
                .get("tool")
                .or_else(|| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("tool");
            let id = p
                .get("callID")
                .or_else(|| p.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            (
                name.to_string(),
                Some(Block::ToolUse {
                    id,
                    name: name.to_string(),
                    input: Value::Null,
                }),
            )
        }
        "patch" => {
            let files = p
                .get("files")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            if files.is_empty() {
                (String::new(), None)
            } else {
                let text = format!("edited files:\n{files}");
                (text.clone(), Some(Block::Text { text }))
            }
        }
        "file" => {
            let mime = p
                .get("mime")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            // Attachments are often base64 screenshots — never index the bytes.
            let byte_len = p
                .get("url")
                .and_then(Value::as_str)
                .map(|u| u.len() * 3 / 4)
                .unwrap_or(0);
            (
                String::new(),
                Some(Block::Image {
                    media_type: mime,
                    byte_len,
                }),
            )
        }
        _ => (String::new(), None), // step-start, step-finish, unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(ty: &str, extra: serde_json::Value) -> Value {
        let mut m = serde_json::Map::new();
        m.insert("type".to_string(), Value::String(ty.to_string()));
        if let Value::Object(e) = extra {
            m.extend(e);
        }
        Value::Object(m)
    }

    #[test]
    fn text_is_searchable_reasoning_is_not() {
        let (fts, block) = map_part(&part("text", serde_json::json!({"text": "hello"})));
        assert_eq!(fts, "hello");
        assert!(matches!(block, Some(Block::Text { .. })));

        let (fts, block) = map_part(&part(
            "reasoning",
            serde_json::json!({"text": "secret chain"}),
        ));
        assert_eq!(fts, "");
        assert!(matches!(block, Some(Block::Thinking { .. })));
    }

    #[test]
    fn tool_keeps_name_only_patch_keeps_paths() {
        let (fts, _) = map_part(&part(
            "tool",
            serde_json::json!({"tool": "read", "callID": "c1"}),
        ));
        assert_eq!(fts, "read");

        let (fts, _) = map_part(&part("patch", serde_json::json!({"files": ["/a/b.rs"]})));
        assert!(fts.contains("/a/b.rs"));
    }

    #[test]
    fn file_part_never_indexes_bytes() {
        let (fts, block) = map_part(&part(
            "file",
            serde_json::json!({"mime": "image/png", "url": "data:image/png;base64,AAAA"}),
        ));
        assert_eq!(fts, "");
        assert!(matches!(block, Some(Block::Image { .. })));
    }

    /// End-to-end over a scratch opencode database: sessions, message order,
    /// part folding, and protocol-only messages being dropped.
    #[test]
    fn reads_a_scratch_opencode_db() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("opencode.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE session(id TEXT PRIMARY KEY, project_id TEXT, directory TEXT, title TEXT,
                version TEXT, slug TEXT, time_created INTEGER, time_updated INTEGER, time_compacting INTEGER);
             CREATE TABLE message(id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER,
                time_updated INTEGER, data TEXT);
             CREATE TABLE part(id TEXT PRIMARY KEY, message_id TEXT, session_id TEXT,
                time_created INTEGER, time_updated INTEGER, data TEXT);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session(id, project_id, directory, title, version, slug, time_created, time_updated, time_compacting)
             VALUES ('ses_1','global','/Users/x/proj','My title','v','s',1000,2000,NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message(id, session_id, time_created, time_updated, data)
             VALUES ('m1','ses_1',1000,1001,'{\"role\":\"user\",\"time\":{\"created\":1000}}')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO part(id, message_id, session_id, time_created, time_updated, data)
             VALUES ('p1','m1','ses_1',1000,1001,'{\"type\":\"text\",\"text\":\"do the thing\"}')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message(id, session_id, time_created, time_updated, data)
             VALUES ('m2','ses_1',1002,1003,'{\"role\":\"assistant\",\"time\":{\"created\":1002}}')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO part(id, message_id, session_id, time_created, time_updated, data)
             VALUES ('p2','m2','ses_1',1002,1003,'{\"type\":\"step-start\"}')",
            [],
        )
        .unwrap();
        drop(conn);

        let sessions = read_opencode_sessions(&db_path).unwrap();
        assert_eq!(sessions.len(), 1);
        let s = &sessions[0];
        assert_eq!(s.session_id, "ses_1");
        assert_eq!(s.source_kind, "opencode");
        assert_eq!(s.title, "My title");
        assert_eq!(s.project_path.as_deref(), Some("/Users/x/proj"));
        // The step-start-only assistant message is dropped; the user one stays.
        assert_eq!(s.messages.len(), 1);
        assert_eq!(s.messages[0].fts_text, "do the thing");
        assert_eq!(s.messages[0].role.as_deref(), Some("user"));

        // A typed message of this source is the user's own too.
        let mut store = crate::store::Store::open_in_memory().unwrap();
        let sources = crate::index::Sources {
            claude: &dir.path().join("none"),
            codex: &dir.path().join("none"),
            opencode_db: Some(&db_path),
        };
        crate::index::index_all_sources(&mut store, &sources, false, &mut |_, _| {}).unwrap();
        let typed = store
            .list_prose_messages("user", None, None, false)
            .unwrap();
        assert_eq!(typed[0].text, "do the thing");
    }

    #[test]
    fn reads_the_v2_schema() {
        let dir = tempfile::tempdir().unwrap();
        let db = v2_db(dir.path());
        let sessions = read_opencode_sessions(&db).unwrap();
        assert_eq!(sessions.len(), 1);
        let s = &sessions[0];
        assert_eq!(s.session_id, "ses_1");
        assert_eq!(s.project_path.as_deref(), Some("/Users/dev/proj"));
        assert_eq!(s.messages.len(), 2, "system messages are not transcript");
        assert!(s.messages[0].fts_text.contains("why kafka"));
        assert!(s.messages[1].fts_text.contains("per-key order"));
        assert!(
            s.messages[1].fts_text.contains("read"),
            "tool name is searchable"
        );
    }

    /// One v2 session (`ses_1`, updated at 5) with a user, a system and an
    /// assistant message.
    fn v2_db(dir: &Path) -> std::path::PathBuf {
        let db = dir.join("opencode.db");
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE session_v2(id TEXT PRIMARY KEY, directory TEXT NOT NULL, title TEXT,
                time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, time_compacting INTEGER);
             CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL,
                seq INTEGER NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL);
             INSERT INTO session_v2 VALUES ('ses_1', '/Users/dev/proj', 'Queue choice', 1, 5, NULL);
             INSERT INTO session_message VALUES ('m1','ses_1','user',1,2,2,'{\"time\":{\"created\":2},\"text\":\"why kafka for the queue\",\"files\":[]}');
             INSERT INTO session_message VALUES ('m2','ses_1','system',2,3,3,'{\"text\":\"system prompt\"}');
             INSERT INTO session_message VALUES ('m3','ses_1','assistant',3,4,4,'{\"time\":{\"created\":4},\"content\":[{\"type\":\"reasoning\",\"text\":\"think\"},{\"type\":\"tool\",\"id\":\"t1\",\"name\":\"read\",\"state\":{\"input\":{\"path\":\"a.rs\"}}},{\"type\":\"text\",\"text\":\"kafka keeps per-key order\"}]}');",
        )
        .unwrap();
        drop(c);
        db
    }

    /// The v2 session as opencode 2.4.0 and later write it: the parts of a
    /// reply are `session_part` rows and the message's `content` is empty.
    fn part_rows_db(dir: &Path) -> std::path::PathBuf {
        let db = v2_db(dir);
        let c = Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE session_part(message_id TEXT NOT NULL, session_id TEXT NOT NULL,
                ordinal INTEGER NOT NULL, type TEXT NOT NULL, call_id TEXT,
                time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL,
                PRIMARY KEY(message_id, ordinal));
             INSERT INTO session_message VALUES ('m4','ses_1','user',4,5,5,'{\"time\":{\"created\":5},\"text\":\"and the retries\"}');
             INSERT INTO session_message VALUES ('m5','ses_1','assistant',5,6,6,'{\"time\":{\"created\":6},\"content\":[{\"type\":\"text\",\"text\":\"added by an older opencode\"}]}');
             INSERT INTO session_part VALUES ('m5','ses_1',2,'text',NULL,6,6,'{\"type\":\"text\",\"text\":\"then a dead letter topic\"}');
             INSERT INTO session_part VALUES ('m5','ses_1',0,'reasoning',NULL,6,6,'{\"type\":\"reasoning\",\"text\":\"hidden thought\"}');
             INSERT INTO session_part VALUES ('m5','ses_1',1,'text',NULL,6,6,'{\"type\":\"text\",\"text\":\"three attempts first\"}');
             INSERT INTO session_part VALUES ('m5','ses_1',3,'tool','t2',6,6,'{\"type\":\"tool\",\"id\":\"t2\",\"name\":\"grep\",\"state\":{}}');
             INSERT INTO session_part VALUES ('m5','ses_1',4,'text',NULL,6,6,'not json');",
        )
        .unwrap();
        db
    }

    #[test]
    fn reads_replies_kept_as_part_rows() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = read_opencode_sessions(&part_rows_db(dir.path())).unwrap();
        let m = &sessions[0].messages;
        assert_eq!(m.len(), 4);
        // A message that still carries its content reads as before.
        assert!(m[1].fts_text.contains("per-key order"));
        assert_eq!(
            m[3].fts_text,
            "three attempts first\nthen a dead letter topic\ngrep\nadded by an older opencode"
        );
        assert!(matches!(m[3].blocks[0], Block::Thinking { .. }));
        assert_eq!(m[3].role.as_deref(), Some("assistant"));
    }

    #[test]
    fn a_session_indexed_without_its_part_rows_is_read_again_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = crate::store::Store::open_in_memory().unwrap();
        let index = |store: &mut crate::store::Store, db: &Path| {
            crate::index::index_opencode(store, Some(db), true)
                .unwrap()
                .indexed
        };
        // What an older wend recorded: the update time, and size 0.
        let db = v2_db(dir.path());
        assert_eq!(index(&mut store, &db), 1);
        assert_eq!(index(&mut store, &db), 0, "no part rows: unchanged");
        std::fs::remove_file(&db).unwrap();
        let db = part_rows_db(dir.path());
        assert_eq!(index(&mut store, &db), 1, "the update time is the same");
        assert_eq!(index(&mut store, &db), 0);
    }

    #[test]
    fn export_skips_unchanged_sessions_and_parses_back() {
        let dir = tempfile::tempdir().unwrap();
        let db = v2_db(dir.path());
        let skip_all = export_sessions(&db, &|_, _, _| false).unwrap();
        assert!(skip_all.is_empty(), "keep=false exports nothing");
        let seen = std::cell::RefCell::new(Vec::new());
        let all = export_sessions(&db, &|id, updated, _| {
            seen.borrow_mut().push((id.to_string(), updated));
            true
        })
        .unwrap();
        assert_eq!(seen.into_inner(), vec![("ses_1".to_string(), 5)]);
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].id.as_str(), all[0].time_updated), ("ses_1", 5));
        let s = parse_export(&all[0].bytes).unwrap();
        assert_eq!(s.session_id, "ses_1");
        assert_eq!(s.messages.len(), 2);
        assert!(parse_export(b"{\"opencode_message\":{}}\n").is_err());
    }
}
