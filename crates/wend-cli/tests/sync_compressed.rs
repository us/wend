//! `wend sync --include-compressed` through the real binary and a fake
//! server, on scratch folders only.

mod common;

use common::{fake_server, Seen};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

const SECRET: &str = "ghp_aB3dE5fG7hJ9kL2mN4pQ6rS8tU0vW1xY2zA4";

fn sync(home: &Path, server: &str, args: &[&str]) -> (bool, String, String) {
    let out: Output = Command::new(env!("CARGO_BIN_EXE_wend"))
        .arg("sync")
        .args(args)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("CODEX_HOME", home.join("codex-home"))
        .env("WEND_CREDENTIALS", home.join(".wend/credentials.json"))
        .env("WEND_PROJECTS", home.join("projects"))
        .env("WEND_CODEX_SESSIONS", home.join("codex"))
        .env("WEND_DB", home.join("index.db"))
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        .env("WEND_TOKEN", "t")
        .env("WEND_SERVER", server)
        .env("WEND_ALLOW_NONINTERACTIVE", "1")
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.success(), text(&out.stdout), text(&out.stderr))
}

fn line(text: &str) -> String {
    format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}\n")
}

fn gzip(text: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(text).unwrap();
    enc.finish().unwrap()
}

fn puts(seen: &Arc<Mutex<Vec<Seen>>>) -> Vec<Seen> {
    let seen = seen.lock().unwrap();
    seen.iter()
        .filter(|s| s.line.starts_with("PUT"))
        .cloned()
        .collect()
}

/// The `x-wend-path` of an upload, decoded far enough for scratch paths.
fn sent_path(s: &Seen) -> String {
    let rest = s.headers.split_once("x-wend-path: ").unwrap().1;
    rest.lines().next().unwrap().trim().to_string()
}

fn unpacked(s: &Seen) -> String {
    String::from_utf8(zstd::decode_all(&s.raw[..]).unwrap()).unwrap()
}

/// A scratch home and its one project folder.
fn home() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("projects").join("-p");
    std::fs::create_dir_all(&project).unwrap();
    (tmp, project)
}

fn manifest(files: serde_json::Value, tombstones: &[&Path]) -> String {
    serde_json::json!({"files": files, "tombstones": tombstones}).to_string()
}

#[test]
fn compressed_transcripts_upload_only_when_asked_and_scrubbed() {
    let (tmp, p) = home();
    let home = tmp.path();
    std::fs::write(p.join("aaaa.jsonl.gz"), gzip(line(SECRET).as_bytes())).unwrap();
    let subagents = p.join("aaaa").join("subagents");
    std::fs::create_dir_all(&subagents).unwrap();
    std::fs::write(
        subagents.join("agent-a1.jsonl.gz"),
        gzip(line("sub").as_bytes()),
    )
    .unwrap();
    // Both forms: the plain one is the session.
    std::fs::write(p.join("bbbb.jsonl"), line("plain wins")).unwrap();
    std::fs::write(p.join("bbbb.jsonl.gz"), gzip(line("stale").as_bytes())).unwrap();
    // Deleted in the cloud under its plain name.
    std::fs::write(p.join("cccc.jsonl.gz"), gzip(line("deleted").as_bytes())).unwrap();
    // Cut off, and one that unpacks to more than the cloud takes (gzip
    // members add up, so it is cheap to make).
    let whole = gzip(line("torn").repeat(100).as_bytes());
    std::fs::write(p.join("dddd.jsonl.gz"), &whole[..whole.len() / 2]).unwrap();
    std::fs::write(
        p.join("eeee.jsonl.gz"),
        gzip(&vec![b'\n'; 1 << 20]).repeat(513),
    )
    .unwrap();
    let (server, seen) = fake_server(vec![(
        "GET /v1/manifest",
        manifest(serde_json::json!([]), &[&p.join("cccc.jsonl")]),
    )]);

    let (ok, out, err) = sync(home, &server, &["--yes"]);
    assert!(ok, "{err}");
    assert!(
        out.contains("5 compressed transcripts (.jsonl.gz) skipped; to upload them: wend sync --include-compressed"),
        "{out}"
    );
    assert_eq!(puts(&seen).len(), 1, "the plain one only");

    let (_, out, _) = sync(home, &server, &["--dry-run", "--include-compressed"]);
    assert!(out.contains("6 transcripts:"), "{out}");
    assert!(out.contains("github"), "{out}");
    assert_eq!(puts(&seen).len(), 1);
    seen.lock().unwrap().clear();

    let (ok, out, err) = sync(home, &server, &["--yes", "--include-compressed"]);
    // The broken one is a failure; the rest went up all the same.
    assert!(!ok, "{out}");
    assert!(err.contains("dddd.jsonl"), "{err}");
    assert!(
        err.contains("eeee.jsonl is too large for the cloud"),
        "{err}"
    );
    assert!(
        out.contains("1 deleted in the cloud, 1 too large, 1 unreadable"),
        "{out}"
    );
    let sent = puts(&seen);
    let mut paths: Vec<String> = sent.iter().map(sent_path).collect();
    paths.sort();
    let mut want: Vec<String> = [
        p.join("aaaa.jsonl"),
        subagents.join("agent-a1.jsonl"),
        p.join("bbbb.jsonl"),
    ]
    .iter()
    .map(|f| f.to_string_lossy().to_lowercase())
    .collect();
    want.sort();
    assert_eq!(paths, want);
    for s in &sent {
        assert!(!unpacked(s).contains(SECRET), "the secret left the machine");
        assert!(!unpacked(s).contains("stale"));
    }
}

