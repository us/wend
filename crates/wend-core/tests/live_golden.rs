//! Integration test: live search scans the raw fixture files with no index.
//! Hermetic: uses a tempdir, never `~/.claude`.

use std::path::PathBuf;
use wend_core::index::Sources;
use wend_core::live::search_live;
use wend_core::search::SearchFilters;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

/// Temp dirs shaped like the real sources: `projects/<encoded>/<session>.jsonl`
/// plus an empty codex dir, no opencode db.
fn temp_sources() -> (tempfile::TempDir, PathBuf, PathBuf) {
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
    (dir, projects, codex)
}

fn sources<'a>(projects: &'a std::path::Path, codex: &'a std::path::Path) -> Sources<'a> {
    Sources {
        claude: projects,
        codex,
        opencode_db: None,
    }
}

#[test]
fn live_search_finds_fixture_term_with_no_index() {
    let (_guard, projects, codex) = temp_sources();
    let hits = search_live(
        &sources(&projects, &codex),
        "gradient",
        10,
        &SearchFilters::default(),
    )
    .unwrap();
    assert_eq!(hits.len(), 1, "one session matches");
    assert_eq!(hits[0].session_id, "basic_session");
    assert_eq!(hits[0].source, "claude");
    assert!(!hits[0].snippet.is_empty());
}

#[test]
fn live_search_role_filter_restricts_to_one_side() {
    let (_guard, projects, codex) = temp_sources();
    // "in place" is only in the assistant reply (the tool_result line and
    // the user lines don't contain it).
    let asst = search_live(
        &sources(&projects, &codex),
        "in place",
        10,
        &SearchFilters {
            role: Some("assistant".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(asst.len(), 1);
    assert_eq!(asst[0].role, "assistant");

    let user = search_live(
        &sources(&projects, &codex),
        "in place",
        10,
        &SearchFilters {
            role: Some("user".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(user.is_empty(), "no user message mentions it");
}

#[test]
fn live_search_empty_query_and_source_filter() {
    let (_guard, projects, codex) = temp_sources();
    let empty = search_live(
        &sources(&projects, &codex),
        "   ",
        10,
        &SearchFilters::default(),
    )
    .unwrap();
    assert!(empty.is_empty());

    let codex_only = search_live(
        &sources(&projects, &codex),
        "gradient",
        10,
        &SearchFilters {
            source: Some("codex".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(codex_only.is_empty(), "no codex files in the temp dir");

    let claude_only = search_live(
        &sources(&projects, &codex),
        "gradient",
        10,
        &SearchFilters {
            source: Some("claude".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(claude_only.len(), 1);
}

#[test]
fn live_search_applies_project_and_since() {
    let (_guard, projects, codex) = temp_sources();
    let run =
        |f: SearchFilters| search_live(&sources(&projects, &codex), "gradient", 10, &f).unwrap();
    // The fixture session ran in /Users/dev/proj and ended on 2026-06-10.
    let ended = 1_781_089_205_000_i64; // 2026-06-10T11:00:05Z, the last message
    let project = |p: &str| SearchFilters {
        project: Some(p.into()),
        ..Default::default()
    };
    let since = |ms: i64| SearchFilters {
        since_ms: Some(ms),
        ..Default::default()
    };

    assert_eq!(run(project("PROJ")).len(), 1, "case-insensitive substring");
    assert_eq!(
        run(project("dev/proj")).len(),
        1,
        "matches the project path"
    );
    assert!(run(project("elsewhere")).is_empty(), "another project");
    assert_eq!(
        run(since(ended - 86_400_000)).len(),
        1,
        "ended after the cutoff"
    );
    assert!(
        run(since(ended + 86_400_000)).is_empty(),
        "ended before the cutoff"
    );
}
