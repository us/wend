//! Integration test: index the fixture corpus into a temp DB and assert counts,
//! idempotency (no duplicates on re-index), and that keyword search works.
//! Hermetic: uses a tempdir, never `~/.claude`.

use std::path::PathBuf;
use wend_core::index::{index_all, index_all_sources, index_codex, Sources};
use wend_core::search::{now_ms, search, SearchFilters};
use wend_core::store::Store;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

/// Build a temp `projects/<encoded>/<session>.jsonl` tree from a fixture.
fn temp_projects() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    let proj = projects.join("-Users-dev-proj");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::copy(
        fixture("basic_session.jsonl"),
        proj.join("basic_session.jsonl"),
    )
    .unwrap();
    (dir, projects)
}

#[test]
fn indexes_fixture_and_search_finds_it() {
    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();

    let stats = index_all(&mut store, &projects, false).unwrap();
    assert_eq!(stats.files_seen, 1);
    assert_eq!(stats.indexed, 1);
    assert_eq!(store.session_count().unwrap(), 1);
    assert_eq!(
        store.message_count().unwrap(),
        7,
        "7 graph nodes from the fixture"
    );

    // keyword search hits the indexed content
    let hits = search(&store, "gradient", 10, &SearchFilters::default(), now_ms()).unwrap();
    assert!(!hits.is_empty(), "expected a match for 'gradient'");
    assert!(hits.iter().any(|h| h.session_id == "basic_session"));
    assert!(
        hits.iter().all(|h| h.snippet.contains("[gradient]")),
        "every result shows its match: {hits:?}"
    );

    // a query whose words don't all appear in one message still finds it
    let loose = search(
        &store,
        "gradient unrelatedword",
        10,
        &SearchFilters::default(),
        now_ms(),
    )
    .unwrap();
    assert!(loose.iter().any(|h| h.session_id == "basic_session"));

    // thinking text must not be searchable
    let secret = search(
        &store,
        "private reasoning",
        10,
        &SearchFilters::default(),
        now_ms(),
    )
    .unwrap();
    assert!(secret.is_empty(), "thinking blocks must not be indexed");
}

#[test]
fn role_filter_restricts_matches_to_one_side() {
    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, &projects, false).unwrap();

    // "explosion" is only in the user's message; "Picking" only in the
    // assistant's. Each term must be found under its own role and hidden under
    // the other. (Note: a tool_result rides in a user-role message, so the tool
    // output "clip_grad_norm_" is user-side here — tool content isn't a role.)
    assert!(!search(
        &store,
        "explosion",
        10,
        &SearchFilters {
            role: Some("user".into()),
            ..Default::default()
        },
        now_ms()
    )
    .unwrap()
    .is_empty());
    assert!(search(
        &store,
        "explosion",
        10,
        &SearchFilters {
            role: Some("assistant".into()),
            ..Default::default()
        },
        now_ms()
    )
    .unwrap()
    .is_empty());
    assert!(!search(
        &store,
        "Picking",
        10,
        &SearchFilters {
            role: Some("assistant".into()),
            ..Default::default()
        },
        now_ms()
    )
    .unwrap()
    .is_empty());
    assert!(search(
        &store,
        "Picking",
        10,
        &SearchFilters {
            role: Some("user".into()),
            ..Default::default()
        },
        now_ms()
    )
    .unwrap()
    .is_empty());
}

#[test]
fn list_prose_messages_dumps_typed_prompts_only() {
    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, &projects, false).unwrap();

    let msgs = store
        .list_prose_messages("user", None, None, false)
        .unwrap();
    let texts: Vec<&str> = msgs.iter().map(|m| m.text.as_str()).collect();

    // The user's real typed prompt is dumped...
    assert!(texts.iter().any(|t| t.contains("gradient explosion")));
    // ...but a tool_result riding in a user-role message is NOT (not typed prose).
    assert!(
        !texts.iter().any(|t| t.contains("clip_grad_norm_")),
        "tool output must not leak into the typed-prompt dump"
    );
    // ...and the assistant side is excluded from a user dump.
    assert!(!texts.iter().any(|t| t.contains("Picking")));

    // limit caps the total.
    assert!(
        store
            .list_prose_messages("user", Some(1), None, false)
            .unwrap()
            .len()
            <= 1
    );
}

/// Claude Code writes its own text into the user turn. None of it is a prompt
/// the person typed, and the limit counts typed prompts only.
#[test]
fn list_prose_messages_leaves_out_what_the_program_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("-w-p");
    std::fs::create_dir_all(&project).unwrap();
    let user = |i: usize, text: &str, flag: Option<&str>| {
        let mut v = serde_json::json!({"type":"user","uuid":format!("u{i}"),"cwd":"/w/p",
            "timestamp":format!("2026-12-01T10:00:{i:02}Z"),
            "message":{"role":"user","content":text}});
        if let Some(flag) = flag {
            v[flag] = true.into();
        }
        v
    };
    let assistant = serde_json::json!({"type":"assistant","uuid":"a1","cwd":"/w/p",
        "timestamp":"2026-12-01T10:00:30Z","message":{"role":"assistant",
        "content":[{"type":"text","text":"Stop hook feedback is what I read first."}]}});
    let lines = [
        user(1, "first typed prompt", None),
        user(2, "A skill body the program loaded", Some("isMeta")),
        user(
            3,
            "A summary of the session so far",
            Some("isCompactSummary"),
        ),
        user(
            4,
            "This session is being continued from a previous conversation",
            None,
        ),
        user(5, "Stop hook feedback:\nrun the tests", None),
        user(6, "Another Claude session sent a message: hi", None),
        user(7, "Command running in background with ID: b1", None),
        user(
            8,
            "Caveat: The messages below were generated by the user",
            None,
        ),
        user(9, "why does the Stop hook feedback come twice", None),
        user(10, "last typed prompt", None),
        user(11, "Stop hook feedback:\nonce more", None),
        // Typed, about the program: kept.
        user(12, "Stop hook feedback is printed twice", None),
        user(13, "why does idle_notification fire twice", None),
        user(14, "{\"type\":\"idle_notification\",\"from\":\"w\"}", None),
        // Only its mark tells that the program wrote it.
        user(15, "Notes that came with the image", Some("isMeta")),
        assistant,
    ];
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(project.join("s1.jsonl"), text).unwrap();
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    index_all(&mut store, dir.path(), false).unwrap();
    // A row from before the program's texts were marked, its transcript gone.
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE messages SET is_meta=NULL, text_for_fts='Base directory for this skill: /x'
             WHERE text_for_fts LIKE 'A skill body%'",
            [],
        )
        .unwrap();

    let dump = |role: &str, limit: Option<usize>, tail: bool| -> Vec<String> {
        store
            .list_prose_messages(role, limit, None, tail)
            .unwrap()
            .into_iter()
            .map(|m| m.text)
            .collect()
    };
    let typed = [
        "first typed prompt",
        "why does the Stop hook feedback come twice",
        "last typed prompt",
        "Stop hook feedback is printed twice",
        "why does idle_notification fire twice",
    ];
    assert_eq!(dump("user", None, false), typed);
    assert_eq!(dump("user", Some(2), false), typed[..2]);
    assert_eq!(dump("user", Some(2), true), typed[3..]);
    assert!(dump("user", Some(0), false).is_empty());
    // The rule is about the user turn: an assistant may say the same words.
    assert_eq!(dump("assistant", None, false).len(), 1);
}

