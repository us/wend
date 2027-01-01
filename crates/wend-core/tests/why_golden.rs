//! `why`: edit spans written at index time, the v7 backfill, lookup order and
//! the passage before an edit.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use wend_core::index::index_all;
use wend_core::search::SearchFilters;
use wend_core::store::Store;
use wend_core::why::{line_hash, path_hash, root_hash, WhyQuery};

const T0: i64 = 1_764_000_000_000; // 2025-11-24T16:00:00Z

fn ts(i: i64) -> String {
    chrono::DateTime::from_timestamp_millis(T0 + i * 1000)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn user(sid: &str, i: i64, content: Value) -> Value {
    json!({"type":"user","uuid":format!("u{i}"),"timestamp":ts(i),"cwd":"/w/p","sessionId":sid,
           "message":{"role":"user","content":content}})
}

fn assistant(sid: &str, i: i64, content: Value) -> Value {
    json!({"type":"assistant","uuid":format!("a{i}"),"timestamp":ts(i),"cwd":"/w/p","sessionId":sid,
           "message":{"role":"assistant","content":content}})
}

fn edit_call(id: &str, file: &str, old: &str, new: &str) -> Value {
    json!({"type":"tool_use","id":id,"name":"Edit",
           "input":{"file_path":file,"old_string":old,"new_string":new}})
}

fn ok(id: &str) -> Value {
    json!([{"type":"tool_result","tool_use_id":id,"content":"edited","is_error":false}])
}

fn write_session(projects: &Path, sid: &str, lines: &[Value]) -> PathBuf {
    let dir = projects.join("-w-p");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{sid}.jsonl"));
    let text: String = lines.iter().map(|l| l.to_string() + "\n").collect();
    std::fs::write(&path, text).unwrap();
    path
}

const RETRY: &str = "for attempt in 0..max_retries {";
const SLEEP: &str = "std::thread::sleep(backoff(attempt));";
const FETCH: &str = "let response = client.get(url).send()?;";

/// Session "aaaa": asks, edits twice (the second writes the target), with a
/// tool-result-only user row between the edits.
fn retry_session(projects: &Path) -> PathBuf {
    let sid = "aaaa1111-0000-4000-8000-000000000001";
    write_session(
        projects,
        sid,
        &[
            user(
                sid,
                1,
                json!("please make the fetcher retry with backoff when the server is busy"),
            ),
            assistant(
                sid,
                2,
                json!([{"type":"text","text":"First the request line."},
                edit_call("t1", "/w/p/src/fetch.rs", "fn fetch() {\n}", &format!("fn fetch() {{\n    {FETCH}\n}}"))]),
            ),
            user(sid, 3, ok("t1")),
            assistant(
                sid,
                4,
                json!([{"type":"text","text":"Now the retry loop around it."},
                edit_call("t2", "/w/p/src/fetch.rs", FETCH, &format!("{RETRY}\n    {SLEEP}\n    {FETCH}\n}}"))]),
            ),
            user(sid, 5, ok("t2")),
        ],
    )
}

fn hashes(lines: &[&str]) -> Vec<i64> {
    lines.iter().filter_map(|l| line_hash(l)).collect()
}

fn query(lines: &[&str], target: &str) -> WhyQuery {
    WhyQuery {
        hashes: hashes(lines),
        target: line_hash(target).unwrap(),
        commit_time: Some(T0 + 60_000),
        path_hash: Some(path_hash("src/fetch.rs")),
        root_hash: Some(root_hash("/w/p")),
        limit: 10,
    }
}

fn indexed() -> (tempfile::TempDir, Store, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    retry_session(&projects);
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    index_all(&mut store, &projects, false).unwrap();
    (dir, store, db)
}

#[test]
fn why_finds_the_edit_that_wrote_the_line_and_what_was_asked() {
    let (_d, store, _) = indexed();
    let hits = store
        .why(
            &query(&[RETRY, SLEEP, FETCH], RETRY),
            &SearchFilters::default(),
            &|_| false,
        )
        .unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    let h = &hits[0];
    assert!(h.target && h.qualified && h.before_commit, "{h:?}");
    assert_eq!(h.line_no, 4);
    assert_eq!(h.file, "/w/p/src/fetch.rs");
    assert_eq!(h.matched, 3);
    // The tool-result-only user row (line 3) is not the ask.
    assert_eq!(h.ask_line, Some(1));
    assert!(h
        .ask
        .as_deref()
        .unwrap()
        .starts_with("please make the fetcher retry"));
    assert!(h.context.is_none());
    assert!(h.before.contains("Now the retry loop") && h.before.contains("First the request line"));
    // A different file: found, never qualified.
    let other = WhyQuery {
        path_hash: Some(path_hash("src/other.rs")),
        ..query(&[RETRY], RETRY)
    };
    let other = store
        .why(&other, &SearchFilters::default(), &|_| false)
        .unwrap();
    assert!(other[0].target && !other[0].qualified);
}

/// Sessions often run in a parent folder that is not the repository: the
/// edit's own path qualifies it, whatever the session's project path.
#[test]
fn an_edit_qualifies_by_its_path_wherever_the_session_ran() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    // cwd /w/p (a parent of the repository), files under /w/p/repo/...
    let sid = "dddd4444-0000-4000-8000-000000000004";
    write_session(
        &projects,
        sid,
        &[
            user(sid, 1, json!("add the retry loop in the repo below")),
            assistant(
                sid,
                2,
                json!([
                    edit_call("t1", "/w/p/repo/src/fetch.rs", "", RETRY),
                    edit_call("t2", "/w/p/repo/vendor/src/fetch.rs", "", SLEEP),
                    edit_call("t3", "/w/p/repo/src/other.rs", "", FETCH),
                    edit_call(
                        "t4",
                        "/w/other/src/fetch.rs",
                        "",
                        "let other = another_repository_entirely();"
                    ),
                ]),
            ),
            user(
                sid,
                3,
                json!([
                {"type":"tool_result","tool_use_id":"t1","content":"ok","is_error":false},
                {"type":"tool_result","tool_use_id":"t2","content":"ok","is_error":false},
                {"type":"tool_result","tool_use_id":"t3","content":"ok","is_error":false},
                {"type":"tool_result","tool_use_id":"t4","content":"ok","is_error":false}]),
            ),
        ],
    );
    let mut store = Store::open(&dir.path().join("index.db")).unwrap();
    index_all(&mut store, &projects, false).unwrap();
    const OTHER_REPO: &str = "let other = another_repository_entirely();";
    // The checkout is /w/p/repo; the session ran in /w/p, not a repository.
    let ask = |target: &str, session_repo: &dyn Fn(&str) -> bool| {
        let q = WhyQuery {
            path_hash: Some(path_hash("src/fetch.rs")),
            root_hash: Some(root_hash("/w/p/repo")),
            ..query(&[target], target)
        };
        store
            .why(&q, &SearchFilters::default(), session_repo)
            .unwrap()
            .remove(0)
    };
    let no = |_: &str| false;
    let hit = ask(RETRY, &no);
    assert!(
        hit.target && hit.qualified,
        "parent-folder session, edit inside the checkout: {hit:?}"
    );
    assert_eq!(hit.project_path.as_deref(), Some("/w/p"));
    // Accepted ceiling: vendor/src/fetch.rs ends in src/fetch.rs.
    assert!(ask(SLEEP, &no).qualified);
    // A different file never qualifies.
    assert!(!ask(FETCH, &no).qualified);
    // The same relative path in another repository does not either...
    assert!(!ask(OTHER_REPO, &no).qualified);
    // ...unless the session's fingerprint says it is this repository (a
    // teammate's checkout lives under another root).
    assert!(ask(OTHER_REPO, &|_| true).qualified);
}

