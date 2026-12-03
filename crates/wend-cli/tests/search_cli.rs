//! `wend search --semantic` through the real binary on a scratch index: the
//! filters apply. In a build without embeddings it searches by keyword.
#![cfg(not(any(feature = "semantic", feature = "azure")))]

use std::path::Path;
use std::process::{Command, Stdio};

fn wend(home: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_wend"))
        .args(args)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("WEND_CREDENTIALS", home.join("credentials.json"))
        .env("WEND_PROJECTS", home.join("projects"))
        .env("WEND_CODEX_SESSIONS", home.join("codex"))
        .env("WEND_DB", home.join("index.db"))
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        .env_remove("WEND_TOKEN")
        .env_remove("WEND_SERVER")
        .output()
        .unwrap();
    assert!(out.status.success(), "wend {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn semantic_search_without_embeddings_applies_every_filter() {
    let home = tempfile::tempdir().unwrap();
    let proj = home.path().join("projects/-Users-dev-proj");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::create_dir_all(home.path().join("codex")).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/basic_session.jsonl"),
        proj.join("basic_session.jsonl"),
    )
    .unwrap();
    wend(home.path(), &["index"]);

    let hits = |extra: &[&str]| -> usize {
        let mut args = vec!["search", "gradient", "--semantic", "--json"];
        args.extend_from_slice(extra);
        let out = wend(home.path(), &args);
        serde_json::from_str::<Vec<serde_json::Value>>(&out)
            .unwrap()
            .len()
    };
    assert!(hits(&[]) > 0, "the fixture matches");
    assert!(
        hits(&[
            "--project",
            "proj",
            "--source",
            "claude",
            "--since",
            "36500"
        ]) > 0
    );
    assert_eq!(hits(&["--project", "elsewhere"]), 0, "another project");
    assert_eq!(hits(&["--source", "codex"]), 0, "another source");
    assert_eq!(hits(&["--since", "1"]), 0, "the fixture ended 2026-06-10");
}