#[test]
fn reindex_is_idempotent_no_duplicates() {
    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();

    index_all(&mut store, &projects, false).unwrap();
    let sessions_after_first = store.session_count().unwrap();
    let messages_after_first = store.message_count().unwrap();

    // Full re-index 2 more times → counts must not grow (per-file replacement).
    index_all(&mut store, &projects, false).unwrap();
    index_all(&mut store, &projects, false).unwrap();
    assert_eq!(store.session_count().unwrap(), sessions_after_first);
    assert_eq!(store.message_count().unwrap(), messages_after_first);

    // Search still returns exactly one session (no duplicate rows).
    let hits = search(&store, "gradient", 50, &SearchFilters::default(), now_ms()).unwrap();
    let distinct_sessions: std::collections::HashSet<_> =
        hits.iter().map(|h| h.session_id.clone()).collect();
    assert_eq!(distinct_sessions.len(), 1);

    // No orphans, FTS consistent.
    assert_eq!(store.foreign_key_violations().unwrap(), 0);
    store.fts_integrity_check().unwrap();
}

#[test]
fn recover_surfaces_pre_compaction_history() {
    use wend_core::recover::{recover_session, Item};

    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, &projects, false).unwrap();
    let sess = store
        .find_sessions("basic_session", 5)
        .unwrap()
        .into_iter()
        .next()
        .unwrap();

    let rec = recover_session(&store, sess.pk).unwrap();
    assert_eq!(rec.boundary_count, 1, "fixture has one compaction boundary");
    assert_eq!(
        rec.recovered_count, 5,
        "5 message rows precede the boundary"
    );

    // The pre-compaction assistant turn must be recovered AND flagged as hidden.
    let has_flagged_pre = rec.items.iter().any(|it| {
        matches!(it, Item::Message(m)
            if m.pre_compaction && m.row.content_json.contains("Clip the gradients"))
    });
    assert!(
        has_flagged_pre,
        "pre-compaction content must be recovered + flagged"
    );

    // There is a boundary marker, and at least one post-compaction (unflagged) msg.
    assert!(rec.items.iter().any(|it| matches!(it, Item::Boundary(_))));
    assert!(rec
        .items
        .iter()
        .any(|it| matches!(it, Item::Message(m) if !m.pre_compaction)));
}

#[test]
fn name_makes_session_findable_by_alias() {
    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, &projects, false).unwrap();

    let sess = store
        .find_sessions("basic_session", 5)
        .unwrap()
        .into_iter()
        .next()
        .expect("fixture session indexed");

    // A token that appears nowhere in the fixture's message content.
    let alias = "qqzz-unique-alias-token";
    assert!(
        search(&store, alias, 5, &SearchFilters::default(), now_ms())
            .unwrap()
            .is_empty(),
        "precondition: alias token must not exist in message bodies"
    );

    store.set_custom_title(sess.pk, alias).unwrap();

    let hits = search(&store, alias, 5, &SearchFilters::default(), now_ms()).unwrap();
    assert!(
        hits.iter().any(|h| h.session_id == "basic_session"),
        "after naming, the session must be findable by its alias (title search)"
    );
    // FK + FTS stay consistent after the title update.
    assert_eq!(store.foreign_key_violations().unwrap(), 0);
    store.fts_integrity_check().unwrap();
}

#[test]
fn reindex_after_mutation_leaves_no_orphans() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    let proj = projects.join("-Users-dev-proj");
    std::fs::create_dir_all(&proj).unwrap();
    let file = proj.join("s.jsonl");
    std::fs::copy(fixture("basic_session.jsonl"), &file).unwrap();

    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, &projects, false).unwrap();
    assert!(
        !search(&store, "gradient", 10, &SearchFilters::default(), now_ms())
            .unwrap()
            .is_empty()
    );

    // Mutate: the same messages with other words in them.
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text
        .replace("gradient", "momentum")
        .replace("Gradient", "Momentum");
    std::fs::write(&file, text).unwrap();
    index_all(&mut store, &projects, false).unwrap();

    assert_eq!(store.session_count().unwrap(), 1);
    assert_eq!(store.message_count().unwrap(), 7, "no message twice");
    // Old content no longer searchable → no orphan FTS rows.
    assert!(
        search(&store, "gradient", 10, &SearchFilters::default(), now_ms())
            .unwrap()
            .is_empty()
    );
    assert!(
        !search(&store, "momentum", 10, &SearchFilters::default(), now_ms())
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.foreign_key_violations().unwrap(), 0);
    store.fts_integrity_check().unwrap();
}

#[test]
fn topology_groups_worktree_sessions() {
    use wend_core::topology::{build, Confidence};

    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, &projects, false).unwrap();

    let topo = build(&store, None).unwrap();
    assert_eq!(topo.projects.len(), 1, "one repo");
    let proj = &topo.projects[0];
    assert_eq!(proj.repo, "/Users/dev/proj");

    // The fixture session carries a worktree-state record (worktree "exp"),
    // so it groups under that worktree, not as a main session.
    assert_eq!(proj.worktrees.len(), 1);
    let wt = &proj.worktrees[0];
    assert_eq!(wt.name, "exp");
    assert_eq!(wt.confidence, Confidence::Explicit);
    assert_eq!(wt.branch.as_deref(), Some("exp"));
    assert_eq!(wt.sessions.len(), 1);

    // Filter that matches nothing → empty topology.
    assert!(build(&store, Some("nonexistent-xyz"))
        .unwrap()
        .projects
        .is_empty());
}

#[test]
fn huge_limit_does_not_panic() {
    // Regression: search --limit above the internal raw cap used to panic
    // (clamp(min=limit, max=CAP) with min>max).
    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, &projects, false).unwrap();
    let hits = search(
        &store,
        "gradient",
        10_000_000,
        &SearchFilters::default(),
        now_ms(),
    )
    .unwrap();
    assert!(hits.len() <= 1, "only one session in the fixture");
}

#[test]
fn alias_survives_full_reindex() {
    // Regression: a user alias (custom_title) lives only in the DB; a full
    // `index` (DELETE+reinsert) used to wipe it. It must be preserved.
    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, &projects, false).unwrap();
    let sess = store
        .find_sessions("basic_session", 5)
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    store
        .set_custom_title(sess.pk, "keepme-alias-token")
        .unwrap();
    assert!(!search(
        &store,
        "keepme-alias-token",
        5,
        &SearchFilters::default(),
        now_ms()
    )
    .unwrap()
    .is_empty());

    // FULL reindex (not incremental) must NOT wipe the alias.
    index_all(&mut store, &projects, false).unwrap();
    let hits = search(
        &store,
        "keepme-alias-token",
        5,
        &SearchFilters::default(),
        now_ms(),
    )
    .unwrap();
    assert!(
        hits.iter().any(|h| h.session_id == "basic_session"),
        "alias must survive a full re-index"
    );
}

#[test]
fn incremental_skips_unchanged_files() {
    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();

    let first = index_all(&mut store, &projects, true).unwrap();
    assert_eq!(first.indexed, 1);
    assert_eq!(first.skipped_unchanged, 0);

    let second = index_all(&mut store, &projects, true).unwrap();
    assert_eq!(second.indexed, 0, "unchanged file must be skipped");
    assert_eq!(second.skipped_unchanged, 1);
}

