//! One session shared with a team, through the real binary against a fake
//! server: `wend share <session>`, the `/wend:share` hook, `wend unshare`.

mod common;

use common::{fake_server, Seen};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

const ID: &str = "7242d5ee-3e5c-43aa-89e6-ce3b2754602c";
const OTHER: &str = "11111111-2222-4333-8444-555555555555";

/// Built here so no scanner takes this file for a leak.
fn secret() -> String {
    format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8")
}

fn wend(home: &Path, args: &[&str], server: &str, input: &str, person: bool) -> Output {
    let env: &[(&str, &str)] = match (person, args) {
        (true, _) => &[("WEND_ALLOW_NONINTERACTIVE", "1")],
        // As the plugin's hook runs it.
        (_, ["share-hook"]) => &[("CLAUDE_PLUGIN_ROOT", "/p")],
        _ => &[],
    };
    wend_env(home, args, server, input, env)
}

fn wend_env(home: &Path, args: &[&str], server: &str, input: &str, env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wend"));
    cmd.args(args)
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("WEND_CREDENTIALS", home.join(".wend/credentials.json"))
        .env("WEND_PROJECTS", home.join("projects"))
        .env("WEND_CODEX_SESSIONS", home.join("codex"))
        .env("WEND_DB", home.join("index.db"))
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        .env("WEND_TOKEN", "t")
        .env("WEND_SERVER", server)
        .env_remove("WEND_ALLOW_NONINTERACTIVE")
        .env_remove("CLAUDE_PLUGIN_ROOT")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .env_remove("CLAUDE_CODE_SESSION_ATTENDED")
        .envs(env.iter().copied());
    let mut child = cmd.spawn().unwrap();
    // A command that reads no input may be gone already.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

fn text(out: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Two sessions; the first prompt of `ID`, so its title too, holds a secret.
fn home() -> (tempfile::TempDir, PathBuf) {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("projects").join("-p");
    std::fs::create_dir_all(&dir).unwrap();
    let line = |role: &str, text: &str, n: u8| {
        format!(
            "{}\n",
            serde_json::json!({"type":role,"uuid":format!("u{n}"),"timestamp":format!("2026-12-27T10:00:0{n}.000Z"),
                "message":{"role":role,"content":text}})
        )
    };
    let file = dir.join(format!("{ID}.jsonl"));
    std::fs::write(
        &file,
        line("user", &format!("use {} to log in", secret()), 1) + &line("assistant", "done", 2),
    )
    .unwrap();
    std::fs::write(
        dir.join(format!("{OTHER}.jsonl")),
        line("user", "private words", 1),
    )
    .unwrap();
    (home, file)
}

fn team(id: u32, name: &str, session_shares: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"id":id,"name":name,"role":"owner","shares":[],
        "members":[{"email":"bob@x.io","role":"owner"},{"email":"alice@x.io","role":"member"}],
        "session_shares":session_shares})
}

fn teams(list: Vec<serde_json::Value>) -> String {
    serde_json::json!({"me":"bob@x.io","pending_for_me":[],"teams":list}).to_string()
}

fn manifest(file: &Path) -> String {
    serde_json::json!({"files":[{"original_path":file.to_string_lossy(),"received_hash":"{hash}",
        "mtime":1,"size":1,"parse_state":"done"}],"tombstones":[]})
    .to_string()
}

fn lines(seen: &Arc<Mutex<Vec<Seen>>>, start: &str) -> Vec<Seen> {
    let seen = seen.lock().unwrap();
    seen.iter()
        .filter(|s| s.line.starts_with(start))
        .cloned()
        .collect()
}

#[test]
fn one_session_is_uploaded_scrubbed_and_shared_and_nothing_else() {
    let (home, file) = home();
    let (server, seen) = fake_server(vec![
        (
            "GET /v1/teams",
            teams(vec![team(7, "core", serde_json::json!([]))]),
        ),
        ("GET /v1/manifest", manifest(&file)),
    ]);
    let out = wend(
        home.path(),
        &["share", "7242d5ee", "--yes"],
        &server,
        "",
        true,
    );
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    assert!(
        stdout.contains(&format!("{server}/sessions/{ID}?team=7")),
        "{stdout}"
    );
    assert!(stdout.contains("2 messages") && stdout.contains("Known secrets removed in 1 place:"));
    assert!(stdout.contains("`wend unshare 7242d5ee` closes it"));
    assert!(!stdout.contains(&secret()) && !stderr.contains(&secret()));

    let uploads = lines(&seen, "PUT /v1/uploads");
    assert_eq!(uploads.len(), 1);
    assert!(uploads[0].headers.contains(ID) && !uploads[0].headers.contains(OTHER));
    let shares = lines(&seen, &format!("PUT /v1/teams/7/sessions/{ID}/share "));
    assert_eq!(shares.len(), 1);
    assert!(shares[0].body.contains("to log in") && !shares[0].body.contains(&secret()));
    // Asking what is there is not a sync, and no source was consented.
    assert!(lines(&seen, "GET /v1/manifest")
        .iter()
        .all(|s| s.line.contains("peek=1")));
    assert!(!home.path().join(".wend/consent.json").exists());
}