#[test]
fn a_target_match_beats_a_larger_overlap_and_short_asks_bring_context() {
    const LIMIT: &str = "let limit = config.retry_limit();";
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    retry_session(&projects);
    // "bbbb" writes the retry line and a line of its own, after a long ask,
    // a meta row and a "go".
    let sid = "bbbb2222-0000-4000-8000-000000000002";
    write_session(
        &projects,
        sid,
        &[
            user(
                sid,
                1,
                json!("we need a bounded retry loop so a busy server does not fail the sync"),
            ),
            assistant(sid, 2, json!([{"type":"text","text":"Shall I add it?"}])),
            user(sid, 3, json!("<command-name>/clear</command-name>")),
            user(sid, 4, json!("go")),
            assistant(
                sid,
                5,
                json!([edit_call(
                    "t9",
                    "/w/p/src/fetch.rs",
                    "",
                    &format!("{LIMIT}\n{RETRY}")
                )]),
            ),
            user(sid, 6, ok("t9")),
        ],
    );
    let mut store = Store::open(&dir.path().join("index.db")).unwrap();
    index_all(&mut store, &projects, false).unwrap();
    let (aaaa, bbbb) = ("aaaa1111-0000-4000-8000-000000000001", sid);

    // aaaa matches three hunk lines, bbbb two; only bbbb wrote the target.
    let hits = store
        .why(
            &query(&[RETRY, SLEEP, FETCH, LIMIT], LIMIT),
            &SearchFilters::default(),
            &|_| false,
        )
        .unwrap();
    assert_eq!((hits[0].session_id.as_str(), hits[0].target), (bbbb, true));
    assert_eq!(
        (hits[1].session_id.as_str(), hits[1].target, hits[1].matched),
        (aaaa, false, 3)
    );

    // Both wrote the target: the edit at or before the commit time wins over
    // a newer session that wrote it after.
    let q = WhyQuery {
        commit_time: Some(T0 + 4_500),
        ..query(&[RETRY], RETRY)
    };
    let hits = store
        .why(&q, &SearchFilters::default(), &|_| false)
        .unwrap();
    assert_eq!(hits[0].session_id, aaaa);
    assert!(hits[0].before_commit && !hits[1].before_commit);

    // A "go" ask brings the previous substantive message; meta rows are skipped.
    let b = &hits[1];
    assert_eq!((b.ask.as_deref(), b.ask_line), (Some("go"), Some(4)));
    assert!(
        b.context
            .as_deref()
            .unwrap()
            .starts_with("we need a bounded retry loop"),
        "{b:?}"
    );
}

