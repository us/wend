//! Subagent transcripts indexed on request stay part of their parent session,
//! through the real binary, on scratch folders only.

use std::path::Path;
use std::process::{Command, Output, Stdio};

const PARENT: &str = "5b0c2f7e-1111-4222-8333-444455556666";

fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wend"))
        .args(args)
        .current_dir(home)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("CODEX_HOME", home.join("codex-home"))
        .env("WEND_CREDENTIALS", home.join("credentials.json"))
        .env("WEND_PROJECTS", home.join("projects"))
        .env("WEND_CODEX_SESSIONS", home.join("codex"))
        .env("WEND_DB", home.join("index.db"))
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        .env_remove("WEND_TOKEN")
        .env_remove("WEND_SERVER")
        .output()
        .unwrap()
}

fn wend(home: &Path, args: &[&str]) -> String {
    let out = run(home, args);
    assert!(out.status.success(), "wend {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn line(session: &str, text: &str, time: &str) -> String {
    format!(
        r#"{{"type":"user","sessionId":"{session}","cwd":"/w/app","timestamp":"{time}","message":{{"role":"user","content":"{text}"}}}}"#
    ) + "\n"
}

#[test]
fn indexed_subagents_stay_part_of_their_parent() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let project = home.join("projects/-w-app");
    let agents = project.join(PARENT).join("subagents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        project.join(format!("{PARENT}.jsonl")),
        line(PARENT, "fix the ledger export", "2026-12-01T10:00:00Z"),
    )
    .unwrap();
    std::fs::write(
        agents.join("agent-a1.jsonl"),
        line(PARENT, "look for the quetzal", "2026-12-01T10:05:00Z"),
    )
    .unwrap();

    wend(home, &["index"]);
    let start = wend(home, &[]);
    let tree = wend(home, &["tree"]);
    assert!(start.contains("1 session on this machine"), "{start}");

    let said = wend(home, &["index", "--include-subagents"]);
    assert!(said.contains("2 in all, 1 of them subagents"), "{said}");
    assert_eq!(wend(home, &[]), start);
    assert_eq!(wend(home, &["tree"]), tree);
    let doctor = wend(home, &["doctor"]);
    assert!(
        doctor.contains("1 (claude 1), and 1 subagent\n"),
        "{doctor}"
    );

    let hit = wend(home, &["search", "quetzal"]);
    assert!(hit.contains("agent-a1, a subagent of 5b0c2f7e"), "{hit}");

    let none = wend(home, &["search", "albatross"]);
    assert!(none.contains("in 1 session"), "{none}");

    let out = run(home, &["resume", "agent-a1"]);
    assert!(!out.status.success());
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains("wend resume 5b0c2f7e"), "{said}");
}
