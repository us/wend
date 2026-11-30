//! `wend share --folder` through the real binary, against a fake server.

mod common;

use common::fake_server;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn wend(home: &Path, cwd: &Path, args: &[&str], server: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wend"))
        .args(args)
        .current_dir(cwd)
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
        // Scripted on purpose: the terminal guard is tested elsewhere.
        .env("WEND_ALLOW_NONINTERACTIVE", "1")
        .output()
        .unwrap()
}

/// A home folder and a project folder outside it (not a git repository).
fn dirs() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    // Canonical, without Windows' verbatim `\\?\` prefix (as wend sends it).
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let base = match base.to_string_lossy().strip_prefix(r"\\?\") {
        Some(rest) => std::path::PathBuf::from(rest),
        None => base.clone(),
    };
    let home = base.join("home");
    let proj = base.join("work").join("proj");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&proj).unwrap();
    (tmp, home, proj)
}

#[test]
fn outside_a_repository_share_names_the_folder_flag() {
    let (_tmp, home, proj) = dirs();
    let out = wend(&home, &proj, &["share", "--yes"], "http://127.0.0.1:9");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        err.contains("not a git repository; to share every session started in")
            && err.contains("run `wend share --folder`"),
        "{err}"
    );
}

#[test]
fn home_and_above_are_refused_before_anything_is_sent() {
    let (_tmp, home, _proj) = dirs();
    let (server, seen) = fake_server(Vec::new());
    for dir in [home.clone(), home.parent().unwrap().to_path_buf()] {
        let out = wend(&home, &dir, &["share", "--folder", "--yes"], &server);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains("too broad"), "{err}");
    }
    assert!(
        seen.lock().unwrap().is_empty(),
        "nothing reached the server"
    );
}

#[test]
fn a_folder_share_previews_asks_and_sends_only_the_folder() {
    let (_tmp, home, proj) = dirs();
    let folder = proj.to_string_lossy().replace('\\', "/");
    let teams = serde_json::json!({"me":"bob@x.io","pending_for_me":[],"teams":[{
        "id":7,"name":"core","role":"owner",
        "members":[{"email":"bob@x.io","role":"owner"},{"email":"alice@x.io","role":"member"}],
        "shares":[]}]})
    .to_string();
    let preview = serde_json::json!({
        "groups":[{"path":folder,"sessions":{"claude":12},"first_ts":null,"last_ts":null}],
        "repositories":[{"path":format!("{folder}/api"),"sessions":2}],
        "no_folder":1,"already_shared":false})
    .to_string();
    let (server, seen) = fake_server(vec![
        ("GET /v1/teams", teams),
        ("POST /v1/teams/7/shares/preview", preview),
        ("POST /v1/teams/7/shares", r#"{"id":9}"#.into()),
    ]);
    let out = wend(&home, &proj, &["share", "--folder", "--yes"], &server);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("Share 12 sessions (claude 12, codex 0, opencode 0) started in"));
    assert!(stdout.contains("includes sessions in:") && stdout.contains("/api (2)"));
    assert!(stdout.contains("1 older sessions cannot be covered (no recorded folder)"));
    assert!(stdout.contains("shared folder proj with core"), "{stdout}");
    // The share turns team recall on there, and says how it works.
    assert!(stdout.contains("Team recall: in folders your shares with core cover"));
    let recall: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".wend/recall.json")).unwrap())
            .unwrap();
    assert_eq!(
        recall["teams"]["7"]["folders"][0]
            .as_str()
            .map(str::to_string),
        wend_core::paths::normalize_cwd(&proj.to_string_lossy())
    );

    let seen = seen.lock().unwrap();
    let create = seen
        .iter()
        .find(|s| s.line.starts_with("POST /v1/teams/7/shares "))
        .unwrap();
    let body: serde_json::Value = serde_json::from_str(&create.body).unwrap();
    let sent = body["folder"].as_str().unwrap().to_string();
    assert_eq!(
        Some(sent.clone()),
        wend_core::paths::normalize_cwd(&proj.to_string_lossy())
    );
    assert_eq!(body["name"], "proj");
    assert!(body.get("root_commit").is_none() && body.get("remotes").is_none());
    // Every request names this machine.
    for s in seen.iter() {
        let id = s
            .headers
            .lines()
            .find_map(|h| h.strip_prefix("x-wend-machine: "))
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        assert!(
            id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            "{}: {id:?}",
            s.line
        );
    }
}