/// A Codex rollout log indexes as source `codex`: user/assistant turns are
/// searchable, the title derives from the first prompt, and resume points at
/// the codex CLI (covered in the CLI, here: source is stored).
#[test]
fn codex_rollout_indexes_as_codex_source() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let codex = dir.path().join("codex");
    std::fs::create_dir_all(codex.join("2026/09/04")).unwrap();
    std::fs::write(
        codex.join("2026/09/04/rollout-test.jsonl"),
        "{\"timestamp\":\"2026-09-04T13:24:40.608Z\",\"ordinal\":0,\"type\":\"session_meta\",\"payload\":{\"session_id\":\"codex-sess-1\",\"cwd\":\"/Users/dev/proj\"}}\n\
         {\"timestamp\":\"2026-09-04T13:24:43.923Z\",\"ordinal\":1,\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"UserMessage\",\"id\":\"u1\",\"content\":[{\"type\":\"text\",\"text\":\"deferasiroxaban dosage question\"}]}}}\n\
         {\"timestamp\":\"2026-09-04T13:24:44.086Z\",\"ordinal\":2,\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"AgentMessage\",\"id\":\"a1\",\"content\":[{\"type\":\"Text\",\"text\":\"here is the answer\"}]}}}\n",
    )
    .unwrap();

    let mut store = Store::open_in_memory().unwrap();
    let sources = Sources {
        claude: &projects,
        codex: &codex,
        opencode_db: None,
    };
    let stats = index_all_sources(&mut store, &sources, false, &mut |_, _| {}).unwrap();
    assert_eq!(stats.indexed, 1);

    let sess = store
        .find_sessions("codex-sess-1", 5)
        .unwrap()
        .into_iter()
        .next()
        .expect("codex session indexed");
    assert_eq!(sess.source, "codex");
    assert_eq!(sess.project_path.as_deref(), Some("/Users/dev/proj"));

    let hits = search(
        &store,
        "deferasiroxaban",
        10,
        &SearchFilters::default(),
        now_ms(),
    )
    .unwrap();
    assert!(
        hits.iter()
            .any(|h| h.session_id == "codex-sess-1" && h.source == "codex"),
        "codex content must be searchable with its source attached"
    );

    // Incremental re-index skips the unchanged rollout log.
    let second = index_all_sources(&mut store, &sources, true, &mut |_, _| {}).unwrap();
    assert_eq!(second.indexed, 0);
    assert_eq!(second.skipped_unchanged, 1);
}

/// `--source` narrows keyword search to one agent product.
#[test]
fn source_filter_narrows_search_to_one_product() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    let proj = projects.join("-Users-dev-proj");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::copy(
        fixture("basic_session.jsonl"),
        proj.join("basic_session.jsonl"),
    )
    .unwrap();
    let codex = dir.path().join("codex");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(
        codex.join("rollout-x.jsonl"),
        "{\"timestamp\":\"2026-09-04T13:24:40.608Z\",\"ordinal\":0,\"type\":\"session_meta\",\"payload\":{\"session_id\":\"codex-x\",\"cwd\":\"/Users/dev/proj\"}}\n\
         {\"timestamp\":\"2026-09-04T13:24:43.923Z\",\"ordinal\":1,\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"UserMessage\",\"id\":\"u1\",\"content\":[{\"type\":\"text\",\"text\":\"gradient zebra stripes\"}]}}}\n",
    )
    .unwrap();

    let mut store = Store::open_in_memory().unwrap();
    let sources = Sources {
        claude: &projects,
        codex: &codex,
        opencode_db: None,
    };
    index_all_sources(&mut store, &sources, false, &mut |_, _| {}).unwrap();

    // Unfiltered finds both sessions (claude fixture + codex share "gradient").
    let all = search(&store, "gradient", 10, &SearchFilters::default(), now_ms()).unwrap();
    assert_eq!(all.len(), 2);

    let claude_only = search(
        &store,
        "gradient",
        10,
        &SearchFilters {
            source: Some("claude".into()),
            ..Default::default()
        },
        now_ms(),
    )
    .unwrap();
    assert_eq!(claude_only.len(), 1);
    assert!(claude_only.iter().all(|h| h.source == "claude"));

    let codex_only = search(
        &store,
        "gradient",
        10,
        &SearchFilters {
            source: Some("codex".into()),
            ..Default::default()
        },
        now_ms(),
    )
    .unwrap();
    assert_eq!(codex_only.len(), 1);
    assert!(codex_only.iter().all(|h| h.source == "codex"));

    // Title tier honors the filter too (codex title derives from its prompt).
    let titled = search(
        &store,
        "zebra",
        10,
        &SearchFilters {
            source: Some("claude".into()),
            ..Default::default()
        },
        now_ms(),
    )
    .unwrap();
    assert!(titled.is_empty(), "zebra lives only in the codex session");

    // ...and the prose dump as well.
    let dump = store
        .list_prose_messages("user", None, Some("codex"), false)
        .unwrap();
    assert!(!dump.is_empty());
    assert!(dump.iter().all(|m| m.source == "codex"));

    // --tail returns the newest messages in flow order.
    let head = store
        .list_prose_messages("user", Some(1), None, false)
        .unwrap();
    let tail = store
        .list_prose_messages("user", Some(1), None, true)
        .unwrap();
    assert_eq!(head.len(), 1);
    assert_eq!(tail.len(), 1);
    assert_ne!(
        head[0].text, tail[0].text,
        "head and tail of a 2-message dump must differ"
    );
}

#[test]
fn project_and_since_filters_narrow_results() {
    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, &projects, false).unwrap();
    let any = search(&store, "gradient", 10, &SearchFilters::default(), now_ms()).unwrap();
    assert!(!any.is_empty());
    let other = SearchFilters {
        project: Some("no-such-project".into()),
        ..Default::default()
    };
    assert!(search(&store, "gradient", 10, &other, now_ms())
        .unwrap()
        .is_empty());
    let future = SearchFilters {
        since_ms: Some(now_ms() + 86_400_000),
        ..Default::default()
    };
    assert!(search(&store, "gradient", 10, &future, now_ms())
        .unwrap()
        .is_empty());
    let hit_project = &any[0].project;
    let same = SearchFilters {
        project: Some(hit_project.clone()),
        ..Default::default()
    };
    assert!(!search(&store, "gradient", 10, &same, now_ms())
        .unwrap()
        .is_empty());
}

/// One-message session with a given timestamp and user text.
fn write_session(dir: &std::path::Path, id: &str, ts: &str, text: &str) {
    let proj = dir.join("-p");
    std::fs::create_dir_all(&proj).unwrap();
    let line = serde_json::json!({"type":"user","uuid":format!("{id}-u"),"parentUuid":null,"timestamp":ts,
        "cwd":"/p","sessionId":id,"message":{"role":"user","content":text}});
    std::fs::write(proj.join(format!("{id}.jsonl")), format!("{line}\n")).unwrap();
}

