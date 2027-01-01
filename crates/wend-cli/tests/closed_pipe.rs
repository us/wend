//! Output cut off by `head`, through the real binary on scratch folders.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};

const ID: &str = "5b0c2f7e-1111-4222-8333-444455556666";

#[test]
fn a_closed_pipe_ends_wend_quietly() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("projects/-w-shop");
    std::fs::create_dir_all(&dir).unwrap();
    // Every command below prints more than a pipe holds (64 KiB).
    let line = |id: &str, n: usize| {
        let text = format!("kafka {n} {}", "word ".repeat(400));
        let v = serde_json::json!({"type":"user","uuid":format!("{id}-{n}"),"sessionId":id,
            "timestamp":"2026-12-27T10:00:00.000Z","message":{"role":"user","content":text}});
        format!("{v}\n")
    };
    let long: String = (0..200).map(|n| line(ID, n)).collect();
    std::fs::write(dir.join(format!("{ID}.jsonl")), long).unwrap();
    for n in 0..400 {
        let id = format!("{n:08x}-1111-4222-8333-444455556666");
        std::fs::write(dir.join(format!("{id}.jsonl")), line(&id, n)).unwrap();
    }
    let wend = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_wend"));
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("HOME", home.path())
            .env("CODEX_HOME", home.path().join("codex-home"))
            .env("WEND_CREDENTIALS", home.path().join("credentials.json"))
            .env("WEND_PROJECTS", home.path().join("projects"))
            .env("WEND_CODEX_SESSIONS", home.path().join("codex"))
            .env("WEND_DB", home.path().join("index.db"))
            .env("WEND_OPENCODE_DB", home.path().join("none.db"))
            .env_remove("WEND_TOKEN")
            .env_remove("WEND_SERVER");
        cmd
    };
    assert!(wend(&["index"]).output().unwrap().status.success());
    for args in [
        &["messages"][..],
        &["show", ID],
        &["search", "kafka", "--limit", "400"],
    ] {
        let all = wend(args).output().unwrap();
        let size = all.stdout.len();
        assert!(size > 80_000, "{args:?} prints only {size} bytes");

        let mut child = wend(args).spawn().unwrap();
        let mut first = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut first)
            .unwrap();
        let mut said = String::new();
        let mut stderr = child.stderr.take().unwrap();
        stderr.read_to_string(&mut said).unwrap();
        child.wait().unwrap();
        assert!(!first.is_empty(), "{args:?}");
        assert_eq!(said, "", "{args:?}");
    }
}
