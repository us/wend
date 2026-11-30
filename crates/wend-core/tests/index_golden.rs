//! Integration test: index the fixture corpus into a temp DB and assert counts,
//! idempotency (no duplicates on re-index), and that keyword search works.
//! Hermetic — uses a tempdir, never `~/.claude`.

use std::path::PathBuf;
use wend_core::index::{index_all, index_all_sources, Sources};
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

    // Mutate: replace the file with a tiny 2-message session.
    std::fs::write(
        &file,
        "{\"type\":\"user\",\"uuid\":\"x1\",\"parentUuid\":null,\"message\":{\"role\":\"user\",\"content\":\"totally different topic\"}}\n\
         {\"type\":\"assistant\",\"uuid\":\"x2\",\"parentUuid\":\"x1\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"ok\"}]}}\n",
    )
    .unwrap();
    index_all(&mut store, &projects, false).unwrap();

    assert_eq!(store.session_count().unwrap(), 1);
    assert_eq!(store.message_count().unwrap(), 2, "old messages gone");
    // Old content no longer searchable → no orphan FTS rows.
    assert!(
        search(&store, "gradient", 10, &SearchFilters::default(), now_ms())
            .unwrap()
            .is_empty()
    );
    assert!(!search(
        &store,
        "different topic",
        10,
        &SearchFilters::default(),
        now_ms()
    )
    .unwrap()
    .is_empty());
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
    let stats = index_all_sources(&mut store, &sources, false).unwrap();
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
    let second = index_all_sources(&mut store, &sources, true).unwrap();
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
    index_all_sources(&mut store, &sources, false).unwrap();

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
