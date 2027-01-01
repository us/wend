//! What a transcript no longer holds, the index keeps: agents delete, empty
//! and cut their own files, and then the index has the only copy.

use super::sibling;
use crate::error::Result;
use crate::index::{codex_title, typed_title, AssembledSession};
use crate::model::{Block, BoundaryRecord, BridgeRecord, MessageRecord, WorktreeRecord};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::{HashMap, HashSet};

/// What makes a message the same one in the index and in the file: its id and
/// time, and its type and content where the agent gives no id. Not its line
/// number, which changes when lines before it go.
#[derive(PartialEq, Eq, Hash)]
struct Key {
    ts: Option<i64>,
    id: std::result::Result<String, (String, String)>,
}

fn key(m: &MessageRecord) -> Key {
    Key {
        ts: m.ts,
        id: m.uuid.clone().ok_or_else(|| {
            let content = serde_json::to_string(&m.blocks).unwrap_or_default();
            (m.rec_type.clone(), content)
        }),
    }
}

/// Add to `s`, just read from its transcript, every message the index has of
/// it and the file lost. Messages in both are taken from the file, so text
/// edited inside a line is replaced. A parser that starts to leave a message
/// out has to say so in `superseded`, or the old row stays.
pub(super) fn keep_lost(conn: &Connection, s: &mut AssembledSession) -> Result<()> {
    struct Old {
        pk: i64,
        path: String,
        session_id: String,
        project_path: Option<String>,
        project_name: Option<String>,
        first_ts: Option<i64>,
        last_ts: Option<i64>,
        ai_title: Option<String>,
        has_compaction: bool,
    }
    let Some(old) = conn
        .query_row(
            "SELECT id, file_path, session_id, project_path, project_name, first_ts, last_ts,
                        ai_title, COALESCE(has_compaction,0)
                 FROM sessions
                 WHERE file_path=?1 OR (file_path=?2 AND session_id=?3)
                 ORDER BY file_path=?1 DESC LIMIT 1",
            params![s.file_path, sibling(s), s.session_id],
            |r| {
                Ok(Old {
                    pk: r.get(0)?,
                    path: r.get(1)?,
                    session_id: r.get(2)?,
                    project_path: r.get(3)?,
                    project_name: r.get(4)?,
                    first_ts: r.get(5)?,
                    last_ts: r.get(6)?,
                    ai_title: r.get(7)?,
                    has_compaction: r.get(8)?,
                })
            },
        )
        .optional()?
    else {
        return Ok(());
    };
    let size: i64 = conn
        .query_row(
            "SELECT COALESCE(size,0) FROM session_files WHERE path=?1",
            params![old.path],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);

    // Key and line first; the rows themselves only when some are missing.
    let stored: Vec<(i64, i64, Key)> = conn
        .prepare(
            "SELECT id, COALESCE(line_no,0), ts, uuid,
                        CASE WHEN uuid IS NULL THEN COALESCE(content_json,'[]') ELSE '' END,
                        COALESCE(type,'')
                 FROM messages WHERE session_fk=?1 ORDER BY line_no, id",
        )?
        .query_map(params![old.pk], |r| {
            let content = (r.get(5)?, r.get(4)?);
            Ok((
                r.get(0)?,
                r.get(1)?,
                Key {
                    ts: r.get(2)?,
                    id: r.get::<_, Option<String>>(3)?.ok_or(content),
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut boundaries: Vec<BoundaryRecord> = conn
        .prepare(
            "SELECT uuid, parent_uuid, logical_parent_uuid, trigger, pre_tokens, post_tokens,
                        ts, COALESCE(line_no,0)
                 FROM boundaries WHERE session_fk=?1 ORDER BY line_no",
        )?
        .query_map(params![old.pk], |r| {
            Ok(BoundaryRecord {
                uuid: r.get(0)?,
                parent_uuid: r.get(1)?,
                logical_parent_uuid: r.get(2)?,
                trigger: r.get(3)?,
                pre_tokens: r.get(4)?,
                post_tokens: r.get(5)?,
                ts: r.get(6)?,
                line_no: line(r, 7)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let in_file: HashSet<Key> = s.messages.iter().chain(&s.superseded).map(key).collect();
    let mut lines: HashMap<Key, usize> = HashMap::new();
    let mut missing = Vec::new();
    let mut end = boundaries.iter().map(|b| b.line_no).max().unwrap_or(0);
    for (id, l, k) in stored {
        let l = usize::try_from(l).unwrap_or(0);
        end = end.max(l);
        if !in_file.contains(&k) {
            missing.push((id, l, k));
        } else {
            lines.insert(k, l);
        }
    }
    // A message without an id whose words were edited: the same time and type.
    let mut edited: HashMap<(Option<i64>, String), Vec<Key>> = HashMap::new();
    for m in s.messages.iter().rev().filter(|m| m.ts.is_some()) {
        let k = key(m);
        if k.id.is_err() && !lines.contains_key(&k) {
            edited
                .entry((m.ts, m.rec_type.clone()))
                .or_default()
                .push(k);
        }
    }
    let mut lost: Vec<i64> = Vec::new();
    for (id, l, k) in missing {
        let new = match &k.id {
            Err((kind, _)) => edited.get_mut(&(k.ts, kind.clone())).and_then(Vec::pop),
            Ok(_) => None,
        };
        if let Some(new) = new {
            lines.insert(new, l);
        } else {
            lost.push(id);
        }
    }
    if lost.is_empty() {
        return Ok(());
    }

    // Messages in both stay where they were, new ones come after the rest.
    let mut went_on = s.file_size > size;
    for m in &mut s.messages {
        m.line_no = match lines.get(&key(m)) {
            Some(l) => *l,
            None => {
                went_on = true;
                end + m.line_no
            }
        };
    }
    let mut row = conn.prepare(
        "SELECT uuid, parent_uuid, COALESCE(line_no,0), COALESCE(type,''), subtype, role, ts,
                    cwd, COALESCE(is_sidechain,0), COALESCE(is_compact_summary,0),
                    COALESCE(is_meta,0), COALESCE(content_json,'[]'), text_for_fts
             FROM messages WHERE id=?1",
    )?;
    for id in lost {
        s.messages.push(row.query_row(params![id], message)?);
    }
    s.messages.sort_by_key(|m| m.line_no);

    for mut b in std::mem::take(&mut s.boundaries) {
        if !boundaries.iter().any(|o| o.uuid == b.uuid && o.ts == b.ts) {
            b.line_no += end;
            boundaries.push(b);
        }
    }
    s.boundaries = boundaries;
    let mut worktrees: Vec<WorktreeRecord> = conn
        .prepare(
            "SELECT original_cwd, worktree_path, worktree_name, branch, original_branch,
                        original_head, continues_session_id
                 FROM worktrees WHERE session_fk=?1 ORDER BY rowid",
        )?
        .query_map(params![old.pk], |r| {
            Ok(WorktreeRecord {
                original_cwd: r.get(0)?,
                worktree_path: r.get(1)?,
                worktree_name: r.get(2)?,
                branch: r.get(3)?,
                original_branch: r.get(4)?,
                original_head: r.get(5)?,
                continues_session_id: r.get(6)?,
                line_no: 0,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    for mut w in std::mem::take(&mut s.worktrees) {
        w.line_no = 0;
        // The last one counts.
        worktrees.retain(|o| *o != w);
        worktrees.push(w);
    }
    s.worktrees = worktrees;
    let bridges: Vec<Option<String>> = conn
        .prepare(
            "SELECT evidence FROM relations
                 WHERE parent_fk=?1 AND relation_type='bridge' ORDER BY rowid",
        )?
        .query_map(params![old.pk], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for bridge_session_id in bridges {
        if !s
            .bridges
            .iter()
            .any(|b| b.bridge_session_id == bridge_session_id)
        {
            s.bridges.push(BridgeRecord {
                bridge_session_id,
                last_sequence_num: None,
                line_no: 0,
            });
        }
    }

    // The session is the one it was: its start names it, not what is left.
    s.session_id = old.session_id;
    s.project_path = old.project_path.or(s.project_path.take());
    s.project_name = old.project_name.or(s.project_name.take());
    s.first_ts = old.first_ts.into_iter().chain(s.first_ts).min();
    s.last_ts = old.last_ts.into_iter().chain(s.last_ts).max();
    s.has_compaction |= old.has_compaction;
    // Claude Code writes a new title as the session goes on; one in what is
    // left of the old lines may be older than the one the index has.
    // ponytail: such an old one wins again once the file goes on; the line
    // number of the title would tell them apart.
    if !went_on {
        s.custom_title = None;
    }
    if s.source_kind == "codex" {
        s.ai_title = codex_title(&s.messages);
    } else if !went_on || s.ai_title.is_none() {
        s.ai_title = old.ai_title.or(s.ai_title.take());
    }
    s.title = s
        .custom_title
        .clone()
        .or_else(|| s.ai_title.clone())
        .or_else(|| s.messages.iter().find_map(typed_title))
        .unwrap_or_default();
    tracing::info!(file = %s.file_path, "the transcript lost messages, the index keeps them");
    Ok(())
}
fn line(r: &Row, i: usize) -> rusqlite::Result<usize> {
    Ok(usize::try_from(r.get::<_, i64>(i)?).unwrap_or(0))
}

fn message(r: &Row) -> rusqlite::Result<MessageRecord> {
    let fts_text: String = r.get(12)?;
    // Blocks this build cannot read: the words at least.
    let blocks: Vec<Block> = serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_else(|_| {
        vec![Block::Text {
            text: fts_text.clone(),
        }]
    });
    Ok(MessageRecord {
        uuid: r.get(0)?,
        parent_uuid: r.get(1)?,
        line_no: line(r, 2)?,
        rec_type: r.get(3)?,
        subtype: r.get(4)?,
        role: r.get(5)?,
        ts: r.get(6)?,
        cwd: r.get(7)?,
        is_sidechain: r.get(8)?,
        is_compact_summary: r.get(9)?,
        is_meta: r.get(10)?,
        blocks,
        fts_text,
    })
}
