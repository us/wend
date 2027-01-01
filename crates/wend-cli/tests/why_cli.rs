//! `wend why` end to end through the real binary: a scratch repository, a
//! scratch Claude Code transcript that wrote the file, a scratch index.

use std::path::Path;
use std::process::{Command, Output, Stdio};

const SESSION: &str = "5b0c2f7e-1111-4222-8333-444455556666";

fn wend(home: &Path, cwd: &Path, args: &[&str], cloud: bool) -> Output {
    // Logged in, but the server refuses connections.
    wend_at(home, cwd, args, cloud.then_some("http://127.0.0.1:9"))
}

fn wend_at(home: &Path, cwd: &Path, args: &[&str], server: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wend"));
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("WEND_CREDENTIALS", home.join("wend/credentials.json"))
        .env("WEND_PROJECTS", home.join("projects"))
        .env("WEND_CODEX_SESSIONS", home.join("codex"))
        .env("WEND_DB", home.join("index.db"))
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        .env_remove("WEND_TOKEN")
        .env_remove("WEND_SERVER");
    if let Some(server) = server {
        cmd.env("WEND_TOKEN", "t").env("WEND_SERVER", server);
    }
    cmd.output().unwrap()
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Ada")
        .env("GIT_AUTHOR_EMAIL", "ada@x.io")
        .env("GIT_COMMITTER_NAME", "Ada")
        .env("GIT_COMMITTER_EMAIL", "ada@x.io")
        .env("GIT_AUTHOR_DATE", "2026-11-01T10:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-11-01T10:00:00Z")
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// A canonical path the way an agent writes it: on Windows `C:\x`, not the
/// verbatim `\\?\C:\x` that `canonicalize` returns.
fn plain(p: std::path::PathBuf) -> std::path::PathBuf {
    let s = p.to_string_lossy().into_owned();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.get(1..2) == Some(":") => rest.into(),
        _ => p,
    }
}

/// A repository whose `retry.rs` a Claude Code session wrote, indexed.
fn setup() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let repo = plain(std::fs::canonicalize(tmp.path()).unwrap()).join("repo");
    std::fs::create_dir_all(home.join("projects/-x")).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    // The session ran in the parent folder, which is not a git repository
    // (common in practice): the edit still qualifies, being under the root.
    transcript(&home, SESSION, &repo.join("retry.rs"), CONTENT);
    // Another repository with a file of the same relative path and lines,
    // written by another session: a candidate, never "written in".
    let other = repo.parent().unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q"]);
    transcript(&home, OTHER, &other.join("retry.rs"), CONTENT);
    // A session that wrote only the target's text, in this very file, with
    // none of its neighbours: one common line confirms nothing.
    transcript(
        &home,
        LONE,
        &repo.join("retry.rs"),
        "fn retry_budget_per_client() -> u32 { 7 }\n",
    );
    std::fs::write(repo.join("retry.rs"), CONTENT).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "retry"]);
    let out = wend(&home, &repo, &["index"], false);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    (tmp, repo)
}

const OTHER: &str = "6c1d3a8f-2222-4333-8444-555566667777";
const LONE: &str = "7d2e4b9a-3333-4444-8555-666677778888";
const WORKTREE: &str = "8e3f5c0b-4444-4555-8666-777788889999";
const UNRELATED: &str = "9f4a6d1c-5555-4666-8777-888899990000";
const SIBLING: &str = "a05b7e2d-6666-4777-8888-99990000aaaa";
const CONTENT: &str = "fn retry_budget_per_client() -> u32 { 7 }\nfn backoff_ms() -> u64 { 250 }\n";

/// A Claude Code session, run in `file`'s grandparent folder, that wrote
/// `file`.
fn transcript(home: &Path, session: &str, file: &Path, content: &str) {
    transcript_in(
        home,
        session,
        file.parent().unwrap().parent().unwrap(),
        file,
        content,
    );
}