#[test]
fn backfill_fills_a_v6_index_from_stored_rows_and_spans_go_with_the_session() {
    let (dir, store, db) = indexed();
    drop(store);
    // Make it a v6 index: no edit_spans table, version 6.
    let c = rusqlite::Connection::open(&db).unwrap();
    c.execute_batch("DROP TABLE edit_spans; PRAGMA user_version=6;")
        .unwrap();
    drop(c);
    // The transcripts are gone: the backfill must not re-parse them.
    std::fs::remove_dir_all(dir.path().join("projects")).unwrap();
    let mut store = Store::open(&db).unwrap();
    let q = query(&[RETRY], RETRY);
    assert!(store
        .why(&q, &SearchFilters::default(), &|_| false)
        .unwrap()
        .is_empty());
    let version = |db: &Path| -> i64 {
        rusqlite::Connection::open(db)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(version(&db), 6, "opening only creates the table");
    assert_eq!(store.backfill_spans().unwrap(), 1);
    // Spans (v7), then the isMeta pass (v8).
    assert_eq!(version(&db), 8);
    assert_eq!(store.backfill_spans().unwrap(), 0, "once");
    let hits = store
        .why(&q, &SearchFilters::default(), &|_| false)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].ask_line, Some(1));

    store.delete_session_file(&hits[0].file_path).unwrap();
    let left: i64 = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row("SELECT count(*) FROM edit_spans", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0, "spans are removed with their session");
}

#[test]
fn the_backfill_runs_in_steps_and_stamps_v7_only_at_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    for n in 1..=3 {
        let sid = format!("cccc000{n}-0000-4000-8000-000000000000");
        write_session(
            &projects,
            &sid,
            &[
                user(&sid, 1, json!("please add the retry loop to the fetcher")),
                assistant(
                    &sid,
                    2,
                    json!([edit_call("t1", "/w/p/src/fetch.rs", "", RETRY)]),
                ),
                user(&sid, 3, ok("t1")),
            ],
        );
    }
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    index_all(&mut store, &projects, false).unwrap();
    let raw = || rusqlite::Connection::open(&db).unwrap();
    raw()
        .execute_batch("DELETE FROM edit_spans; PRAGMA user_version=6;")
        .unwrap();
    let version = || -> i64 {
        raw()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    };
    let spans = || -> i64 {
        raw()
            .query_row("SELECT count(*) FROM edit_spans", [], |r| r.get(0))
            .unwrap()
    };

    let (last, n) = store.backfill_spans_step(0, 2).unwrap().unwrap();
    assert_eq!(
        (n, spans(), version()),
        (2, 2, 6),
        "two sessions, not stamped yet"
    );
    let (last, n) = store.backfill_spans_step(last, 2).unwrap().unwrap();
    assert_eq!((n, spans(), version()), (1, 3, 6));
    assert_eq!(store.backfill_spans_step(last, 2).unwrap(), None);
    assert_eq!(version(), 7, "stamped once nothing is left");
    assert_eq!(store.backfill_spans_step(0, 2).unwrap(), None);
    let hits = store
        .why(&query(&[RETRY], RETRY), &SearchFilters::default(), &|_| {
            false
        })
        .unwrap();
    assert_eq!(hits.len(), 3);
}

