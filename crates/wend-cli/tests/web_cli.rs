//! `wend login`, `wend devices` and `wend web` through the real binary and a
//! fake wend cloud. Every home is scratch: index, transcripts, credentials.

mod common;

use common::fake_server;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn home() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(home.join(".wend")).unwrap();
    (tmp, home)
}

/// Logged in the way `wend login` leaves it: device 3 on `server`.
fn login_file(home: &Path, server: &str) {
    std::fs::write(
        home.join(".wend/credentials.json"),
        serde_json::json!({"server": server, "device_id": 3, "token": "wend_dev_t"}).to_string(),
    )
    .unwrap();
}

fn wend(home: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wend"));
    cmd.args(args)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("WEND_CREDENTIALS", home.join(".wend/credentials.json"))
        .env("WEND_DB", home.join("index.db"))
        .env("WEND_PROJECTS", home.join("projects"))
        .env("WEND_CODEX_SESSIONS", home.join("codex"))
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        // Never open a real browser from a test.
        .env("SSH_CONNECTION", "test")
        .env("WEND_ALLOW_NONINTERACTIVE", "1")
        .env_remove("WEND_TOKEN")
        .env_remove("WEND_SERVER");
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn a_used_or_old_invite_is_said_to_be_one() {
    let (_t, home) = home();
    let (server, _) = fake_server(vec![(
        "POST /v1/enroll",
        r#"401 {"error":"unauthorized"}"#.into(),
    )]);
    let o = wend(
        &home,
        &["login", "--enroll", "tok", "--server", &server],
        &[],
    );
    assert!(!o.status.success());
    assert!(
        err(&o).contains("this invite was used already"),
        "{}",
        err(&o)
    );
    assert!(!home.join(".wend/credentials.json").exists());
}

#[test]
fn login_names_the_account_and_an_older_server_gets_todays_output() {
    let (_t, home) = home();
    let (server, _) = fake_server(vec![(
        "POST /v1/enroll",
        r#"{"device_id":5,"token":"wend_dev_new","email":"ada@x.io"}"#.into(),
    )]);
    let o = wend(
        &home,
        &["login", "--enroll", "tok", "--server", &server],
        &[],
    );
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        out(&o).contains(&format!("logged in as ada@x.io on {server}")),
        "{}",
        out(&o)
    );
    let creds = std::fs::read_to_string(home.join(".wend/credentials.json")).unwrap();
    assert!(creds.contains("wend_dev_new"));

    let (old, _) = fake_server(vec![(
        "POST /v1/enroll",
        r#"{"device_id":6,"token":"wend_dev_old"}"#.into(),
    )]);
    let o = wend(&home, &["login", "--enroll", "tok", "--server", &old], &[]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        out(&o).contains(&format!("logged in to {old} as device 6")),
        "{}",
        out(&o)
    );
}

fn devices_reply() -> String {
    serde_json::json!({"devices":[
        {"id":3,"name":"mac-studio","created_at":1_764_000_000i64,"last_used_at":1_764_500_000i64,"current":true},
        {"id":5,"name":"laptop","created_at":1_764_000_000i64,"last_used_at":null,"current":false}]})
    .to_string()
}

#[test]
fn devices_lists_adds_and_revokes() {
    let (_t, home) = home();
    let (server, seen) = fake_server(vec![
        ("GET /v1/devices", devices_reply()),
        (
            "POST /v1/devices/enroll-token",
            r#"{"token":"wend_enr_abc","expires_at":1764000600,"email":"ada@example.test"}"#.into(),
        ),
        ("DELETE /v1/devices/5", "204 ".into()),
    ]);
    login_file(&home, &server);

    let o = wend(&home, &["devices"], &[]);
    assert!(o.status.success(), "{}", err(&o));
    let list = out(&o);
    assert!(
        list.contains("     3  mac-studio  added 2025-11-24, last used 2025-11-30  (this machine)"),
        "{list}"
    );
    assert!(
        list.contains("     5  laptop  added 2025-11-24, last used never"),
        "{list}"
    );

    let o = wend(&home, &["devices", "add"], &[]);
    assert!(o.status.success(), "{}", err(&o));
    let add = out(&o);
    assert!(
        add.contains(&format!("wend login --server {server} --enroll")),
        "{add}"
    );
    assert!(
        add.lines().any(|l| l == "wend_enr_abc"),
        "the token on its own line: {add}"
    );

    let o = wend(&home, &["devices", "revoke", "5"], &[]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).contains("revoked device 5 (laptop)"), "{}", out(&o));
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .any(|s| s.line.starts_with("DELETE /v1/devices/5 ")));

    // This machine: refused before anything is sent.
    let before = seen.lock().unwrap().len();
    let o = wend(&home, &["devices", "revoke", "3"], &[]);
    assert!(!o.status.success());
    assert!(
        err(&o).contains("device 3 is this machine; use `wend logout`"),
        "{}",
        err(&o)
    );
    assert_eq!(seen.lock().unwrap().len(), before);
}