#[test]
fn recency_lifts_fresh_sessions_but_never_over_a_clearly_better_match() {
    let dir = tempfile::tempdir().unwrap();
    let now = chrono_like_ms("2026-11-30T12:00:00Z");
    write_session(
        dir.path(),
        "zz-fresh",
        "2026-11-30T11:00:00.000Z",
        "we chose kafka for the event queue today",
    );
    write_session(
        dir.path(),
        "aa-old",
        "2026-09-01T11:00:00.000Z",
        "we chose kafka for the event queue today",
    );
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, dir.path(), false).unwrap();
    let hits = search(&store, "kafka", 10, &SearchFilters::default(), now).unwrap();
    let order: Vec<_> = hits.iter().map(|h| h.session_id.as_str()).collect();
    assert_eq!(
        order,
        vec!["zz-fresh", "aa-old"],
        "equal matches: the fresh one first"
    );

    let dir = tempfile::tempdir().unwrap();
    write_session(
        dir.path(),
        "zz-fresh",
        "2026-11-30T11:00:00.000Z",
        "kafka mentioned once among many other unrelated words about lunch plans and weather",
    );
    write_session(
        dir.path(),
        "aa-old",
        "2026-09-01T11:00:00.000Z",
        "kafka kafka kafka kafka kafka",
    );
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, dir.path(), false).unwrap();
    let hits = search(&store, "kafka", 10, &SearchFilters::default(), now).unwrap();
    assert_eq!(
        hits[0].session_id, "aa-old",
        "a clearly better match still wins"
    );
}

fn chrono_like_ms(iso: &str) -> i64 {
    // 2026-11-30T12:00:00Z, without pulling a date crate into the test.
    let days_from_civil = |y: i64, m: i64, d: i64| {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    };
    let n = |r: std::ops::Range<usize>| iso[r].parse::<i64>().unwrap();
    let days = days_from_civil(n(0..4), n(5..7), n(8..10));
    (days * 86_400 + n(11..13) * 3600 + n(14..16) * 60 + n(17..19)) * 1000
}

#[test]
fn parent_sessions_rank_above_their_subagents_at_equal_relevance() {
    let dir = tempfile::tempdir().unwrap();
    // Named so that without the weight the subagent would come first.
    write_session(
        dir.path(),
        "agent-a1",
        "2026-11-30T11:00:00.000Z",
        "decide on kafka partitions",
    );
    write_session(
        dir.path(),
        "zz-parent",
        "2026-11-30T11:00:00.000Z",
        "decide on kafka partitions",
    );
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, dir.path(), false).unwrap();
    let now = chrono_like_ms("2026-11-30T12:00:00Z");
    let hits = search(&store, "kafka", 10, &SearchFilters::default(), now).unwrap();
    assert_eq!(hits[0].session_id, "zz-parent");
}

#[test]
fn paths_filter_narrows_results_and_empty_matches_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let ts = "2026-11-30T11:00:00.000Z";
    write_session(dir.path(), "aaaa1111", ts, "zebra crossing decision");
    write_session(dir.path(), "bbbb2222", ts, "zebra crossing decision");
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, dir.path(), false).unwrap();
    let all = search(&store, "zebra", 10, &SearchFilters::default(), now_ms()).unwrap();
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|h| h.tier == "body" && h.score < 0.0));
    let a_path = dir
        .path()
        .join("-p")
        .join("aaaa1111.jsonl")
        .to_string_lossy()
        .into_owned();
    let only_a = SearchFilters {
        paths: Some(vec![a_path.clone()]),
        ..Default::default()
    };
    let hits = search(&store, "zebra", 10, &only_a, now_ms()).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].session_id, "aaaa1111");
    assert_eq!(hits[0].file_path, a_path, "hits name their exact file");
    let none = SearchFilters {
        paths: Some(Vec::new()),
        ..Default::default()
    };
    assert!(search(&store, "zebra", 10, &none, now_ms())
        .unwrap()
        .is_empty());
}

/// Whether any segment of the FTS table `table` holds `needle`'s bytes.
fn fts_holds(db: &std::path::Path, table: &str, needle: &str) -> bool {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row(
            &format!("SELECT count(*) > 0 FROM {table}_data WHERE instr(block, ?1) > 0"),
            [needle.as_bytes()],
            |r| r.get(0),
        )
        .unwrap()
}

/// A deleted session leaves nothing in the full-text segments, nor anywhere
/// in the database file: the delete's FTS `optimize` drops its tokens, and
/// `secure_delete` zeroes the freed space. A plain delete leaves the tokens
/// behind (the control), so the scan can see them.
#[test]
fn a_deleted_session_leaves_no_text_in_the_index() {
    const WORD: &str = "zq7quokka9";
    // Past any prefix the term shares with its neighbour in a leaf.
    const NEEDLE: &str = "q7quokka9";
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects").join("-w-p");
    std::fs::create_dir_all(&projects).unwrap();
    let write = |sid: &str| {
        let line = serde_json::json!({"type":"user","uuid":"u1","timestamp":"2026-11-20T10:00:00.000Z",
            "cwd":"/w/p","sessionId":sid,"message":{"role":"user","content":format!("plan the {WORD} rollout")}});
        let title = serde_json::json!({"type":"ai-title","sessionId":sid,"aiTitle":format!("{WORD} rollout")});
        let path = projects.join(format!("{sid}.jsonl"));
        std::fs::write(&path, format!("{line}\n{title}\n")).unwrap();
        path.to_string_lossy().into_owned()
    };
    let gone = write("aaaa0000-0000-4000-8000-000000000001");
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    index_all(&mut store, &dir.path().join("projects"), false).unwrap();
    assert!(fts_holds(&db, "messages_fts", NEEDLE), "indexed");
    assert!(fts_holds(&db, "sessions_fts", NEEDLE), "titled");

    assert!(store.delete_session_file(&gone).unwrap());
    assert!(!fts_holds(&db, "messages_fts", NEEDLE));
    assert!(!fts_holds(&db, "sessions_fts", NEEDLE));
    drop(store);
    let raw = rusqlite::Connection::open(&db).unwrap();
    raw.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    let bytes = std::fs::read(&db).unwrap();
    assert!(
        !bytes.windows(NEEDLE.len()).any(|w| w == NEEDLE.as_bytes()),
        "no copy left anywhere in the file"
    );

    // Control: a plain delete, without the optimize, leaves the tokens.
    write("aaaa0000-0000-4000-8000-000000000002");
    let mut store = Store::open(&db).unwrap();
    index_all(&mut store, &dir.path().join("projects"), false).unwrap();
    drop(store);
    raw.execute("DELETE FROM messages", []).unwrap();
    assert!(
        fts_holds(&db, "messages_fts", NEEDLE),
        "a plain FTS5 delete only marks"
    );
}

/// Claude Code deletes old transcripts: from then on the index holds the only
/// local copy, so a full run must not drop it.
#[test]
fn a_full_index_run_keeps_a_session_whose_transcript_was_deleted() {
    let (dir, projects) = temp_projects();
    let codex = dir.path().join("codex");
    let sources = Sources {
        claude: &projects,
        codex: &codex,
        opencode_db: None,
    };
    let mut store = Store::open_in_memory().unwrap();
    index_all_sources(&mut store, &sources, false, &mut |_, _| {}).unwrap();

    std::fs::remove_file(projects.join("-Users-dev-proj").join("basic_session.jsonl")).unwrap();
    index_all_sources(&mut store, &sources, false, &mut |_, _| {}).unwrap();

    assert_eq!(store.session_count().unwrap(), 1);
    assert_eq!(store.message_count().unwrap(), 7);
}

/// A full-text segment per message made a first index spend its time merging.
#[test]
fn a_session_goes_into_the_full_text_index_in_few_pieces() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("p");
    std::fs::create_dir_all(projects.join("-work")).unwrap();
    let lines: String = (0..1001)
        .map(|n| {
            said(
                &format!("u{n}"),
                "user",
                n % 60,
                &format!("question number{n}"),
            )
        })
        .collect();
    std::fs::write(projects.join("-work/s1.jsonl"), lines).unwrap();
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    index_all(&mut store, &projects, false).unwrap();
    assert!(finds(&store, "number0") && finds(&store, "number1000"));
    assert_eq!(store.message_count().unwrap(), 1001);
    store.fts_integrity_check().unwrap();

    let raw = rusqlite::Connection::open(&db).unwrap();
    let segments: i64 = raw
        .query_row(
            "SELECT count(DISTINCT segid) FROM messages_fts_idx",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(segments, 2, "one per thousand messages");
}