fn user_version(db: &Path) -> i64 {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
}

/// Claude Code marks harness-written user turns with `isMeta`. The parser
/// reads the flag at index time; indexes built before that get it set in
/// place, once: the session keeps its row id, so its chunks and their
/// vectors (the paid embedding index) survive.
#[test]
fn the_is_meta_backfill_marks_rows_in_place_and_keeps_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    let sid = "cccc3333-0000-4000-8000-000000000003";
    // A notice the text heuristic does not know, flagged only by `isMeta`.
    let mut notice = user(sid, 2, json!("Coordinator notice: brokers rebalanced"));
    notice["isMeta"] = json!(true);
    write_session(
        &projects,
        sid,
        &[
            user(sid, 1, json!("we picked kraft brokers for ingest")),
            notice,
        ],
    );
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    index_all(&mut store, &projects, false).unwrap();
    let raw = || rusqlite::Connection::open(&db).unwrap();
    let state = || -> (i64, i64, i64, i64, i64) {
        raw()
            .query_row(
                "SELECT (SELECT is_meta FROM messages WHERE line_no=1),
                        (SELECT is_meta FROM messages WHERE line_no=2),
                        (SELECT count(*) FROM chunks), (SELECT count(*) FROM chunk_vectors),
                        (SELECT user_version FROM pragma_user_version)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap()
    };
    assert_eq!(state().0, 0, "prose");
    assert_eq!(state().1, 1, "the parser reads the flag at index time");
    // As an index from before the flag was read, with an embedded chunk.
    let pk: i64 = raw()
        .query_row("SELECT id FROM sessions", [], |r| r.get(0))
        .unwrap();
    raw()
        .execute_batch(&format!(
            "UPDATE messages SET is_meta=0;
             PRAGMA user_version=7;
             INSERT INTO chunks(id, session_fk, ordinal, text) VALUES (1, {pk}, 0, 'chunk');
             INSERT INTO chunk_vectors(chunk_fk, dim, dtype, vec, model, built_at)
               VALUES (1, 1, 'f32', x'00000000', 'm', 1);"
        ))
        .unwrap();
    assert_eq!(
        store.backfill_spans().unwrap(),
        0,
        "spans were already there"
    );
    assert_eq!(
        state(),
        (0, 1, 1, 1, 8),
        "flag set, chunk and vector kept, v8"
    );
    let same_pk: i64 = raw()
        .query_row("SELECT id FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(same_pk, pk);
    // Once: a second run changes nothing.
    raw()
        .execute("UPDATE messages SET is_meta=0 WHERE line_no=2", [])
        .unwrap();
    store.backfill_spans().unwrap();
    assert_eq!(state().1, 0, "v8 does not run it again");
}

/// A new index is stamped v7, which the previous release (schema v7)
/// still opens; only the CLI's `backfill_meta` moves it to v8.
#[test]
fn a_new_index_stays_readable_by_the_previous_release() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    const PREVIOUS_SCHEMA: i64 = 7;
    assert!(
        user_version(&db) <= PREVIOUS_SCHEMA,
        "{}",
        user_version(&db)
    );
    // Reopening (a server never runs `backfill_meta`) keeps it there.
    drop(Store::open(&db).unwrap());
    assert_eq!(user_version(&db), 7);
    store.backfill_spans().unwrap();
    assert_eq!(user_version(&db), 8, "the CLI's backfill moves it on");
}