#[test]
fn web_prints_the_link_from_the_credentials_file_only() {
    let (_t, home) = home();
    let (mine, mine_seen) = fake_server(vec![(
        "POST /v1/web/link",
        r#"{"link":"wend_lnk_abc123","email":"ada@x.io"}"#.into(),
    )]);
    let (other, other_seen) = fake_server(vec![(
        "POST /v1/web/link",
        r#"{"link":"wend_lnk_evil","email":"eve@x.io"}"#.into(),
    )]);
    login_file(&home, &mine);
    for args in [&["web", "--print"][..], &["web"]] {
        // No display (SSH): it prints even without --print.
        let o = wend(
            &home,
            args,
            &[("WEND_TOKEN", "stolen"), ("WEND_SERVER", other.as_str())],
        );
        assert!(o.status.success(), "{}", err(&o));
        let text = out(&o);
        assert!(text.contains("sign in as ada@x.io"), "{text}");
        assert!(
            text.lines()
                .any(|l| l == format!("{mine}/login#wend_lnk_abc123")),
            "{text}"
        );
    }
    assert!(
        other_seen.lock().unwrap().is_empty(),
        "WEND_TOKEN and WEND_SERVER are ignored"
    );
    assert_eq!(mine_seen.lock().unwrap().len(), 2);
}

#[test]
fn an_older_server_says_the_command_is_not_supported_yet() {
    let (_t, home) = home();
    // Unknown routes: a 404 with no error body.
    let (server, _) = fake_server(vec![
        ("GET /v1/devices", "404 ".into()),
        ("POST /v1/devices/enroll-token", "404 ".into()),
        ("DELETE /v1/devices/", "404 ".into()),
        ("POST /v1/web/link", "404 ".into()),
    ]);
    login_file(&home, &server);
    for (args, cmd) in [
        (&["devices"][..], "wend devices"),
        (&["devices", "add"], "wend devices add"),
        (&["devices", "revoke", "9"], "wend devices revoke"),
        (&["web", "--print"], "wend web"),
    ] {
        let o = wend(&home, args, &[]);
        assert!(!o.status.success());
        assert!(
            err(&o).contains(&format!(
                "this wend cloud server does not support `{cmd}` yet"
            )),
            "{args:?}: {}",
            err(&o)
        );
    }
    // A known route's 404 is the server's real answer, not an old server:
    // a device missing from the list, or gone by the time of the DELETE
    // (the server says "not found"), names the id.
    for delete in ["404 {\"error\":\"not found\"}", "204 "] {
        let (server, seen) = fake_server(vec![
            ("GET /v1/devices", devices_reply()),
            ("DELETE /v1/devices/", delete.into()),
        ]);
        login_file(&home, &server);
        let id = if delete.starts_with("404") { "5" } else { "9" };
        let o = wend(&home, &["devices", "revoke", id], &[]);
        assert!(!o.status.success());
        assert!(!err(&o).contains("does not support"), "{}", err(&o));
        assert!(
            err(&o).contains(&format!("no device {id} on this account")),
            "{}",
            err(&o)
        );
        let deleted = seen
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.line.starts_with("DELETE"));
        assert_eq!(deleted, id == "5", "an unlisted id sends no DELETE");
    }
}