/// Cost on a 104k-message index (1000 sessions of 100 messages and two of
/// 2000, 30 words each from a 5000-word vocabulary): a re-index of one
/// session, a deletion (with its `optimize`) of 100 and of 2000 messages,
/// and the first `optimize` alone.
/// `cargo test -p wend-core --test index_golden delete_cost -- --ignored --nocapture`
#[test]
#[ignore]
fn delete_cost() {
    use std::time::Instant;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("index.db");
    drop(Store::open(&db).unwrap());
    let mut raw = rusqlite::Connection::open(&db).unwrap();
    raw.execute_batch("PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;")
        .unwrap();
    let mut seed: u64 = 7;
    let mut word = move || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        format!("w{}", (seed >> 33) % 5000)
    };
    let mut texts = |n: i64| -> Vec<String> {
        (0..n)
            .map(|_| (0..30).map(|_| word()).collect::<Vec<_>>().join(" "))
            .collect()
    };
    let insert = |tx: &rusqlite::Transaction, s: i64, texts: &[String]| {
        tx.execute(
            "INSERT INTO sessions(id, session_id, file_path, title) VALUES (?1, ?1, ?2, ?3)",
            rusqlite::params![s, format!("/p/{s}.jsonl"), texts[0]],
        )
        .unwrap();
        for (m, text) in texts.iter().enumerate() {
            tx.execute(
                "INSERT INTO messages(session_fk, line_no, role, text_for_fts) VALUES (?1, ?2, 'user', ?3)",
                rusqlite::params![s, m as i64 + 1, text],
            )
            .unwrap();
        }
    };
    let mut sessions: Vec<Vec<String>> = Vec::new();
    let tx = raw.transaction().unwrap();
    for s in 0..1002_i64 {
        sessions.push(texts(if s < 1000 { 100 } else { 2000 }));
        insert(&tx, s, &sessions[s as usize]);
    }
    tx.commit().unwrap();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    // As `replace_session`: delete the session, write it again.
    let replace: Vec<f64> = (0..20_i64)
        .map(|s| {
            let t = Instant::now();
            let tx = raw.transaction().unwrap();
            tx.execute("DELETE FROM sessions WHERE id=?1", [s]).unwrap();
            insert(&tx, s, &sessions[s as usize]);
            tx.commit().unwrap();
            ms(t)
        })
        .collect();
    let t = Instant::now();
    raw.execute_batch(
        "INSERT INTO messages_fts(messages_fts) VALUES('optimize');
         INSERT INTO sessions_fts(sessions_fts) VALUES('optimize');",
    )
    .unwrap();
    let first = ms(t);
    drop(raw);
    let mut store = Store::open(&db).unwrap();
    let mut delete = |s: i64| {
        let t = Instant::now();
        assert!(store.delete_session_file(&format!("/p/{s}.jsonl")).unwrap());
        ms(t)
    };
    let small: Vec<f64> = (100..109).map(&mut delete).collect();
    let big = delete(1000);
    println!(
        "re-index of one 100-message session, median of 20: {:.1} ms\n\
         deletion of one 100-message session, median of 9: {:.0} ms\n\
         deletion of one 2000-message session: {big:.0} ms\n\
         first optimize of the 104k-message index: {first:.0} ms; file {} MB",
        median(replace),
        median(small),
        std::fs::metadata(&db).unwrap().len() / 1_000_000
    );
}

/// The semantic half of `--semantic` reads chunk vectors through the same
/// session filters as keyword search.
#[test]
fn chunk_vectors_honour_the_session_filters() {
    let (_guard, projects) = temp_projects();
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, &projects, false).unwrap();
    let pk = store.sessions_without_chunks("prose").unwrap()[0];
    store
        .insert_session_chunks(pk, &["gradient clipping".to_string()])
        .unwrap();
    let ids: Vec<(i64, Vec<f32>)> = store
        .chunks_needing_vectors("m", None)
        .unwrap()
        .into_iter()
        .map(|(id, _)| (id, vec![1.0]))
        .collect();
    // Chunked, but an interrupted embedding never got to it.
    assert_eq!(store.sessions_needing_vectors_count("m").unwrap(), 1);
    store.store_chunk_vectors_batch("m", &ids).unwrap();
    assert_eq!(store.sessions_needing_vectors_count("m").unwrap(), 0);
    assert_eq!(store.sessions_needing_vectors_count("other").unwrap(), 1);

    let count = |f: SearchFilters| store.all_chunk_vectors("m", "prose", &f).unwrap().len();
    // The fixture session ran in /Users/dev/proj and ended 2026-06-10T11:00:05Z.
    let ended = 1_781_089_205_000_i64;
    assert_eq!(count(SearchFilters::default()), 1);
    let f = |project: &str, source: &str, since_ms: i64| SearchFilters {
        project: Some(project.into()),
        source: Some(source.into()),
        since_ms: Some(since_ms),
        ..Default::default()
    };
    assert_eq!(
        count(f("PROJ", "claude", ended - 1)),
        1,
        "every filter passes"
    );
    assert_eq!(
        count(f("elsewhere", "claude", ended - 1)),
        0,
        "another project"
    );
    assert_eq!(count(f("proj", "codex", ended - 1)), 0, "another source");
    assert_eq!(
        count(f("proj", "claude", ended + 1)),
        0,
        "ended before the cutoff"
    );
}

/// Index one Claude Code transcript made of these lines.
fn index_lines(store: &mut Store, lines: &[serde_json::Value]) {
    let dir = tempfile::tempdir().unwrap();
    let proj = dir.path().join("-w-proj");
    std::fs::create_dir_all(&proj).unwrap();
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(proj.join("s1.jsonl"), text).unwrap();
    index_all(store, dir.path(), false).unwrap();
}

fn typed(text: &str) -> serde_json::Value {
    serde_json::json!({"type":"user","message":{"role":"user","content":text}})
}

fn title_of(lines: &[serde_json::Value]) -> String {
    let mut store = Store::open_in_memory().unwrap();
    index_lines(&mut store, lines);
    store.find_sessions("s1", 1).unwrap()[0].title.clone()
}

/// A headless or short Claude Code session: a hook speaks first, and no
/// `ai-title` line is ever written.
#[test]
fn a_session_without_a_title_line_is_titled_by_its_first_typed_prompt() {
    let hook = serde_json::json!({"type":"attachment",
        "attachment":{"type":"hook_success","content":"You are running inside a wrapper."}});
    let skill = serde_json::json!({"type":"user","isMeta":true,
        "message":{"role":"user","content":[{"type":"text","text":"Base directory for this skill: /s"}]}});
    let command = typed("<command-name>/context</command-name>\n<command-args></command-args>");
    let blocks = serde_json::json!({"type":"user","message":{"role":"user","content":[
        {"type":"text","text":"[Image #1] List the teams,\n  then stop."}]}});
    let untitled = [
        hook,
        command,
        skill,
        typed("[Request interrupted by user]"),
        typed("[Image #1]"),
        blocks,
        typed("Second prompt"),
    ];
    assert_eq!(title_of(&untitled), "List the teams, then stop.");

    // A title Claude Code wrote still wins, wherever its line is.
    let mut titled = untitled.to_vec();
    titled.push(serde_json::json!({"type":"ai-title","aiTitle":"Team list"}));
    assert_eq!(title_of(&titled), "Team list");

    // Pasted text is the user's own message; its wrapper is not.
    let pasted =
        typed("<pasted_content id=\"a1\">\nerror: no such table\n</pasted_content id=\"a1\">");
    assert_eq!(title_of(&[pasted]), "error: no such table");

    // Naming the tag is not pasting.
    let named = typed("why is <pasted_content shown?");
    assert_eq!(title_of(&[named]), "why is <pasted_content shown?");

    // Nothing typed: no made-up title.
    assert_eq!(title_of(&untitled[..5]), "");
}