#[test]
fn packing_a_synced_transcript_adds_no_second_copy() {
    let (tmp, p) = home();
    let home = tmp.path();
    let plain = p.join("aaaa.jsonl");
    std::fs::write(&plain, line("one session")).unwrap();
    let (server, seen) = fake_server(vec![(
        "GET /v1/manifest",
        manifest(serde_json::json!([]), &[]),
    )]);
    assert!(sync(home, &server, &["--yes"]).0);
    let first = puts(&seen).remove(0);
    let header = |name: &str| {
        let rest = first.headers.split_once(name).unwrap().1;
        rest.lines().next().unwrap().trim().to_string()
    };
    let (hash, mtime) = (header("x-wend-hash: "), header("x-wend-mtime: "));
    let mtime: i64 = mtime.parse().unwrap();

    // What the cloud holds now; then the person packs the file.
    let row = |mtime: i64| {
        serde_json::json!([{"original_path": plain, "received_hash": hash, "mtime": mtime,
            "size": line("one session").len(), "parse_state": "done"}])
    };
    std::fs::write(
        p.join("aaaa.jsonl.gz"),
        gzip(line("one session").as_bytes()),
    )
    .unwrap();
    std::fs::remove_file(&plain).unwrap();
    let (server, seen) = fake_server(vec![("GET /v1/manifest", manifest(row(mtime), &[]))]);
    let (ok, out, err) = sync(home, &server, &["--yes", "--include-compressed"]);
    assert!(ok, "{err}");
    assert!(out.contains("0 uploaded, 1 unchanged content"), "{out}");
    assert!(puts(&seen).is_empty());

    // A copy older than the cloud's (packed before the last turns) stays here.
    std::fs::write(p.join("aaaa.jsonl.gz"), gzip(line("older").as_bytes())).unwrap();
    let later = mtime + 3_600_000_000_000;
    let (server, seen) = fake_server(vec![("GET /v1/manifest", manifest(row(later), &[]))]);
    let (ok, out, err) = sync(home, &server, &["--yes", "--include-compressed"]);
    assert!(ok, "{err}");
    assert!(
        out.contains("0 uploaded, 0 unchanged content, 1 unchanged"),
        "{out}"
    );
    assert!(puts(&seen).is_empty());

    // Newer by its mtime alone (a copy, a restore) but with fewer turns: the
    // cloud's longer copy stays, and the person is told.
    let whole = line("one session").repeat(3);
    let longer = serde_json::json!([{"original_path": plain, "received_hash": "other",
        "mtime": mtime - 3_600_000_000_000, "size": whole.len(), "parse_state": "done"}]);
    std::fs::write(
        p.join("aaaa.jsonl.gz"),
        gzip(line("one session").as_bytes()),
    )
    .unwrap();
    let (server, seen) = fake_server(vec![("GET /v1/manifest", manifest(longer.clone(), &[]))]);
    let (ok, out, err) = sync(home, &server, &["--yes", "--include-compressed"]);
    assert!(ok, "{err}");
    assert!(err.contains("holds less than the cloud's copy"), "{err}");
    assert!(out.contains("0 uploaded"), "{out}");
    assert!(puts(&seen).is_empty());

    // With more turns than the cloud it goes up.
    let more = whole + &line("one more");
    std::fs::write(p.join("aaaa.jsonl.gz"), gzip(more.as_bytes())).unwrap();
    let (server, seen) = fake_server(vec![("GET /v1/manifest", manifest(longer, &[]))]);
    let (ok, _, err) = sync(home, &server, &["--yes", "--include-compressed"]);
    assert!(ok, "{err}");
    assert_eq!(unpacked(&puts(&seen)[0]), more);
}
