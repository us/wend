//! Recall: prose rows only, rare terms with a floor, one passage per session.

use std::path::Path;

use serde_json::{json, Value};
use wend_core::index::index_all;
use wend_core::search::SearchFilters;
use wend_core::store::Store;

fn line(kind: &str, sid: &str, i: i64, extra: Value) -> Value {
    let mut v = json!({"type": kind, "uuid": format!("{kind}{i}"),
        "timestamp": format!("2026-11-20T10:00:{i:02}.000Z"), "cwd": "/w/p", "sessionId": sid});
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

fn user(sid: &str, i: i64, content: Value) -> Value {
    line(
        "user",
        sid,
        i,
        json!({"message": {"role": "user", "content": content}}),
    )
}

fn assistant(sid: &str, i: i64, content: Value) -> Value {
    line(
        "assistant",
        sid,
        i,
        json!({"message": {"role": "assistant", "content": content}}),
    )
}

fn write(projects: &Path, sid: &str, lines: &[Value]) {
    let dir = projects.join("-w-p");
    std::fs::create_dir_all(&dir).unwrap();
    let text: String = lines.iter().map(|l| l.to_string() + "\n").collect();
    std::fs::write(dir.join(format!("{sid}.jsonl")), text).unwrap();
}

fn sid(n: u32) -> String {
    format!("{n:08x}-0000-4000-8000-000000000000")
}

const RARE: &str = "we picked zookeeperless kraftbrokers for the ingest queue";

/// Two prose sessions with the rare terms, a session where "queue" is
/// common, and one holding a single rare term.
fn corpus(projects: &Path) {
    write(projects, &sid(1), &[user(&sid(1), 1, json!(RARE))]);
    write(
        projects,
        &sid(2),
        &[assistant(&sid(2), 1, json!([{"type":"text","text": RARE}]))],
    );
    // "queue" is common: in more than RARE_MIN messages.
    let common: Vec<Value> = (1..=8)
        .map(|i| {
            user(
                &sid(9),
                i,
                json!(format!("the queue holds message number {i}")),
            )
        })
        .collect();
    write(projects, &sid(9), &common);
    // Only one of the rare terms: below the floor of two.
    write(
        projects,
        &sid(10),
        &[user(
            &sid(10),
            1,
            json!("zookeeperless is a word on its own here"),
        )],
    );
}

fn index(projects: &Path, dir: &Path) -> Store {
    let mut store = Store::open(&dir.join("index.db")).unwrap();
    index_all(&mut store, projects, false).unwrap();
    store
}

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    corpus(&projects);
    let store = index(&projects, dir.path());
    (dir, store)
}