/// A title taken from the prompt is the prompt: search ranks it as a message,
/// never above other sessions as a title.
#[test]
fn a_title_taken_from_the_prompt_is_not_a_title_match() {
    let mut store = Store::open_in_memory().unwrap();
    index_lines(&mut store, &[typed("zebra crossing")]);
    let titles = |s: &Store| {
        s.search_titles_raw("zebra", 5, &SearchFilters::default())
            .unwrap()
            .len()
    };
    assert_eq!(titles(&store), 0);
    let hits = search(&store, "zebra", 5, &SearchFilters::default(), 0).unwrap();
    assert_eq!((hits.len(), hits[0].tier.as_str()), (1, "body"));

    let pk = store.find_sessions("s1", 1).unwrap()[0].pk;
    store.set_custom_title(pk, "zebra").unwrap();
    assert_eq!(titles(&store), 1);
}

#[test]
fn message_rows_say_which_text_nobody_typed() {
    let mut store = Store::open_in_memory().unwrap();
    index_lines(
        &mut store,
        &[
            serde_json::json!({"type":"attachment",
                "attachment":{"type":"skill_listing","content":"- commit"}}),
            typed("Fix the header"),
            typed("<pasted_content id=\"a1\">\nlog line\n</pasted_content id=\"a1\">"),
            serde_json::json!({"type":"user","isMeta":true,
                "message":{"role":"user","content":"Continue from where you left off."}}),
        ],
    );
    let pk = store.find_sessions("s1", 1).unwrap()[0].pk;
    let meta: Vec<bool> = store
        .session_messages(pk)
        .unwrap()
        .iter()
        .map(|m| m.is_meta)
        .collect();
    assert_eq!(meta, [true, false, false, true]);
}

/// A Claude Code line of the session in the tests below.
fn said(uuid: &str, role: &str, min: u32, text: &str) -> String {
    format!(
        "{}\n",
        serde_json::json!({
            "type": role, "uuid": uuid, "sessionId": "s1", "cwd": "/work/shop",
            "timestamp": format!("2026-10-02T09:{min:02}:00.000Z"),
            "message": { "role": role, "content": text },
        })
    )
}

/// The texts of the only session, in the order `show` prints them.
fn texts(store: &Store) -> Vec<String> {
    let found = store.find_sessions("", 5).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    store
        .session_messages(found[0].pk)
        .unwrap()
        .iter()
        .map(|m| {
            let blocks: Vec<wend_core::model::Block> =
                serde_json::from_str(&m.content_json).unwrap();
            wend_core::why::text_of(&blocks)
        })
        .collect()
}

fn finds(store: &Store, word: &str) -> bool {
    !search(store, word, 10, &SearchFilters::default(), now_ms())
        .unwrap()
        .is_empty()
}

#[test]
fn a_transcript_that_shrinks_keeps_what_was_read() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("-work-shop/s1.jsonl");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let one = said("u1", "user", 1, "the refund webhook fires twice");
    let two = said("a1", "assistant", 2, "the idempotency key is missing");
    let three = said("u2", "user", 3, "add a unique index");
    let mut store = Store::open_in_memory().unwrap();
    let whole = [
        "the refund webhook fires twice",
        "the idempotency key is missing",
        "add a unique index",
    ];
    for left in [
        String::new(),
        one.clone(),
        format!("{one}{}", &two[..40]),
        two.clone(),
    ] {
        for incremental in [true, false] {
            std::fs::write(&file, format!("{one}{two}{three}")).unwrap();
            index_all(&mut store, dir.path(), false).unwrap();
            assert_eq!(texts(&store), whole);
            std::fs::write(&file, &left).unwrap();
            index_all(&mut store, dir.path(), incremental).unwrap();
            assert_eq!(texts(&store), whole, "left: {left}");
        }
    }
    assert!(finds(&store, "idempotency"));
    let title = |store: &Store| store.find_sessions("s1", 1).unwrap()[0].title.clone();
    assert_eq!(title(&store), whole[0]);

    // Written on: the new lines join what was kept, on every later run.
    let four = said("u3", "user", 9, "now the invoices");
    std::fs::write(&file, &four).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    let five = said("a3", "assistant", 10, "the invoices are numbered");
    std::fs::write(&file, format!("{four}{five}")).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    let all = [
        &whole[..],
        &["now the invoices", "the invoices are numbered"],
    ]
    .concat();
    assert_eq!(texts(&store), all);
    assert!(finds(&store, "invoices") && finds(&store, "refund"));
    assert_eq!(title(&store), whole[0]);

    // A title among the lines that are left may be older than the known one.
    let named = |t: &str| format!("{{\"type\":\"ai-title\",\"aiTitle\":\"{t}\"}}\n");
    let (old, new) = (named("Refunds"), named("Refunds and invoices"));
    std::fs::write(&file, format!("{one}{old}{two}{new}")).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    assert_eq!(title(&store), "Refunds and invoices");
    std::fs::write(&file, format!("{one}{old}")).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    assert_eq!(title(&store), "Refunds and invoices");
    let six = said("u4", "user", 20, "and the receipts");
    std::fs::write(&file, format!("{six}{}", named("Receipts"))).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    assert_eq!(title(&store), "Receipts");
    store.fts_integrity_check().unwrap();
    assert_eq!(store.foreign_key_violations().unwrap(), 0);
}

/// What came before the cut stays true of the session, not only its words.
#[test]
fn a_cut_transcript_keeps_its_start_folder_name_and_links() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("-work-shop/s1.jsonl");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    let named = |t: &str| format!("{{\"type\":\"custom-title\",\"customTitle\":\"{t}\"}}\n");
    let links = "{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"uuid\":\"b1\",\
         \"compactMetadata\":{\"trigger\":\"auto\"}}\n\
         {\"type\":\"worktree-state\",\"worktreeSession\":{\"worktreeName\":\"exp\"}}\n";
    let one = said("u1", "user", 1, "the refund webhook fires twice");
    // The agent went into another folder later.
    let two = said("u2", "user", 2, "now the page").replace("/work/shop", "/work/web");
    let (old, new) = (named("Refunds"), named("Refunds and page"));
    std::fs::write(&file, format!("{one}{links}{old}{two}{new}")).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    let facts = || -> (i64, String, String, i64, i64) {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row(
                "SELECT first_ts, project_path, title,
                        (SELECT count(*) FROM boundaries WHERE session_fk=s.id),
                        (SELECT count(*) FROM worktrees WHERE session_fk=s.id)
                 FROM sessions s",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap()
    };
    let before = facts();
    assert_eq!(before.1, "/work/shop");
    assert_eq!(before.2, "Refunds and page");
    assert_eq!((before.3, before.4), (1, 1));
    std::fs::write(&file, format!("{old}{two}")).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    assert_eq!(facts(), before);
}