/// A transcript path that cannot be read (here a directory: every read
/// fails with the same error) ends that file's scan instead of looping.
#[test]
fn an_unreadable_transcript_never_hangs_the_meta_backfill() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    let sid = "dddd4444-0000-4000-8000-000000000004";
    let file = write_session(&projects, sid, &[user(sid, 1, json!("hello there"))]);
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    index_all(&mut store, &projects, false).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("PRAGMA user_version=7;")
        .unwrap();
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(store.backfill_spans().map(|_| ()));
    });
    wait.recv_timeout(std::time::Duration::from_secs(20))
        .expect("the backfill must finish, not loop on a read error")
        .unwrap();
    assert_eq!(user_version(&db), 8);
}

const ASIDE: &str = "and please use the zebrafinch queue for that";

/// A message typed while the agent works, as Claude Code stores it.
fn mid_turn(sid: &str, i: i64, text: &str) -> Value {
    json!({"type":"attachment","uuid":format!("q{i}"),"timestamp":ts(i),"cwd":"/w/p","sessionId":sid,
           "attachment":{"type":"queued_command","commandMode":"prompt","prompt":text,
                         "origin":{"kind":"human"}}})
}

/// A long request, a message typed mid-turn, a go-ahead, another one typed
/// mid-turn, then the edit.
fn steered_session(projects: &Path) -> PathBuf {
    let sid = "bbbb1111-0000-4000-8000-000000000001";
    write_session(
        projects,
        sid,
        &[
            user(sid, 1, json!("please make the fetcher retry with backoff")),
            mid_turn(sid, 2, "the logs are in the other folder, by the way"),
            user(sid, 3, json!("go")),
            mid_turn(sid, 4, ASIDE),
            assistant(
                sid,
                5,
                json!([edit_call("t1", "/w/p/src/fetch.rs", FETCH, RETRY)]),
            ),
            user(sid, 6, ok("t1")),
        ],
    )
}

fn assert_steered(store: &Store) {
    let hits = store
        .why(&query(&[RETRY], RETRY), &SearchFilters::default(), &|_| {
            false
        })
        .unwrap();
    let hit = hits.iter().find(|h| h.session_id.starts_with("bbbb"));
    let hit = hit.expect("the steered session");
    assert_eq!(hit.ask.as_deref(), Some(ASIDE));
    assert_eq!(
        hit.context.as_deref(),
        Some("please make the fetcher retry with backoff"),
        "an aside never hides the request"
    );
}

#[test]
fn why_shows_a_message_typed_mid_turn_and_the_request_before_it() {
    let dir = tempfile::tempdir().unwrap();
    steered_session(dir.path());
    let mut store = Store::open(&dir.path().join("index.db")).unwrap();
    index_all(&mut store, dir.path(), false).unwrap();
    assert_steered(&store);
}

#[test]
fn messages_typed_mid_turn_are_mended_in_an_older_index_once() {
    let dir = tempfile::tempdir().unwrap();
    let steered = steered_session(dir.path());
    let plain = retry_session(dir.path());
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    index_all(&mut store, dir.path(), false).unwrap();
    // As parser 3 left it, and one file that is gone.
    let raw = rusqlite::Connection::open(&db).unwrap();
    raw.execute_batch(
        "UPDATE messages SET type='attachment', role=NULL, subtype=NULL, is_meta=1,
                content_json='[]', text_for_fts='' WHERE subtype='queued_command';
         UPDATE session_files SET parser_version=3;
         INSERT INTO session_files(path, source_kind, mtime_ns, size, parser_version)
                VALUES ('/gone.jsonl','claude',1,1,2);",
    )
    .unwrap();
    let ids = || -> Vec<i64> {
        raw.prepare("SELECT id FROM messages ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let version = |path: &str| -> i64 {
        raw.query_row(
            "SELECT parser_version FROM session_files WHERE path=?1",
            [path],
            |r| r.get(0),
        )
        .unwrap()
    };
    let before = ids();
    assert_eq!(store.backfill_typed().unwrap(), 2);
    assert_steered(&store);
    assert_eq!(ids(), before, "rows keep their ids, so chunks stay");
    store.fts_integrity_check().unwrap();
    let found = store
        .list_prose_messages("user", None, None, false)
        .unwrap();
    assert!(found.iter().any(|m| m.text == ASIDE));
    for p in [&steered, &plain] {
        assert_eq!(version(&p.to_string_lossy()), 4);
    }
    assert_eq!(version("/gone.jsonl"), 2, "not read, so not done");
    assert_eq!(store.backfill_typed().unwrap(), 0);
}