/// The same, run in `cwd`.
fn transcript_in(home: &Path, session: &str, cwd: &Path, file: &Path, content: &str) {
    let cwd = cwd.to_string_lossy().into_owned();
    let lines = [
        serde_json::json!({"type":"user","uuid":"u1","sessionId":session,"cwd":cwd,
            "timestamp":"2026-11-01T09:00:00.000Z",
            "message":{"role":"user","content":"add a retry budget of seven, the API rate limits us"}}),
        serde_json::json!({"type":"assistant","uuid":"a1","sessionId":session,"cwd":cwd,
            "timestamp":"2026-11-01T09:00:05.000Z",
            "message":{"role":"assistant","content":[
                {"type":"text","text":"Seven retries keeps us under the limit."},
                {"type":"tool_use","id":"t1","name":"Write",
                 "input":{"file_path":file.to_string_lossy(),"content":content}}]}}),
        serde_json::json!({"type":"user","uuid":"u2","sessionId":session,"cwd":cwd,
            "timestamp":"2026-11-01T09:00:06.000Z",
            "message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"t1","content":"File created"}]}}),
    ];
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(home.join(format!("projects/-x/{session}.jsonl")), text).unwrap();
}

#[test]
fn a_failing_cloud_is_a_warning_and_local_hits_still_print() {
    let (tmp, repo) = setup();
    let home = tmp.path().join("home");
    let out = wend(&home, &repo, &["why", "retry.rs:1"], true);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stdout.starts_with(&format!("written in session {SESSION}")),
        "{stdout}"
    );
    assert!(
        stdout.contains("asked: add a retry budget of seven"),
        "{stdout}"
    );
    assert!(
        stderr.contains("warning: wend cloud not searched"),
        "{stderr}"
    );

    let out = wend(&home, &repo, &["why", "retry.rs:1", "--json"], true);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["hits"][0]["session_id"], SESSION);
    assert_eq!(v["hits"][0]["confirmed"], true);
    assert!(v["warnings"].as_array().is_some_and(|w| !w.is_empty()));
}

#[test]
fn team_without_login_says_what_to_do() {
    let (tmp, repo) = setup();
    let out = wend(
        &tmp.path().join("home"),
        &repo,
        &["why", "retry.rs:1", "--team", "core"],
        false,
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("--team needs wend cloud; run wend login first"));
}

#[test]
fn the_same_path_in_another_repository_is_only_a_candidate() {
    let (tmp, repo) = setup();
    let out = wend(
        &tmp.path().join("home"),
        &repo,
        &["why", "retry.rs:1", "--json"],
        false,
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let hits = v["hits"].as_array().unwrap();
    let get = |id: &str| hits.iter().find(|h| h["session_id"] == id).unwrap();
    assert_eq!(get(SESSION)["confirmed"], true, "{v}");
    assert_eq!(get(OTHER)["target"], true, "{v}");
    assert_eq!(get(OTHER)["confirmed"], false, "{v}");
    assert_eq!(get(LONE)["target"], true, "{v}");
    assert_eq!(get(LONE)["confirmed"], false, "a lone common line: {v}");
    assert_eq!(hits[0]["session_id"], SESSION);
}

#[test]
fn an_edit_in_a_worktree_of_the_same_repository_is_confirmed() {
    let (tmp, repo) = setup();
    let home = tmp.path().join("home");
    let dir = repo.parent().unwrap();
    // Started in the main checkout, edited in a worktree beside it that is
    // gone by now.
    transcript_in(
        &home,
        WORKTREE,
        &repo,
        &dir.join("repo-wt/retry.rs"),
        CONTENT,
    );
    // Started in an unrelated repository with the same file and lines.
    let fork = dir.join("unrelated");
    std::fs::create_dir_all(&fork).unwrap();
    git(&fork, &["init", "-q"]);
    std::fs::write(fork.join("a.txt"), "a\n").unwrap();
    git(&fork, &["add", "-A"]);
    git(&fork, &["commit", "-q", "-m", "unrelated"]);
    transcript_in(&home, UNRELATED, &fork, &fork.join("retry.rs"), CONTENT);
    // Started in this repository, edited the unrelated one beside it.
    transcript_in(&home, SIBLING, &repo, &fork.join("retry.rs"), CONTENT);

    let out = wend(&home, &repo, &["index"], false);
    assert!(out.status.success());
    let out = wend(&home, &repo, &["why", "retry.rs:1", "--json"], false);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let hits = v["hits"].as_array().unwrap();
    let get = |id: &str| hits.iter().find(|h| h["session_id"] == id).unwrap();
    assert_eq!(get(WORKTREE)["confirmed"], true, "{v}");
    assert_eq!(get(UNRELATED)["confirmed"], false, "{v}");
    assert_eq!(get(SIBLING)["confirmed"], false, "{v}");
}

/// A server that records each request body and answers `/v1/why` with one
/// hit of [`SESSION`] as the server qualified it, `/v1/teams` with none.
fn recording_server() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = bodies.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let (mut request, mut len, mut line) = (String::new(), 0usize, String::new());
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
                if request.is_empty() {
                    request = line.clone();
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                if line == "\r\n" {
                    break;
                }
                line.clear();
            }
            let mut body = vec![0; len];
            let _ = reader.read_exact(&mut body);
            let reply = if request.starts_with("POST /v1/why") {
                seen.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&body).into_owned());
                serde_json::json!({"hits":[{"session_id":SESSION,"source":"claude","title":"",
                    "project":"repo","last_ts":1,"target":true,"qualified":true,
                    "before_commit":true,"distance_ms":1,"matched":2,"line_no":2,"ts":1,
                    "file":"retry.rs","ask":"from the cloud","ask_line":1,"context":null,
                    "before":""}]})
                .to_string()
            } else {
                r#"{"teams":[],"pending_for_me":[]}"#.to_string()
            };
            let _ = write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    (url, bodies)
}