/// The next parser reads every file again: it must not drop what only the index
/// still has.
#[test]
fn kept_messages_outlive_a_parser_update() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("-work-shop/s1.jsonl");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let db = dir.path().join("index.db");
    let mut store = Store::open(&db).unwrap();
    std::fs::write(&file, said("u1", "user", 1, "the refund webhook")).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    std::fs::write(&file, "").unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("UPDATE session_files SET parser_version=1", [])
        .unwrap();
    index_all(&mut store, dir.path(), false).unwrap();
    assert_eq!(texts(&store), ["the refund webhook"]);
}

#[test]
fn a_transcript_that_grows_or_is_edited_in_place_is_read_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("-work-shop/s1.jsonl");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let one = said("u1", "user", 1, "the token is hunter2secret");
    let mut store = Store::open_in_memory().unwrap();
    std::fs::write(&file, &one).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    let two = said("a1", "assistant", 2, "noted");
    std::fs::write(&file, format!("{one}{two}")).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    assert_eq!(texts(&store), ["the token is hunter2secret", "noted"]);
    // A secret taken out of its line leaves the index too.
    let clean = said("u1", "user", 1, "the token is x");
    std::fs::write(&file, format!("{clean}{two}")).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    assert_eq!(texts(&store), ["the token is x", "noted"]);
    assert!(!finds(&store, "hunter2secret"));
}

#[test]
fn a_codex_rollout_that_shrinks_keeps_what_was_read() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir
        .path()
        .join("rollout-2026-10-02T09-00-00-01a207e2-6533-7582-b3be-0b5d71362256.jsonl");
    let meta = "{\"timestamp\":\"2026-10-02T09:00:00.000Z\",\"type\":\"session_meta\",\"payload\":{\"session_id\":\"s1\",\"cwd\":\"/work/shop\"}}\n";
    let line = |min: u32, role: &str, text: &str| {
        // No id, as some versions of Codex write it.
        format!(
            "{}\n",
            serde_json::json!({
                "timestamp": format!("2026-10-02T09:{min:02}:00.000Z"), "type": "event_msg",
                "payload": { "type": "item_completed", "item": {
                    "type": role, "content": [{ "type": "text", "text": text }] } },
            })
        )
    };
    let (one, two) = (
        line(1, "UserMessage", "compare the queues"),
        line(2, "AgentMessage", "postgres is enough"),
    );
    let mut store = Store::open_in_memory().unwrap();
    std::fs::write(&file, format!("{meta}{one}{two}")).unwrap();
    index_codex(&mut store, dir.path(), true).unwrap();
    assert_eq!(texts(&store), ["compare the queues", "postgres is enough"]);
    std::fs::write(&file, "").unwrap();
    index_codex(&mut store, dir.path(), true).unwrap();
    assert_eq!(texts(&store), ["compare the queues", "postgres is enough"]);
    let s = &store.find_sessions("", 5).unwrap()[0];
    assert_eq!(
        (s.session_id.as_str(), s.title.as_str()),
        ("s1", "compare the queues")
    );
    std::fs::write(&file, line(5, "UserMessage", "and redis")).unwrap();
    index_codex(&mut store, dir.path(), true).unwrap();
    assert_eq!(
        texts(&store),
        ["compare the queues", "postgres is enough", "and redis"]
    );
}

/// Codex first writes what was said as plain items, then as finished ones, and
/// the parser takes those instead: nothing was lost.
#[test]
fn a_codex_rollout_that_gets_its_finished_items_has_no_message_twice() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rollout-x.jsonl");
    let first = "{\"timestamp\":\"2026-10-02T09:00:01.000Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"compare the queues\"}]}}\n";
    let done = "{\"timestamp\":\"2026-10-02T09:00:02.000Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"UserMessage\",\"id\":\"i1\",\"content\":[{\"type\":\"text\",\"text\":\"compare the queues\"}]}}}\n";
    let mut store = Store::open_in_memory().unwrap();
    std::fs::write(&file, first).unwrap();
    index_codex(&mut store, dir.path(), true).unwrap();
    assert_eq!(texts(&store), ["compare the queues"]);
    std::fs::write(&file, format!("{first}{done}")).unwrap();
    index_codex(&mut store, dir.path(), true).unwrap();
    assert_eq!(texts(&store), ["compare the queues"]);
}

#[test]
fn a_codex_rollout_written_anew_or_edited_keeps_each_message_once() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rollout-x.jsonl");
    let line = |sec: u32, text: &str| {
        format!(
            "{}\n",
            serde_json::json!({
                "timestamp": format!("2026-10-02T09:00:{sec:02}.000Z"), "type": "response_item",
                "payload": { "type": "message", "role": "user",
                    "content": [{ "type": "input_text", "text": text }] },
            })
        )
    };
    let mut store = Store::open_in_memory().unwrap();
    let index = |store: &mut Store, text: String| {
        std::fs::write(&file, text).unwrap();
        index_codex(store, dir.path(), true).unwrap();
    };
    let two = line(2, "postgres is enough");
    index(
        &mut store,
        format!("{}{two}", line(1, "the token is hunter2secret")),
    );
    // No id on the line: shorter words in it are still the same message.
    index(&mut store, format!("{}{two}", line(1, "the token is x")));
    assert_eq!(texts(&store), ["the token is x", "postgres is enough"]);
    assert!(!finds(&store, "hunter2secret"));

    // Emptied and, before wend looks again, longer than it was.
    let long = "and redis ".repeat(60);
    index(&mut store, line(9, &long));
    assert_eq!(
        texts(&store),
        ["the token is x", "postgres is enough", long.trim()]
    );
    assert_eq!(
        store.find_sessions("", 1).unwrap()[0].title,
        "the token is x"
    );
}

/// Also in a session with kept messages: the title is made of the same words.
#[test]
fn an_edited_first_prompt_leaves_the_title_of_a_cut_session() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("-work-shop/s1.jsonl");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let two = said("a1", "assistant", 2, "noted");
    let mut store = Store::open_in_memory().unwrap();
    let first = said("u1", "user", 1, "the token is hunter2secret");
    std::fs::write(&file, format!("{first}{two}")).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    std::fs::write(&file, said("u1", "user", 1, "the token is x")).unwrap();
    index_all(&mut store, dir.path(), true).unwrap();
    assert_eq!(texts(&store), ["the token is x", "noted"]);
    assert_eq!(
        store.find_sessions("s1", 1).unwrap()[0].title,
        "the token is x"
    );
    assert!(!finds(&store, "hunter2secret"));
}