#[test]
fn unshare_by_name_asks_and_refuses_a_shared_name() {
    let (_tmp, home, proj) = dirs();
    let teams = serde_json::json!({"me":"bob@x.io","pending_for_me":[],"teams":[
        {"id":7,"name":"core","role":"owner","members":[],"shares":[
            {"id":1,"member":"bob@x.io","name":"proj","kind":"folder","folder":"/w/proj","this_machine":true},
            {"id":2,"member":"bob@x.io","name":"api","kind":"folder","folder":"/w/api","this_machine":true}]},
        {"id":8,"name":"ops","role":"member","members":[],"shares":[
            {"id":3,"member":"bob@x.io","name":"proj","kind":"repository","root_commit":"","remotes":["github.com/us/proj"]}]}]})
    .to_string();
    let (server, seen) = fake_server(vec![("GET /v1/teams", teams)]);
    let deletes = || {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|s| s.line.starts_with("DELETE"))
            .map(|s| s.line.clone())
            .collect::<Vec<_>>()
    };
    let run = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_wend"));
        cmd.args(args)
            .current_dir(&proj)
            .stdin(Stdio::null())
            .env("HOME", &home)
            .env("WEND_CREDENTIALS", home.join(".wend/credentials.json"))
            .env("WEND_TOKEN", "t")
            .env("WEND_SERVER", &server)
            .env_remove("WEND_ALLOW_NONINTERACTIVE");
        cmd.output().unwrap()
    };

    // Two shares carry the name: refused with their ids, nothing removed.
    let out = run(&["unshare", "proj", "--yes"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("run `wend unshare <id>`"),
        "{err}"
    );
    assert!(
        err.contains("  1  proj in core (folder)") && err.contains("  3  proj in ops (repository)")
    );
    assert!(deletes().is_empty());

    // One match: it asks, and without a terminal or --yes removes nothing.
    let out = run(&["unshare", "api"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("pass --yes"));
    assert!(deletes().is_empty());

    // --yes removes exactly that one.
    let out = run(&["unshare", "api", "--yes"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        deletes(),
        vec!["DELETE /v1/teams/7/shares/2 HTTP/1.1\r\n".to_string()]
    );
}

fn one_team() -> String {
    serde_json::json!({"me":"bob@x.io","pending_for_me":[],"teams":[{
        "id":7,"name":"core","role":"owner","members":[],"shares":[]}]})
    .to_string()
}

#[test]
fn the_servers_409_is_shown_with_what_to_run() {
    let (_tmp, home, proj) = dirs();
    let (server, _) = fake_server(vec![
        ("GET /v1/teams", one_team()),
        (
            "POST /v1/teams/7/shares/preview",
            r#"409 {"error":"3 of this machine's sessions have no recorded folder yet"}"#.into(),
        ),
    ]);
    let out = wend(&home, &proj, &["share", "--folder", "--yes"], &server);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        err.contains("have no recorded folder yet") && err.contains("run `wend sync`"),
        "{err}"
    );
}

#[test]
fn a_share_name_over_64_characters_is_refused_before_asking() {
    let (tmp, home, _) = dirs();
    let long = "a".repeat(65);
    let proj = std::fs::canonicalize(tmp.path())
        .unwrap()
        .join("work")
        .join(&long);
    std::fs::create_dir_all(&proj).unwrap();
    let (server, seen) = fake_server(vec![("GET /v1/teams", one_team())]);
    let out = wend(&home, &proj, &["share", "--folder", "--yes"], &server);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("too long for a share name"),
        "{err}"
    );
    assert!(seen.lock().unwrap().is_empty(), "nothing was sent");
}

#[test]
fn leaving_or_deleting_a_team_ends_its_recall_at_once() {
    for args in [
        &["team", "leave", "core"][..],
        &["team", "delete", "core", "--yes"],
    ] {
        let (_tmp, home, proj) = dirs();
        std::fs::create_dir_all(home.join(".wend")).unwrap();
        let recall = home.join(".wend/recall.json");
        std::fs::write(
            &recall,
            r#"{"teams":{"7":{"name":"core","folders":["/w/proj"]},"8":{"name":"ops","on":["/w/x"]}}}"#,
        )
        .unwrap();
        let (server, _) = fake_server(vec![("GET /v1/teams", one_team())]);
        let out = wend(&home, &proj, args, &server);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let left: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&recall).unwrap()).unwrap();
        assert!(left["teams"].get("7").is_none(), "{args:?}: {left}");
        assert!(left["teams"].get("8").is_some(), "other teams stay");
    }
}

#[test]
fn a_retry_of_an_existing_share_still_turns_recall_on() {
    let (_tmp, home, proj) = dirs();
    let (server, seen) = fake_server(vec![
        ("GET /v1/teams", one_team()),
        (
            "POST /v1/teams/7/shares/preview",
            r#"{"groups":[],"repositories":[],"no_folder":0,"already_shared":true}"#.into(),
        ),
    ]);
    let out = wend(&home, &proj, &["share", "--folder", "--yes"], &server);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("is already shared with core"), "{stdout}");
    let recall: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".wend/recall.json")).unwrap())
            .unwrap();
    assert_eq!(
        recall["teams"]["7"]["folders"][0]
            .as_str()
            .map(str::to_string),
        wend_core::paths::normalize_cwd(&proj.to_string_lossy())
    );
    assert!(
        !seen
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.line.starts_with("POST /v1/teams/7/shares ")),
        "no second share is created"
    );
}