#[test]
fn the_cloud_gets_the_root_hash_and_fingerprint_and_its_hit_is_confirmed() {
    let (tmp, repo) = setup();
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://example.com/acme/repo.git",
        ],
    );
    git(&repo, &["remote", "add", "mirror", "/srv/mirrors/repo.git"]);
    let (server, bodies) = recording_server();
    let out = wend_at(
        &tmp.path().join("home"),
        &repo,
        &["why", "retry.rs:1", "--json"],
        Some(&server),
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["warnings"], serde_json::json!([]), "{v}");
    let sent: serde_json::Value = serde_json::from_str(&bodies.lock().unwrap()[0]).unwrap();
    let top = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .unwrap();
    let top = String::from_utf8_lossy(&top.stdout).trim().to_string();
    assert_eq!(sent["root_hash"], wend_core::why::root_hash(&top));
    assert_eq!(sent["root_commit"].as_str().map(str::len), Some(40));
    // The same remotes uploads send; Git for Windows reports the local mirror
    // as `C:/srv/...`.
    let remotes = sent["remotes"].as_array().expect("remotes");
    assert_eq!(remotes.len(), 2, "the same remotes uploads send");
    assert!(remotes[0]
        .as_str()
        .unwrap()
        .ends_with("/srv/mirrors/repo.git"));
    assert_eq!(remotes[1], "example.com/acme/repo");
    assert!(
        !sent.to_string().contains(&top),
        "the checkout's path never leaves"
    );
    // The cloud's qualified hit and the local one are the same session, kept once.
    let hits = v["hits"].as_array().unwrap();
    assert_eq!(
        hits.iter().filter(|h| h["session_id"] == SESSION).count(),
        1
    );
    assert_eq!(hits[0]["confirmed"], true);
}