/// Time, flag and text of a made-up message.
type Typed = (String, &'static str, String);

/// An index over made-up Claude sessions.
fn index_of(sessions: &[(&str, Vec<Typed>)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("-w-p");
    std::fs::create_dir_all(&project).unwrap();
    for (id, messages) in sessions {
        let mut text = String::new();
        for (i, (ts, flag, body)) in messages.iter().enumerate() {
            let mut v = serde_json::json!({"type":"user","uuid":format!("{id}{i}"),"cwd":"/w/p",
                "timestamp":ts,"message":{"role":"user","content":body}});
            if !flag.is_empty() {
                v[*flag] = true.into();
            }
            text += &format!("{v}\n");
        }
        std::fs::write(project.join(format!("{id}.jsonl")), text).unwrap();
    }
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, dir.path(), false).unwrap();
    (dir, store)
}

fn at(hour: usize, second: usize) -> String {
    format!(
        "2026-12-01T{hour:02}:{:02}:{:02}Z",
        second / 60,
        second % 60
    )
}

#[test]
fn one_talkative_session_does_not_hide_the_others() {
    let loud = (0..500)
        .map(|i| (at(9, i), "", "webhook webhook webhook".to_string()))
        .collect();
    let long = || {
        vec![(
            at(8, 0),
            "",
            format!("webhook {}", "other words here ".repeat(60)),
        )]
    };
    let (_dir, store) = index_of(&[("loud", loud), ("a", long()), ("b", long()), ("c", long())]);
    let hits = search(&store, "webhook", 20, &SearchFilters::default(), now_ms()).unwrap();
    assert_eq!(hits.len(), 4);
    // No room is set aside for a limit nobody can reach.
    let all = search(
        &store,
        "webhook",
        usize::MAX,
        &SearchFilters::default(),
        now_ms(),
    )
    .unwrap();
    assert_eq!(all.len(), 4);
}

#[test]
fn the_opening_is_what_was_typed_first() {
    let (_dir, store) = index_of(&[(
        "s",
        vec![
            (
                at(9, 0),
                "isMeta",
                "Please analyze this codebase and write it down".into(),
            ),
            (at(9, 0), "", "[Request interrupted by user]".into()),
            (at(9, 0), "", "[image: a.png]".into()),
            (at(9, 0), "", "Stop hook feedback: run the tests".into()),
            (at(9, 1), "", "[Image #1] fix the login bug".into()),
            (
                at(9, 2),
                "",
                "no, revert everything you just changed".into(),
            ),
        ],
    )]);
    let pk = store.find_sessions("s", 1).unwrap()[0].pk;
    assert_eq!(
        store.first_spoken_message(pk).unwrap().as_deref(),
        Some("[Image #1] fix the login bug")
    );
}

#[test]
fn the_tail_is_by_the_time_of_the_message() {
    let (_dir, store) = index_of(&[
        (
            "x",
            vec![
                (at(9, 0), "", "opened early".into()),
                (at(23, 0), "", "typed just now".into()),
            ],
        ),
        ("y", vec![(at(10, 0), "", "opened later".into())]),
    ]);
    let tail = |n| -> Vec<String> {
        let rows = store
            .list_prose_messages("user", Some(n), None, true)
            .unwrap();
        rows.into_iter().map(|m| m.text).collect()
    };
    assert_eq!(tail(1), ["typed just now"]);
    assert_eq!(tail(2), ["opened later", "typed just now"]);
}

/// Tool results and program text are stored in the user turn too. One rule says
/// what the person typed, for a search of their words, the dump and the chunks.
#[test]
fn the_users_side_is_only_what_the_person_typed() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("-w-p");
    std::fs::create_dir_all(&project).unwrap();
    let user = |content: serde_json::Value, flag: &str| {
        let mut v = json!({"type":"user","cwd":"/w/p","timestamp":"2026-12-01T10:00:00Z",
            "message":{"role":"user","content":content}});
        v[flag] = true.into();
        v
    };
    let typed = |content: serde_json::Value| user(content, "-");
    let image =
        json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"AA=="}});
    let text = |t: &str| json!({"type":"text","text":t});
    let lines = [
        typed(json!("plain alpha")),
        typed(json!([text("[Image #1] bravo"), image])),
        typed(json!([image, text("charlie")])),
        typed(json!(
            "<pasted_content id=\"1\">\n[log] delta\n</pasted_content id=\"1\">"
        )),
        typed(json!("/srv/app/echo is broken")),
        json!({"type":"attachment","cwd":"/w/p","attachment":{"type":"queued_command",
            "commandMode":"prompt","origin":{"kind":"human"},"prompt":"foxtrot"}}),
        typed(json!([{"type":"tool_result","tool_use_id":"t1","content":"zulu"}])),
        user(
            json!([text("Base directory for this skill: /s\nzulu")]),
            "isMeta",
        ),
        user(json!("A summary: zulu"), "isCompactSummary"),
        typed(json!("Stop hook feedback:\nzulu")),
        user(json!("the prompt of a subagent: zulu"), "isSidechain"),
        typed(json!("[Request interrupted by user] zulu")),
        typed(json!("/clear zulu")),
        typed(json!("<task-notification>zulu</task-notification>")),
    ];
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(project.join("s1.jsonl"), body).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    index_all(&mut store, dir.path(), false).unwrap();

    let found = |word: &str, role: Option<&str>| {
        let filters = SearchFilters {
            role: role.map(String::from),
            ..Default::default()
        };
        !search(&store, word, 5, &filters, now_ms())
            .unwrap()
            .is_empty()
    };
    let live = |word: &str, role: Option<&str>| {
        let filters = SearchFilters {
            role: role.map(String::from),
            ..Default::default()
        };
        let none = dir.path().join("none");
        let sources = Sources {
            claude: dir.path(),
            codex: &none,
            opencode_db: None,
        };
        !wend_core::live::search_live(&sources, word, 5, &filters)
            .unwrap()
            .is_empty()
    };
    let words = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot"];
    for word in words {
        assert!(found(word, Some("user")), "{word}");
        assert!(live(word, Some("user")), "live {word}");
    }
    assert!(found("zulu", None) && live("zulu", None));
    assert!(!found("zulu", Some("user")));
    assert!(!live("zulu", Some("user")));

    let dump: Vec<String> = store
        .list_prose_messages("user", None, None, false)
        .unwrap()
        .into_iter()
        .map(|m| m.text)
        .collect();
    assert_eq!(dump.len(), words.len(), "{dump:?}");
    let pk = store.sessions_without_chunks("prose").unwrap()[0];
    assert_eq!(store.semantic_messages(pk).unwrap(), dump);
    let rows = store.session_turn_rows(pk).unwrap();
    assert_eq!(rows.iter().filter(|r| r.is_meta).count(), 2);
}

/// The other sources store a typed message the same way, so the filter finds it.
#[test]
fn a_typed_codex_message_is_found_as_the_users() {
    let dir = tempfile::tempdir().unwrap();
    let day = dir.path().join("2026/12/01");
    std::fs::create_dir_all(&day).unwrap();
    let say = |text: &str| {
        serde_json::json!({"type":"event_msg","timestamp":"2026-12-01T10:00:00Z",
            "payload":{"type":"item_completed","item":{"type":"UserMessage","id":text,
            "content":[{"type":"text","text":text}]}}})
    };
    let meta =
        serde_json::json!({"type":"session_meta","payload":{"session_id":"c1","cwd":"/w/p"}});
    let body = format!(
        "{meta}\n{}\n{}\n",
        say("alpha from codex"),
        say("# AGENTS.md instructions for /w/p\nzulu")
    );
    std::fs::write(day.join("rollout-2026-12-01T10-00-00-c1.jsonl"), body).unwrap();
    let mut store = Store::open_in_memory().unwrap();
    index_codex(&mut store, dir.path(), false).unwrap();

    let found = |word: &str| {
        let filters = SearchFilters {
            role: Some("user".into()),
            ..Default::default()
        };
        !search(&store, word, 5, &filters, now_ms())
            .unwrap()
            .is_empty()
    };
    assert!(found("alpha"));
    assert!(!found("zulu"));
}