#[test]
fn recall_returns_prose_rows_only() {
    let (_d, store) = store();
    let hits = store
        .recall(
            "which queue did zookeeperless kraftbrokers go",
            &SearchFilters::default(),
            10,
        )
        .unwrap();
    let mut sessions: Vec<&str> = hits.iter().map(|h| h.session_id.as_str()).collect();
    sessions.sort();
    assert_eq!(sessions, vec![sid(1), sid(2)], "{hits:?}");
    assert!(hits
        .iter()
        .all(|h| h.rare == 2 && h.passage.contains("kraftbrokers")));
    assert_eq!(
        hits.iter().find(|h| h.session_id == sid(1)).unwrap().role,
        "user"
    );
    // Every other kind of row, next to one prose row with the same terms
    // (kept apart so the terms stay rare): only the prose row comes back.
    let kinds: Vec<(&str, Value)> = vec![
        (
            "tool use",
            assistant(
                &sid(3),
                1,
                json!([
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command": format!("echo {RARE}")}}]),
            ),
        ),
        (
            "tool result",
            user(
                &sid(3),
                1,
                json!([
            {"type":"tool_result","tool_use_id":"t1","content": RARE}]),
            ),
        ),
        (
            "thinking",
            assistant(&sid(3), 1, json!([{"type":"thinking","thinking": RARE}])),
        ),
        (
            "meta",
            user(
                &sid(3),
                1,
                json!(format!(
                    "<local-command-stdout>{RARE}</local-command-stdout>"
                )),
            ),
        ),
        (
            "compaction",
            line(
                "user",
                &sid(3),
                1,
                json!({"isCompactSummary": true, "message": {"role":"user","content": RARE}}),
            ),
        ),
        (
            "text plus a tool call",
            assistant(
                &sid(3),
                1,
                json!([{"type":"text","text": RARE},
            {"type":"tool_use","id":"t2","name":"Read","input":{"file_path":"/w/p/a.rs"}}]),
            ),
        ),
    ];
    for (kind, row) in kinds {
        let dir = tempfile::tempdir().unwrap();
        let projects = dir.path().join("projects");
        write(&projects, &sid(1), &[user(&sid(1), 1, json!(RARE))]);
        write(&projects, &sid(3), &[row]);
        let store = index(&projects, dir.path());
        let hits = store.recall(RARE, &SearchFilters::default(), 10).unwrap();
        let sessions: Vec<&str> = hits.iter().map(|h| h.session_id.as_str()).collect();
        assert_eq!(sessions, vec![sid(1)], "{kind}");
    }
}

#[test]
fn common_terms_never_count_and_one_rare_term_is_not_enough_with_two() {
    let (_d, store) = store();
    let ids = |q: &str| -> Vec<String> {
        let mut v: Vec<String> = store
            .recall(q, &SearchFilters::default(), 10)
            .unwrap()
            .into_iter()
            .map(|h| h.session_id)
            .collect();
        v.sort();
        v
    };
    // "queue" alone is common: nothing is rare, nothing comes back.
    assert!(ids("the queue").is_empty());
    // One rare term says too little: nothing comes back, even where it is.
    assert!(ids("zookeeperless").is_empty());
    // Two rare terms: a hit needs both; the message holding one is dropped.
    assert_eq!(ids("zookeeperless kraftbrokers"), vec![sid(1), sid(2)]);
    // Three or more rare terms: a hit needs three.
    let (_d2, three) = store_of(&[
        (
            sid(1),
            vec![user(
                &sid(1),
                1,
                json!("zookeeperless kraftbrokers quorumless in one"),
            )],
        ),
        (
            sid(2),
            vec![user(
                &sid(2),
                1,
                json!("zookeeperless kraftbrokers only two here"),
            )],
        ),
    ]);
    let hits = three
        .recall(
            "zookeeperless kraftbrokers quorumless",
            &SearchFilters::default(),
            10,
        )
        .unwrap();
    let got: Vec<(&str, usize)> = hits
        .iter()
        .map(|h| (h.session_id.as_str(), h.rare))
        .collect();
    assert_eq!(got, vec![(sid(1).as_str(), 3)]);
}

#[test]
fn recall_takes_the_session_filters_and_survives_hostile_prompts() {
    let (_d, store) = store();
    let only = SearchFilters {
        paths: Some(vec![store_path(&store, &sid(2))]),
        ..SearchFilters::default()
    };
    let hits = store.recall(RARE, &only, 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session_id, sid(2));
    // FTS syntax in a prompt is quoted away, never an error.
    for hostile in [
        r#"" OR * NEAR( kraftbrokers"#,
        "zookeeperless) AND -x",
        "^ : { }",
        "a\0b \u{1}\u{7f}",
    ] {
        store
            .recall(hostile, &SearchFilters::default(), 10)
            .unwrap();
    }
    // A NUL or control character separates terms (FTS5 would reject it).
    let nul = store
        .recall(
            "zookeeperless\0kraftbrokers\u{1b}",
            &SearchFilters::default(),
            10,
        )
        .unwrap();
    assert!(nul.iter().any(|h| h.rare == 2), "{nul:?}");
}

fn store_path(store: &Store, session: &str) -> String {
    let s = store.find_sessions(session, 1).unwrap().remove(0);
    store.session_file_path(s.pk).unwrap().unwrap()
}

/// One store holding the given sessions.
fn store_of(sessions: &[(String, Vec<Value>)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    for (id, lines) in sessions {
        write(&projects, id, lines);
    }
    let store = index(&projects, dir.path());
    (dir, store)
}

fn found(store: &Store, prompt: &str, filters: &SearchFilters) -> Vec<(String, usize)> {
    let mut v: Vec<(String, usize)> = store
        .recall(prompt, filters, 10)
        .unwrap()
        .into_iter()
        .map(|h| (h.session_id, h.rare))
        .collect();
    v.sort();
    v
}

/// Rarity is measured on the rows the caller may see: whether a word is in
/// a teammate's unshared session must not change what comes back (else a
/// prompt could probe for it).
#[test]
fn a_term_only_in_an_unshared_session_changes_nothing() {
    let visible = (
        sid(1),
        vec![user(
            &sid(1),
            1,
            json!("we picked zookeeperless kraftbrokers"),
        )],
    );
    let unshared = (
        sid(2),
        vec![user(
            &sid(2),
            1,
            json!("the probewordxyz plan stays private"),
        )],
    );
    let (_d, store) = store_of(&[visible.clone(), unshared]);
    let only = SearchFilters {
        paths: Some(vec![store_path(&store, &sid(1))]),
        ..SearchFilters::default()
    };
    let baseline = found(&store, "zookeeperless kraftbrokers", &only);
    assert_eq!(baseline, vec![(sid(1), 2)]);
    // Were the unshared word counted, three rare terms would need three.
    assert_eq!(
        found(&store, "zookeeperless kraftbrokers probewordxyz", &only),
        baseline
    );
    // The same as an index where the word does not exist at all.
    let (_d2, alone) = store_of(&[visible]);
    let only = SearchFilters {
        paths: Some(vec![store_path(&alone, &sid(1))]),
        ..SearchFilters::default()
    };
    assert_eq!(
        found(&alone, "zookeeperless kraftbrokers probewordxyz", &only),
        baseline
    );
}

/// Claude Code marks harness text in the user turn with `isMeta`: skill
/// bodies, notices. The flag keeps them out; known kinds are also caught by
/// their text in rows indexed before the flag was read.
#[test]
fn is_meta_rows_never_count_as_prose() {
    let flagged = line(
        "user",
        &sid(3),
        1,
        json!({"isMeta": true,
        "message": {"role":"user","content": format!("Coordinator notice: {RARE}")}}),
    );
    let skill = user(
        &sid(4),
        1,
        json!(format!(
            "Base directory for this skill: /Users/dev/.claude/skills/x\n\n{RARE}"
        )),
    );
    let notice = user(
        &sid(5),
        1,
        json!(format!("[SYSTEM NOTIFICATION - NOT USER INPUT] {RARE}")),
    );
    let (_d, store) = store_of(&[
        (sid(1), vec![user(&sid(1), 1, json!(RARE))]),
        (sid(3), vec![flagged]),
        (sid(4), vec![skill]),
        (sid(5), vec![notice]),
    ]);
    assert_eq!(
        found(
            &store,
            "zookeeperless kraftbrokers",
            &SearchFilters::default()
        ),
        vec![(sid(1), 2)]
    );
}

/// Operational rows are dropped before a session's best row is picked, and
/// checked on the whole message, not only on the 400-character cut.
#[test]
fn operational_rows_are_dropped_on_the_whole_message_before_the_pick() {
    // Session 1: its best row (three rare terms) carries a URL; its next
    // row is plain prose and must still come back.
    let s1 = vec![
        user(
            &sid(1),
            1,
            json!("zookeeperless kraftbrokers quorumless notes at github.com/acme/x"),
        ),
        user(
            &sid(1),
            2,
            json!("we kept zookeeperless kraftbrokers quorumless for ordering"),
        ),
    ];
    // Session 2: the rare terms deep inside a long fence; the cut window
    // around them shows no fence marker.
    let fence = format!(
        "here is the config\n```\n{}\nzookeeperless kraftbrokers quorumless\n{}\n```\nthat is all",
        "x".repeat(600),
        "y".repeat(600)
    );
    // Session 3: a command line the cut would start mid-line.
    let command = format!(
        "{} zookeeperless kraftbrokers quorumless\ngit push --force origin main",
        "z ".repeat(300)
    );
    let (_d, store) = store_of(&[
        (sid(1), s1),
        (sid(2), vec![user(&sid(2), 1, json!(fence))]),
        (sid(3), vec![user(&sid(3), 1, json!(command))]),
    ]);
    let hits = store
        .recall(
            "zookeeperless kraftbrokers quorumless",
            &SearchFilters::default(),
            10,
        )
        .unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(
        (hits[0].session_id.as_str(), hits[0].line_no, hits[0].rare),
        (sid(1).as_str(), 2, 3)
    );
}

/// Porter stems: `migrate` and `migrations` are one term to FTS and count
/// once; distinct words in the same row still count separately.
#[test]
fn terms_with_one_stem_count_once() {
    let (_d, store) = store_of(&[(
        sid(1),
        vec![user(
            &sid(1),
            1,
            json!("we migrate the migrations table with zookeeperless care"),
        )],
    )]);
    assert_eq!(
        // Counted twice, the three would need three and give 3.
        found(
            &store,
            "migrate migrations zookeeperless",
            &SearchFilters::default()
        ),
        vec![(sid(1), 2)]
    );
    assert_eq!(
        found(
            &store,
            "migrations zookeeperless",
            &SearchFilters::default()
        ),
        vec![(sid(1), 2)]
    );
}

/// Indexes built before the parser read `isMeta` get the flag set in place,
/// once: the session keeps its row id, so its chunks and their vectors (the
/// paid embedding index) survive.
#[test]
fn the_is_meta_backfill_marks_rows_in_place_and_keeps_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    // A notice the text heuristic does not know, flagged only by `isMeta`.
    write(
        &projects,
        &sid(1),
        &[
            user(
                &sid(1),
                1,
                json!("we picked zookeeperless kraftbrokers for ingest"),
            ),
            line(
                "user",
                &sid(1),
                2,
                json!({"isMeta": true,
                "message": {"role":"user","content":"Coordinator notice: zookeeperless kraftbrokers rebalanced"}}),
            ),
        ],
    );
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    index_all(&mut store, &projects, false).unwrap();
    let raw = || rusqlite::Connection::open(&db).unwrap();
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
    let recalled = |store: &Store| {
        store
            .recall("zookeeperless kraftbrokers", &SearchFilters::default(), 10)
            .unwrap()
            .into_iter()
            .map(|h| h.line_no)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        store.backfill_spans().unwrap(),
        0,
        "spans were already there"
    );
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
    assert_eq!(
        state(),
        (0, 1, 1, 1, 8),
        "flag set, chunk and vector kept, v8"
    );
    let same_pk: i64 = raw()
        .query_row("SELECT id FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(same_pk, pk);
    assert_eq!(recalled(&store), vec![1], "only the prose row is recalled");
    // Once: a second run changes nothing.
    raw()
        .execute("UPDATE messages SET is_meta=0 WHERE line_no=2", [])
        .unwrap();
    store.backfill_spans().unwrap();
    assert_eq!(state().1, 0, "v8 does not run it again");
}

fn user_version(db: &Path) -> i64 {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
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
    write(&projects, &sid(1), &[user(&sid(1), 1, json!(RARE))]);
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    index_all(&mut store, &projects, false).unwrap();
    let file = projects.join("-w-p").join(format!("{}.jsonl", sid(1)));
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

/// Probe cost on a large index: 300k messages from a 300-word vocabulary
/// (every word common) and a 4 KB prompt of hyphenated common-word phrases.
/// Prints the time of one recall, whole index and with a paths filter.
/// `cargo test -p wend-core --test recall_golden worst_case -- --ignored --nocapture`
#[test]
#[ignore]
fn worst_case_prompt_cost() {
    const SESSIONS: usize = 1000;
    const PER_SESSION: usize = 300;
    let words: Vec<String> = (0..300).map(|i| format!("word{i:03}x")).collect();
    let far: Vec<String> = (0..20).map(|i| format!("farword{i:02}x")).collect();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    drop(Store::open(&db).unwrap());
    let mut c = rusqlite::Connection::open(&db).unwrap();
    let tx = c.transaction().unwrap();
    let mut x: u64 = 7;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for s in 0..SESSIONS {
        tx.execute(
            "INSERT INTO sessions(session_id, source_kind, file_path, title, message_count) VALUES (?1, 'claude', ?2, '', 0)",
            rusqlite::params![format!("s{s}"), format!("/p/s{s}.jsonl")],
        )
        .unwrap();
        let fk = tx.last_insert_rowid();
        for l in 0..PER_SESSION {
            // Twenty words in every message, always in the same order, plus
            // five random ones: the twenty are in every row, and no two of
            // them ever appear in reverse order.
            let mut text: Vec<&str> = words[..20].iter().map(String::as_str).collect();
            text.extend((0..5).map(|_| words[(next() % words.len() as u64) as usize].as_str()));
            // Words only in the last three quarters of the sessions.
            if s >= SESSIONS / 4 {
                text.extend(far.iter().map(String::as_str));
            }
            let text = text.join(" ");
            tx.execute(
                "INSERT INTO messages(session_fk, line_no, type, role, content_json, text_for_fts, is_meta)
                 VALUES (?1, ?2, 'user', 'user', ?3, ?4, 0)",
                rusqlite::params![
                    fk,
                    l as i64,
                    serde_json::json!([{"kind":"text","text": text}]).to_string(),
                    text
                ],
            )
            .unwrap();
        }
    }
    tx.commit().unwrap();
    drop(c);
    // Hyphenated pairs of the everywhere-words in reverse order: each is a
    // phrase that never matches, over two posting lists of every row.
    let mut prompt = String::new();
    'pairs: for a in (0..20).rev() {
        for b in (0..a).rev() {
            if prompt.len() > 4000 {
                break 'pairs;
            }
            prompt.push_str(&format!("{}-{} ", words[a], words[b]));
        }
    }
    // A prompt of the far words only, for the quarter that never holds them.
    let far_prompt = far.join(" ");
    let store = Store::open(&db).unwrap();
    let all = SearchFilters {
        paths: Some((0..SESSIONS).map(|s| format!("/p/s{s}.jsonl")).collect()),
        ..SearchFilters::default()
    };
    // Only the last session visible: every word is in all 300k rows, but its
    // visible rows come last in each posting list.
    let last = SearchFilters {
        paths: Some(vec![format!("/p/s{}.jsonl", SESSIONS - 1)]),
        ..SearchFilters::default()
    };
    for (name, filters) in [
        ("whole index", SearchFilters::default()),
        ("paths filter", all),
        ("last session only", last),
    ] {
        let t = std::time::Instant::now();
        let hits = store.recall(&prompt, &filters, 20).unwrap();
        println!(
            "worst case ({name}): {} ms, {} hits, prompt {} bytes",
            t.elapsed().as_millis(),
            hits.len(),
            prompt.len()
        );
    }
    // The first quarter visible (under the small-part cutoff, so it is
    // walked message by message), asked only for words it never holds.
    let quarter = SearchFilters {
        paths: Some(
            (0..SESSIONS / 4 - 10)
                .map(|s| format!("/p/s{s}.jsonl"))
                .collect(),
        ),
        ..SearchFilters::default()
    };
    let t = std::time::Instant::now();
    let hits = store.recall(&far_prompt, &quarter, 20).unwrap();
    println!(
        "worst case (a quarter visible, words only outside it): {} ms, {} hits",
        t.elapsed().as_millis(),
        hits.len()
    );
    // Every fourth session visible (hundreds of ranges, so one scan per
    // term across the whole index), asked for words only the others hold.
    let scattered = SearchFilters {
        paths: Some(
            (0..SESSIONS)
                .step_by(4)
                .map(|s| format!("/p/s{s}.jsonl"))
                .collect(),
        ),
        ..SearchFilters::default()
    };
    let t = std::time::Instant::now();
    let hits = store.recall(&far_prompt, &scattered, 20).unwrap();
    println!(
        "worst case (every fourth session visible, words only outside them): {} ms, {} hits",
        t.elapsed().as_millis(),
        hits.len()
    );
}

/// Does recall over several member indexes scale across threads, as the
/// server runs it (4 at once)? 10 copies of a 100k-message index, one
/// recall each: sequential total versus 4 worker threads. With
/// `WEND_BENCH_MEMSTATUS=0` SQLite's global memory statistics are switched
/// off first (they take one process-wide mutex on every allocation).
/// `cargo test -p wend-core --test recall_golden parallel -- --ignored --nocapture`
#[test]
#[ignore]
fn parallel_recall_scaling() {
    if std::env::var("WEND_BENCH_MEMSTATUS").as_deref() == Ok("0") {
        // Must run before SQLite initializes; this test runs alone.
        let rc =
            unsafe { rusqlite::ffi::sqlite3_config(rusqlite::ffi::SQLITE_CONFIG_MEMSTATUS, 0) };
        assert_eq!(rc, rusqlite::ffi::SQLITE_OK);
    }
    const SESSIONS: usize = 400;
    const PER_SESSION: usize = 250;
    let words: Vec<String> = (0..300).map(|i| format!("word{i:03}x")).collect();
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.db");
    drop(Store::open(&base).unwrap());
    let mut c = rusqlite::Connection::open(&base).unwrap();
    let tx = c.transaction().unwrap();
    let mut x: u64 = 11;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for s in 0..SESSIONS {
        tx.execute(
            "INSERT INTO sessions(session_id, source_kind, file_path, title, message_count) VALUES (?1, 'claude', ?2, '', 0)",
            rusqlite::params![format!("s{s}"), format!("/p/s{s}.jsonl")],
        )
        .unwrap();
        let fk = tx.last_insert_rowid();
        for l in 0..PER_SESSION {
            let text: Vec<&str> = (0..25)
                .map(|_| words[(next() % words.len() as u64) as usize].as_str())
                .collect();
            let text = text.join(" ");
            tx.execute(
                "INSERT INTO messages(session_fk, line_no, type, role, content_json, text_for_fts, is_meta)
                 VALUES (?1, ?2, 'user', 'user', ?3, ?4, 0)",
                rusqlite::params![fk, l as i64, serde_json::json!([{"kind":"text","text": text}]).to_string(), text],
            )
            .unwrap();
        }
    }
    tx.commit().unwrap();
    c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    drop(c);
    let copies: Vec<std::path::PathBuf> = (0..10)
        .map(|i| {
            let p = dir.path().join(format!("m{i}.db"));
            std::fs::copy(&base, &p).unwrap();
            p
        })
        .collect();
    // Every fourth session visible, as a member's shares; a prompt of the
    // vocabulary, so every member does real probing work.
    let filters = SearchFilters {
        paths: Some(
            (0..SESSIONS)
                .step_by(4)
                .map(|s| format!("/p/s{s}.jsonl"))
                .collect(),
        ),
        ..SearchFilters::default()
    };
    let prompt: String = words[..64].join(" ");
    let stores: Vec<std::sync::Mutex<Store>> = copies
        .iter()
        .map(|p| std::sync::Mutex::new(Store::open(p).unwrap()))
        .collect();
    // Warm each copy once (page cache, prepared statements).
    for s in &stores {
        s.lock().unwrap().recall(&prompt, &filters, 20).unwrap();
    }
    let t = std::time::Instant::now();
    let mut each = Vec::new();
    for s in &stores {
        let t1 = std::time::Instant::now();
        s.lock().unwrap().recall(&prompt, &filters, 20).unwrap();
        each.push(t1.elapsed().as_millis());
    }
    let sequential = t.elapsed().as_millis();
    let next_job = std::sync::atomic::AtomicUsize::new(0);
    let t = std::time::Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| loop {
                let i = next_job.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some(s) = stores.get(i) else { break };
                s.lock().unwrap().recall(&prompt, &filters, 20).unwrap();
            });
        }
    });
    let parallel = t.elapsed().as_millis();
    println!(
        "memstatus {}: per member {each:?} ms, sequential {sequential} ms, 4 threads {parallel} ms",
        std::env::var("WEND_BENCH_MEMSTATUS").unwrap_or_else(|_| "on".into())
    );
}
