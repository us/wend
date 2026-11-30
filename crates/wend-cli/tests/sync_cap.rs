//! Transcripts too large for the cloud and sessions it could not index,
//! through the real binary and a fake server.

mod common;

use common::fake_server;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn sync(home: &Path, server: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wend"))
        .args(["sync", "--yes"])
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("WEND_CREDENTIALS", home.join(".wend/credentials.json"))
        .env("WEND_PROJECTS", home.join("projects"))
        .env("WEND_CODEX_SESSIONS", home.join("codex"))
        .env("WEND_DB", home.join("index.db"))
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        .env("WEND_TOKEN", "t")
        .env("WEND_SERVER", server)
        .env("WEND_ALLOW_NONINTERACTIVE", "1")
        .output()
        .unwrap()
}

#[test]
fn a_413_counts_as_too_large_once_and_failed_parses_are_shown() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let projects = home.join("projects").join("-p");
    std::fs::create_dir_all(&projects).unwrap();
    let file = projects.join("5b0c2f7e-1111-4222-8333-444455556666.jsonl");
    std::fs::write(
        &file,
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
    )
    .unwrap();
    let manifest = serde_json::json!({"tombstones":[],"files":[
        {"original_path":"/elsewhere/a.jsonl","received_hash":"h","mtime":1,"size":1,
         "parse_state":"failed"},
        {"original_path":"/elsewhere/b.jsonl","received_hash":"h","mtime":1,"size":1,
         "parse_state":"done"}]})
    .to_string();
    let (server, seen) = fake_server(vec![
        ("GET /v1/manifest", manifest),
        (
            "PUT /v1/uploads",
            r#"413 {"error":"transcript too large"}"#.into(),
        ),
    ]);
    let puts = || {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|s| s.line.starts_with("PUT"))
            .count()
    };

    let out = sync(&home, &server);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "too large never fails sync: {stderr}");
    assert!(stdout.contains("1 too large, 0 unreadable"), "{stdout}");
    assert!(stderr.contains("is too large for the cloud"), "{stderr}");
    assert!(
        stdout.contains("1 uploaded sessions could not be indexed by the cloud"),
        "{stdout}"
    );
    assert_eq!(puts(), 1);

    // Unchanged: not read, scrubbed or sent again, still counted.
    let out = sync(&home, &server);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 too large"));
    assert_eq!(puts(), 1, "not re-sent while size and mtime are unchanged");

    // Written to again: tried once more.
    std::fs::OpenOptions::new()
        .append(true)
        .open(&file)
        .and_then(|mut f| {
            use std::io::Write;
            f.write_all(
                b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"more\"}}\n",
            )
        })
        .unwrap();
    sync(&home, &server);
    assert_eq!(puts(), 2);
}
