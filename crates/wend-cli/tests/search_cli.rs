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

/// An index that 0.7.1 wrote lacks the text of messages typed while the agent
/// worked. The next command that reads it puts them in.
#[test]
fn a_message_typed_mid_turn_shows_in_an_older_index_too() {
    let home = tempfile::tempdir().unwrap();
    let proj = home.path().join("projects/-w-p");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::create_dir_all(home.path().join("codex")).unwrap();
    let lines = [
        r#"{"type":"user","uuid":"u1","timestamp":"2026-12-01T10:00:00Z","message":{"role":"user","content":"make the queue keep order"}}"#,
        r#"{"type":"assistant","uuid":"a1","timestamp":"2026-12-01T10:00:01Z","message":{"role":"assistant","content":[{"type":"text","text":"Looking at the broker."}]}}"#,
        r#"{"type":"attachment","uuid":"q1","timestamp":"2026-12-01T10:00:02Z","attachment":{"type":"queued_command","commandMode":"prompt","origin":{"kind":"human"},"prompt":"mind the zebrafinch topic"}}"#,
        r#"{"type":"assistant","uuid":"a2","timestamp":"2026-12-01T10:00:03Z","message":{"role":"assistant","content":[{"type":"text","text":"Order is kept per key."}]}}"#,
    ];
    std::fs::write(proj.join("s1.jsonl"), lines.join("\n") + "\n").unwrap();
    wend(home.path(), &["index"]);
    rusqlite::Connection::open(home.path().join("index.db"))
        .unwrap()
        .execute_batch(
            "UPDATE messages SET type='attachment', role=NULL, subtype=NULL, is_meta=1,
                    content_json='[]', text_for_fts='' WHERE subtype='queued_command';
             UPDATE session_files SET parser_version=3;",
        )
        .unwrap();

    let found = wend(home.path(), &["search", "zebrafinch", "--json"]);
    assert!(found.contains("s1"), "{found}");
    let shown = wend(home.path(), &["show", "s1"]);
    let at = |text: &str| {
        shown
            .find(text)
            .unwrap_or_else(|| panic!("{text}: {shown}"))
    };
    assert!(shown.starts_with("# make the queue keep order"), "{shown}");
    assert!(at("Looking at the broker") < at("mind the zebrafinch topic"));
    assert!(at("mind the zebrafinch topic") < at("Order is kept per key"));
}

/// Why there is no recap differs: no compaction yet, or a summary in a form
/// that is not known. Each says so.
#[test]
fn a_recap_without_sections_says_why() {
    let home = tempfile::tempdir().unwrap();
    let proj = home.path().join("projects/-w-p");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::create_dir_all(home.path().join("codex")).unwrap();
    let typed = r#"{"type":"user","uuid":"u1","timestamp":"2026-12-01T10:00:00Z","message":{"role":"user","content":"make the queue keep order"}}"#;
    let summary = |text: &str| {
        serde_json::json!({"type":"user","uuid":"c1","timestamp":"2026-12-01T11:00:00Z",
            "isCompactSummary":true,"message":{"role":"user","content":text}})
        .to_string()
    };
    let known = "Summary:\n1. **Primary Request and Intent:**\n   Keep the order.\n";
    for (id, lines) in [
        ("plain", vec![typed.to_string()]),
        (
            "other",
            vec![typed.to_string(), summary("we spoke of queues")],
        ),
        ("usual", vec![typed.to_string(), summary(known)]),
    ] {
        std::fs::write(proj.join(format!("{id}.jsonl")), lines.join("\n") + "\n").unwrap();
    }
    wend(home.path(), &["index"]);
    let recap = |id: &str| wend(home.path(), &["recap", id]);
    assert!(recap("plain").contains("was never compacted"));
    assert!(recap("other").contains("this session was compacted, but"));
    let usual = recap("usual");
    assert!(
        usual.contains("Keep the order.") && !usual.contains("compacted, but"),
        "{usual}"
    );
}
