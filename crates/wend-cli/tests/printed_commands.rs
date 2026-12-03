//! Command lines wend prints for the user to copy never carry a hostile
//! team name or share name as shell code: they name the id instead.

mod common;

use common::fake_server;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const HOSTILE: &str = "x$(touch canary)'\"";

fn wend(home: &Path, args: &[&str], server: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wend"))
        .args(args)
        .current_dir(home)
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

#[test]
fn team_create_names_the_new_team_by_id() {
    let home = tempfile::tempdir().unwrap();
    let (server, _) = fake_server(vec![(
        "POST /v1/teams",
        format!(
            r#"{{"id":7,"name":{},"role":"owner"}}"#,
            serde_json::to_string(HOSTILE).unwrap()
        ),
    )]);
    let out = wend(home.path(), &["team", "create", HOSTILE], &server);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains("add people with `wend team add 7 <email>`"),
        "{stdout}"
    );
    // An older reply without an id falls back to the quoted name.
    let (server, _) = fake_server(vec![("POST /v1/teams", "{}".into())]);
    let out = wend(home.path(), &["team", "create", HOSTILE], &server);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let quoted = if cfg!(windows) {
        r#"'x$(touch canary)''"'"#
    } else {
        r#"'x$(touch canary)'\''"'"#
    };
    assert!(
        stdout.contains(&format!("`wend team add {quoted} <email>`")),
        "{stdout}"
    );
    assert!(!home.path().join("canary").exists());
}
