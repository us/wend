//! `wend sync` and recorded folders, through the real binary and a fake server.

mod common;

use common::fake_server;
use std::process::{Command, Stdio};

const LOCAL: &str = "5b0c2f7e-1111-4222-8333-444455556666";

#[test]
fn rows_this_run_cannot_prepare_are_marked_checked_and_local_ones_send_their_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let base = match base.to_string_lossy().strip_prefix(r"\\?\") {
        Some(rest) => std::path::PathBuf::from(rest),
        None => base.clone(),
    };
    let home = base.join("home");
    let proj = base.join("work").join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    let projects = home.join("projects").join("-p");
    std::fs::create_dir_all(&projects).unwrap();
    let local = projects.join(format!("{LOCAL}.jsonl"));
    let line = serde_json::json!({"type":"user","cwd":proj.to_string_lossy(),
        "message":{"role":"user","content":"hello"}});
    std::fs::write(&local, format!("{line}\n")).unwrap();
    // A local transcript that cannot be prepared (not UTF-8).
    let broken = projects.join("6c1d3a8f-2222-4333-8444-555566667777.jsonl");
    std::fs::write(&broken, b"\xff\xfe not text\n").unwrap();

    let manifest = serde_json::json!({"tombstones":[],"files":[
        // Deleted, offloaded or another machine's: nothing here to read.
        {"original_path":"/elsewhere/gone.jsonl","received_hash":"h1","mtime":5,"size":7,
         "parse_state":"done","cwd_missing":true},
        // On this machine: prepared and uploaded with its folder.
        {"original_path":local.to_string_lossy(),"received_hash":"old","mtime":0,"size":0,
         "parse_state":"done","cwd_missing":true},
        // On this machine but unreadable: marked checked too.
        {"original_path":broken.to_string_lossy(),"received_hash":"h2","mtime":1,"size":2,
         "parse_state":"done","cwd_missing":true}]})
    .to_string();
    let (server, seen) = fake_server(vec![("GET /v1/manifest", manifest)]);
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_wend"))
            .args(args)
            .stdin(Stdio::null())
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("WEND_CREDENTIALS", home.join(".wend/credentials.json"))
            .env("WEND_PROJECTS", home.join("projects"))
            .env("WEND_CODEX_SESSIONS", home.join("codex"))
            .env("WEND_DB", home.join("index.db"))
            .env("WEND_OPENCODE_DB", home.join("none.db"))
            .env("WEND_TOKEN", "t")
            .env("WEND_SERVER", &server)
            .env("WEND_ALLOW_NONINTERACTIVE", "1")
            .output()
            .unwrap()
    };
    let writes = || {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|s| !s.line.starts_with("GET"))
            .cloned()
            .collect::<Vec<_>>()
    };

    // A dry run sends nothing.
    run(&["sync", "--dry-run"]);
    assert!(writes().is_empty());

    // The unreadable transcript makes sync report a failure; the rest still
    // goes out.
    let out = run(&["sync", "--yes"]);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("could not be uploaded"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let writes = writes();
    let patches: Vec<serde_json::Value> = writes
        .iter()
        .filter(|s| s.line.starts_with("PATCH /v1/uploads/stat"))
        .map(|s| {
            assert!(s.headers.contains("x-wend-cwd-checked: 1"), "{}", s.headers);
            assert!(
                !s.headers.contains("x-wend-cwd:"),
                "no folder: {}",
                s.headers
            );
            serde_json::from_str(&s.body).unwrap()
        })
        .collect();
    let marked = |path: &str| patches.iter().find(|b| b["original_path"] == path).cloned();
    let gone = marked("/elsewhere/gone.jsonl").expect("the absent row is marked");
    assert_eq!(gone["hash"], "h1");
    // No stat: that is what makes it checked-only for the server.
    assert!(
        gone.get("mtime").is_none() && gone.get("size").is_none(),
        "{gone}"
    );
    let bad = marked(&broken.to_string_lossy()).expect("the unreadable row is marked");
    assert_eq!(bad["hash"], "h2");
    assert_eq!(patches.len(), 2, "the readable local row is not marked");

    let put = writes
        .iter()
        .find(|s| s.line.starts_with("PUT /v1/uploads"))
        .expect("the local transcript is uploaded");
    let folder = wend_core::paths::normalize_cwd(&proj.to_string_lossy()).unwrap();
    assert!(
        put.headers
            .contains(&format!("x-wend-cwd: {}", folder.to_ascii_lowercase())),
        "{}",
        put.headers
    );
}