#[test]
fn a_session_the_cloud_does_not_take_is_not_shared() {
    for (status, says) in [
        (
            r#"409 {"error":"deleted in the cloud"}"#,
            "deleted in the cloud",
        ),
        (r#"413 {"error":"too big"}"#, "too large"),
        (r#"500 {"error":"boom"}"#, "boom"),
    ] {
        let (home, _) = home();
        let (server, seen) = fake_server(vec![
            (
                "GET /v1/teams",
                teams(vec![team(7, "core", serde_json::json!([]))]),
            ),
            ("GET /v1/manifest", r#"{"files":[],"tombstones":[]}"#.into()),
            ("PUT /v1/uploads", status.into()),
        ]);
        let out = wend(home.path(), &["share", ID, "--yes"], &server, "", true);
        let (_, stderr) = text(&out);
        assert!(!out.status.success() && stderr.contains(says), "{stderr}");
        assert!(lines(&seen, "PUT /v1/teams").is_empty());
    }
}

#[test]
fn a_session_deleted_in_the_cloud_stays_deleted() {
    let (home, file) = home();
    let (server, seen) = fake_server(vec![
        (
            "GET /v1/teams",
            teams(vec![team(7, "core", serde_json::json!([]))]),
        ),
        (
            "GET /v1/manifest",
            serde_json::json!({"files":[],"tombstones":[file.to_string_lossy()]}).to_string(),
        ),
    ]);
    let out = wend(home.path(), &["share", ID, "--yes"], &server, "", true);
    let (_, stderr) = text(&out);
    assert!(
        !out.status.success() && stderr.contains("you deleted this session"),
        "{stderr}"
    );
    assert!(lines(&seen, "PUT ").is_empty());
}

/// `/wend:share <args>` in session `id`: what Claude Code shows the person.
fn typed(home: &Path, server: &str, id: &str, args: &str) -> String {
    let input = serde_json::json!({"session_id":id,"command_name":"wend:share","command_args":args,
        "transcript_path":home.join(format!("projects/-p/{id}.jsonl")).to_string_lossy()});
    let out = wend(home, &["share-hook"], server, &input.to_string(), false);
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stderr}");
    let reply: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(reply["decision"], "block");
    reply["reason"].as_str().unwrap().to_string()
}

#[test]
fn inside_claude_code_a_preview_comes_first_and_yes_counts_once() {
    let (home, file) = home();
    let (server, seen) = fake_server(vec![
        (
            "GET /v1/teams",
            teams(vec![team(7, "core", serde_json::json!([]))]),
        ),
        ("GET /v1/manifest", manifest(&file)),
    ]);
    let say = |id: &str, args: &str| typed(home.path(), &server, id, args);

    assert!(say(ID, "yes").contains("Type /wend:share first"));
    let preview = say(ID, "");
    assert!(
        preview.starts_with("To share with core: use ") && preview.contains(", 2 messages\n"),
        "{preview}"
    );
    assert!(
        preview.contains("team core: owner you; members alice@x.io")
            && preview.contains("Known secrets removed in 1 place:")
            && preview.contains("Nothing has been uploaded. Type /wend:share yes"),
        "{preview}"
    );
    assert!(!preview.contains(&secret()), "{preview}");
    // A yes in another session does not count for this one.
    assert!(say(OTHER, "yes").contains("Type /wend:share first"));
    assert!(lines(&seen, "PUT ").is_empty());

    say(ID, "core");
    let shared = say(ID, "yes");
    assert!(
        shared.contains(&format!("{server}/sessions/{ID}?team=7")),
        "{shared}"
    );
    assert_eq!(lines(&seen, "PUT /v1/uploads").len(), 1);
    assert_eq!(lines(&seen, "PUT /v1/teams/7/sessions/").len(), 1);
    assert!(say(ID, "yes").contains("Type /wend:share first"));
    assert_eq!(lines(&seen, "PUT ").len(), 2);
}

#[test]
fn inside_claude_code_trouble_is_said_and_two_teams_ask_which() {
    let (home, _) = home();
    let two = vec![
        team(7, "core", serde_json::json!([])),
        team(8, "web", serde_json::json!([])),
    ];
    let (server, seen) = fake_server(vec![
        ("GET /v1/teams", teams(two)),
        ("GET /v1/manifest", r#"{"files":[],"tombstones":[]}"#.into()),
    ]);
    let which = typed(home.path(), &server, ID, "");
    assert!(
        which.contains("  /wend:share core\n  /wend:share web"),
        "{which}"
    );
    assert!(typed(home.path(), &server, ID, "web").contains("team web:"));
    let missing = "99999999-2222-4333-8444-555555555555";
    let said = typed(home.path(), &server, missing, "web");
    assert!(said.contains("Nothing shared: no full copy"), "{said}");
    assert!(lines(&seen, "PUT ").is_empty());
    let said = typed(home.path(), "http://127.0.0.1:9", ID, "");
    assert!(said.contains("unreachable"), "{said}");
    // The yes that failed on the way may be typed again.
    typed(home.path(), &server, ID, "web");
    for _ in 0..2 {
        let said = typed(home.path(), "http://127.0.0.1:9", ID, "yes");
        assert!(said.contains("unreachable"), "{said}");
    }
}

/// From the moment the share may exist, the answer never says it does not.
#[test]
fn a_share_that_may_stand_is_never_called_not_shared() {
    for (put, state, says) in [
        ("502 {}", "done", "may be shared with core already"),
        ("{}", "failed", "could not index this version"),
    ] {
        let (home, file) = home();
        let (server, _) = fake_server(vec![
            (
                "GET /v1/teams",
                teams(vec![team(7, "core", serde_json::json!([]))]),
            ),
            ("GET /v1/manifest", manifest(&file).replace("done", state)),
            ("PUT /v1/teams/7/sessions/", put.into()),
        ]);
        typed(home.path(), &server, ID, "");
        let said = typed(home.path(), &server, ID, "yes");
        assert!(
            said.contains(says)
                && said.contains("`wend unshare 7242d5ee` closes the link")
                && !said.contains("Nothing shared"),
            "{said}"
        );
    }
}

/// Only the plugin's hook in a Claude Code a person sits at gets an answer.
#[test]
fn a_shell_or_a_scripted_claude_cannot_share_through_the_hook() {
    let (home, _) = home();
    let (server, seen) = fake_server(vec![]);
    let input = serde_json::json!({"session_id":ID,"command_args":""}).to_string();
    let run = |env: &[(&str, &str)]| wend_env(home.path(), &["share-hook"], &server, &input, env);
    assert!(!run(&[]).status.success());
    for scripted in [
        ("CLAUDE_CODE_SESSION_ATTENDED", "0"),
        ("CLAUDE_CODE_ENTRYPOINT", "sdk-cli"),
    ] {
        let (said, _) = text(&run(&[("CLAUDE_PLUGIN_ROOT", "/p"), scripted]));
        assert!(said.contains("only a person shares"), "{said}");
    }
    assert!(lines(&seen, "").is_empty());
}

#[test]
fn a_session_only_the_cloud_holds_is_shared_from_there() {
    let (home, _) = home();
    let far = "99999999-2222-4333-8444-555555555555";
    let path = format!("/other/machine/-p/{far}.jsonl");
    let core = team(7, "core", serde_json::json!([]));
    let mut web = team(8, "web", serde_json::json!([]));
    web["shares"] = serde_json::json!([{"id":1,"member":"bob@x.io","name":"api","sessions":{}}]);
    let (server, seen) = fake_server(vec![
        ("GET /v1/teams", teams(vec![core, web])),
        ("GET /v1/manifest", manifest(Path::new(&path))),
        (
            "GET /v1/sessions/99999999",
            serde_json::json!({"session":{"pk":1,"session_id":far,"source":"claude","title":"Far away",
                "file_path":path},"messages":[]})
            .to_string(),
        ),
    ]);
    let args = ["share", "99999999", "--team", "core", "--yes"];
    let (stdout, stderr) = text(&wend(home.path(), &args, &server, "", true));
    assert!(
        stdout.contains("Shared from your cloud copy")
            && stdout.contains("You share repositories or folders with web too")
            && !stdout.contains("No known secret"),
        "{stdout}{stderr}"
    );
    assert!(lines(&seen, "PUT /v1/uploads").is_empty());
    let shares = lines(&seen, "PUT /v1/teams/7/sessions/");
    assert!(shares.len() == 1 && shares[0].line.contains(far));
}

#[test]
fn unshare_closes_one_session_by_the_start_of_its_id() {
    let (home, _) = home();
    let mine = serde_json::json!([
        {"member":"bob@x.io","session_id":ID,"name":"Fix login","ready":true},
        {"member":"alice@x.io","session_id":OTHER,"name":"Alice's","ready":true}
    ]);
    let (server, seen) = fake_server(vec![
        ("GET /v1/teams", teams(vec![team(7, "core", mine)])),
        (
            "DELETE /v1/teams/7/sessions/",
            r#"{"still_shared_by":"api"}"#.into(),
        ),
    ]);
    let run = |args: &[&str]| {
        let out = wend(home.path(), args, &server, "", false);
        let (stdout, stderr) = text(&out);
        (out.status.success(), stdout + &stderr)
    };
    let (ok, ls) = run(&["team", "ls"]);
    assert!(
        ok && ls.contains("sessions shared on their own:") && ls.contains(ID),
        "{ls}"
    );
    // Without a person there to say yes, and for a teammate's: nothing.
    assert!(!run(&["unshare", "7242d5ee"]).0);
    let (ok, said) = run(&["unshare", OTHER, "--yes"]);
    assert!(
        !ok && said.contains("no share or shared session of yours"),
        "{said}"
    );
    assert!(lines(&seen, "DELETE ").is_empty());

    let (ok, said) = run(&["unshare", "7242d5ee", "--yes"]);
    assert!(
        ok && said.contains("your share api still covers Fix login"),
        "{said}"
    );
    let gone = lines(&seen, "DELETE ");
    assert_eq!(gone.len(), 1);
    assert!(gone[0].line.contains(&format!("/sessions/{ID}/share ")));
}