fn why(home: &Path, repo: &Path, target: &str) -> serde_json::Value {
    let out = wend(home, repo, &["why", target, "--json"], false);
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

/// Is [`SESSION`] named as the confirmed writer?
fn credited(v: &serde_json::Value) -> bool {
    let hits = v["hits"].as_array().unwrap();
    hits.iter()
        .any(|h| h["session_id"] == SESSION && h["confirmed"] == true)
}

fn commit(repo: &Path, file: &str, text: &str) {
    std::fs::write(repo.join(file), text).unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", "by hand"]);
}

/// The agent wrote the line, then a person typed it again further down, or in
/// another file, and committed only that. Nobody may be named for the copy.
#[test]
fn a_line_typed_again_by_hand_is_not_the_agents() {
    let (tmp, repo) = setup();
    let home = tmp.path().join("home");
    let line = CONTENT.lines().next().unwrap();
    commit(&repo, "retry.rs", &format!("{CONTENT}\n{line}\n"));
    assert!(credited(&why(&home, &repo, "retry.rs:1")), "the original");
    let v = why(&home, &repo, "retry.rs:4");
    assert!(!credited(&v), "typed again in the same file: {v}");

    // Another file of the same commit as an edit of the first one.
    std::fs::write(repo.join("retry.rs"), format!("// limits\n{CONTENT}")).unwrap();
    commit(&repo, "copy.rs", CONTENT);
    let v = why(&home, &repo, "copy.rs:1");
    assert!(!credited(&v), "typed again in another file: {v}");
}

/// A block moved within the file, moved to another one, or indented again
/// still leads to the session that wrote it.
#[test]
fn a_moved_or_indented_line_keeps_its_writer() {
    let (tmp, repo) = setup();
    let home = tmp.path().join("home");
    let (first, second) = CONTENT.split_once('\n').unwrap();
    // `git blame` alone names this commit for the line that moved.
    commit(&repo, "retry.rs", &format!("{second}{first}\n"));
    for target in ["retry.rs:1", "retry.rs:2"] {
        let v = why(&home, &repo, target);
        assert!(credited(&v), "moved down, {target}: {v}");
    }
    let indented = format!("mod retry {{\n    {}    {first}\n}}\n", second);
    commit(&repo, "retry.rs", &indented);
    let v = why(&home, &repo, "retry.rs:3");
    assert!(credited(&v), "indented: {v}");

    std::fs::write(repo.join("retry.rs"), "mod retry;\n").unwrap();
    commit(&repo, "moved.rs", CONTENT);
    let v = why(&home, &repo, "moved.rs:1");
    assert!(credited(&v), "moved to another file: {v}");

    // A person pastes it a second time and later moves the paste: the way
    // back ends at the paste.
    let line = first;
    commit(
        &repo,
        "moved.rs",
        &format!("{CONTENT}// two\n{line}\n// end\n"),
    );
    commit(
        &repo,
        "moved.rs",
        &format!("{CONTENT}// two\n// end\n{line}\n"),
    );
    let v = why(&home, &repo, "moved.rs:5");
    assert!(!credited(&v), "a paste that moved: {v}");
}

/// File names and what a commit writes into them.
type Files<'a> = &'a [(&'a str, String)];

/// A commit that moves the line and repeats it in one go: no copy can be told
/// from the original, so none is credited. Nor is a line whose spaces changed
/// inside, which is another line.
#[test]
fn a_move_that_repeats_or_changes_the_line_credits_nobody() {
    let line = CONTENT.lines().next().unwrap();
    let block = CONTENT.replace("fn ", "    fn ");
    let twice = format!("mod a {{\n{block}}}\nmod b {{\n{block}}}\n");
    let cases: [(&str, Files, &str); 5] = [
        ("a whole block, twice", &[("retry.rs", twice)], "retry.rs:6"),
        (
            "indented, and pasted below",
            &[(
                "retry.rs",
                format!("mod m {{\n    {line}\n}}\n    {line}\n"),
            )],
            "retry.rs:4",
        ),
        (
            "renamed, and pasted below",
            &[("new.rs", format!("{CONTENT}// more\n{line}\n"))],
            "new.rs:4",
        ),
        (
            "taken out, and typed twice in another file",
            &[
                ("retry.rs", "// empty now\n".into()),
                ("new.rs", format!("{line}\n// more\n{line}\n")),
            ],
            "new.rs:3",
        ),
        (
            "spaces changed inside",
            &[("retry.rs", CONTENT.replace("-> u32 {", "->u32{"))],
            "retry.rs:1",
        ),
    ];
    let mut bad = Vec::new();
    for (what, files, target) in cases {
        let (tmp, repo) = setup();
        std::fs::remove_file(repo.join("retry.rs")).unwrap();
        for (file, text) in files {
            std::fs::write(repo.join(file), text).unwrap();
        }
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "by hand"]);
        let v = why(&tmp.path().join("home"), &repo, target);
        if credited(&v) {
            bad.push(what);
        }
    }
    assert!(bad.is_empty(), "credited: {bad:?}");
}
