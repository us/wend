//! A new user's first minutes through the real binary, on a scratch home:
//! nothing asks for `wend index`, and every dead end names the way out.

mod common;

use common::fake_server;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wend"))
        .args(args)
        .current_dir(home)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("USERPROFILE", home)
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

fn ok(home: &Path, args: &[&str]) -> String {
    let out = run(home, args);
    assert!(out.status.success(), "wend {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn error(home: &Path, args: &[&str]) -> String {
    let out = run(home, args);
    assert!(!out.status.success(), "wend {args:?}: {out:?}");
    String::from_utf8(out.stderr).unwrap()
}

fn session(home: &Path, id: &str, text: &str) {
    let dir = home.join("projects/-work-payments");
    std::fs::create_dir_all(&dir).unwrap();
    let line = serde_json::json!({
        "type": "user", "uuid": format!("u-{id}"), "sessionId": id, "cwd": "/work/payments",
        "timestamp": "2026-06-10T10:00:00.000Z",
        "message": { "role": "user", "content": text },
    });
    std::fs::write(dir.join(format!("{id}.jsonl")), format!("{line}\n")).unwrap();
}

const ONE: &str = "11111111-1111-4111-8111-111111111111";
const TWO: &str = "22222222-2222-4222-8222-222222222222";

#[test]
fn a_search_needs_no_index_command_and_sees_the_newest_session() {
    let home = tempfile::tempdir().unwrap();
    session(home.path(), ONE, "retry the webhook with a backoff");
    // Quotes are optional.
    let out = ok(home.path(), &["search", "webhook", "backoff"]);
    assert!(out.contains(ONE), "{out}");
    session(home.path(), TWO, "webhook signature is wrong");
    let out = ok(home.path(), &["search", "signature"]);
    assert!(out.contains(TWO), "{out}");
    assert!(ok(home.path(), &["show", "2222"]).contains("signature is wrong"));
    assert!(ok(home.path(), &["resume", "2222", "--local"]).contains(TWO));
}

#[test]
fn wend_alone_lists_the_newest_sessions_and_the_next_commands() {
    let home = tempfile::tempdir().unwrap();
    session(home.path(), ONE, "retry the webhook with a backoff");
    let out = ok(home.path(), &[]);
    assert!(
        out.starts_with("1 session on this machine (Claude Code 1)"),
        "{out}"
    );
    assert!(
        out.contains("retry the webhook with a backoff · payments"),
        "{out}"
    );
    assert!(out.contains("wend resume 11111111"), "{out}");
}

#[test]
fn without_sessions_every_reader_says_where_it_looked() {
    let home = tempfile::tempdir().unwrap();
    for args in [
        &[][..],
        &["search", "x"],
        &["index"],
        &["doctor"],
        &["tree"],
    ] {
        let out = ok(home.path(), args);
        assert!(
            out.contains("No sessions on this machine yet"),
            "{args:?}: {out}"
        );
        assert!(out.contains(&home.path().join("projects").display().to_string()));
        assert!(!out.contains("wend index"), "{args:?}: {out}");
    }
    assert_eq!(ok(home.path(), &["search", "x", "--json"]).trim(), "[]");
}

#[test]
fn cloud_commands_say_where_a_login_comes_from() {
    let home = tempfile::tempdir().unwrap();
    for args in [&["devices"][..], &["sync"], &["team", "ls"]] {
        let err = error(home.path(), args);
        assert!(err.contains("not logged in"), "{args:?}: {err}");
        assert!(
            err.contains("https://wend.usxperiments.com/start"),
            "{args:?}: {err}"
        );
    }
}

#[cfg(unix)]
#[test]
fn an_index_that_cannot_be_updated_still_answers() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    session(home.path(), ONE, "retry the webhook with a backoff");
    ok(home.path(), &["index"]);
    // One transcript nobody may read does not hide the others.
    session(home.path(), TWO, "webhook signature is wrong");
    let path = home
        .path()
        .join(format!("projects/-work-payments/{TWO}.jsonl"));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(ok(home.path(), &["search", "webhook"]).contains(ONE));
}

#[test]
fn a_second_machine_logs_in_to_the_server_it_names() {
    let home = tempfile::tempdir().unwrap();
    let (server, seen) = fake_server(vec![(
        "POST /v1/enroll",
        r#"{"device_id":3,"token":"t","email":"a@example.com"}"#.into(),
    )]);
    let out = Command::new(env!("CARGO_BIN_EXE_wend"))
        .args(["login", "--enroll", "wend_enr_x", "--server", &server])
        .stdin(Stdio::null())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("WEND_CREDENTIALS", home.path().join("credentials.json"))
        .env("WEND_DB", home.path().join("index.db"))
        .env("WEND_PROJECTS", home.path().join("projects"))
        .env("WEND_CODEX_SESSIONS", home.path().join("codex"))
        .env("WEND_OPENCODE_DB", home.path().join("none.db"))
        .env("WEND_ALLOW_NONINTERACTIVE", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(seen.lock().unwrap()[0].body.contains("wend_enr_x"));
}

/// People remember roughly when something was, so a hit says it; the lines
/// fit a terminal of 80 columns and an id is never cut.
#[test]
fn a_hit_shows_when_the_session_was() {
    let home = tempfile::tempdir().unwrap();
    let title = "retry the webhook with a backoff that grows after every failed try";
    session(home.path(), ONE, title);
    let days = {
        // 2026-06-10T10:00:00Z, the time `session` writes.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        (now.as_secs() - 1_781_085_600) / 86_400
    };
    for args in [&["search", "webhook"][..], &["search", "webhook", "--live"]] {
        let out = ok(home.path(), args);
        let start = format!("1. {days}d ago  [claude|payments] retry the webhook");
        assert!(out.starts_with(&start), "{args:?}: {out}");
        assert!(out.contains(ONE), "{args:?}: {out}");
        assert!(out.lines().all(|l| l.chars().count() <= 80), "{out}");
    }
    let json: serde_json::Value =
        serde_json::from_str(&ok(home.path(), &["search", "webhook", "--json"])).unwrap();
    assert_eq!(json[0]["title"], title);
}

#[test]
fn a_miss_says_where_it_looked_and_what_to_try() {
    let home = tempfile::tempdir().unwrap();
    session(home.path(), ONE, "retry the webhook with a backoff");
    session(home.path(), TWO, "webhook signature is wrong");
    let out = ok(home.path(), &["search", "zebrafinch"]);
    assert!(
        out.starts_with("no matches for \"zebrafinch\" in 2 sessions\n"),
        "{out}"
    );
    assert!(out.contains("another word"), "{out}");
    // A filter is the likelier reason, and only the ones given are named.
    let narrowed = [
        "search",
        "webhook",
        "--project",
        "elsewhere",
        "--since",
        "1",
    ];
    for args in [&narrowed[..], &[&narrowed[..], &["--live"]].concat()] {
        let out = ok(home.path(), args);
        assert!(out.contains("without --project, --since"), "{out}");
        assert!(!out.contains("--role"), "{out}");
        assert!(!out.contains("2 sessions"), "a filter left some out: {out}");
    }
    // --semantic ignores --role, so leaving it out would not help.
    let ignored = ["search", "zebrafinch", "--semantic", "--role", "user"];
    assert!(!ok(home.path(), &ignored).contains("without"));
    assert_eq!(
        ok(home.path(), &["search", "zebrafinch", "--json"]).trim(),
        "[]"
    );
}

/// The cloud and a team print the same hit and the same miss.
#[test]
fn cloud_and_team_hits_show_their_age_too() {
    let home = tempfile::tempdir().unwrap();
    let hit = serde_json::json!({"session_id": ONE, "source": "codex", "project": "payments",
        "title": "fix the retry", "line_no": 1, "snippet": "the [retry]", "rank": -1.0,
        "last_ts": 0, "member": "a@example.com", "share": "payments"});
    let search = |hits: serde_json::Value, args: &[&str]| {
        let hits = serde_json::json!({ "hits": hits }).to_string();
        let (server, _) = fake_server(vec![
            ("GET /v1/status", r#"{"sessions":5,"last_sync_at":null}"#.into()),
            ("GET /v1/search", hits.clone()),
            ("GET /v1/teams/t1/search", hits),
            (
                "GET /v1/teams",
                r#"{"me":"a@example.com","teams":[{"id":"t1","name":"core","role":"owner"}],"pending_for_me":[]}"#.into(),
            ),
        ]);
        let out = Command::new(env!("CARGO_BIN_EXE_wend"))
            .args(args)
            .stdin(Stdio::null())
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .env("WEND_CREDENTIALS", home.path().join("credentials.json"))
            .env("WEND_DB", home.path().join("index.db"))
            .env("WEND_PROJECTS", home.path().join("projects"))
            .env("WEND_CODEX_SESSIONS", home.path().join("codex"))
            .env("WEND_OPENCODE_DB", home.path().join("none.db"))
            .env("WEND_TOKEN", "t")
            .env("WEND_SERVER", server)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    for args in [
        &["search", "retry"][..],
        &["search", "retry", "--team=core"],
    ] {
        let out = search(serde_json::json!([hit]), args);
        let line = out.lines().find(|l| l.starts_with("1. ")).unwrap();
        assert!(
            line.contains("d ago  [codex|payments] fix the retry"),
            "{out}"
        );
        let out = search(serde_json::json!([]), args);
        assert!(out.contains("no matches for \"retry\""), "{out}");
        assert!(out.contains("another word"), "{out}");
    }
}

/// Agents call wend in parallel, and each call updates the index.
#[test]
fn searches_at_the_same_time_all_update_the_index() {
    let home = tempfile::tempdir().unwrap();
    for i in 0..150 {
        let id = format!("{i:08}-1111-4111-8111-111111111111");
        session(home.path(), &id, "retry the webhook with a backoff");
    }
    let outputs: Vec<Output> = std::thread::scope(|s| {
        let runs: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    run(
                        home.path(),
                        &["search", "webhook", "--json", "--limit", "500"],
                    )
                })
            })
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    for out in outputs {
        assert!(out.status.success(), "{out:?}");
        assert!(out.stderr.is_empty(), "{out:?}");
        let hits: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(hits.as_array().unwrap().len(), 150);
    }
}

#[test]
fn a_team_named_without_an_equals_sign_is_not_searched_for() {
    let home = tempfile::tempdir().unwrap();
    let err = error(home.path(), &["search", "webhook", "--team", "acme"]);
    assert!(err.contains("--team=acme"), "{err}");
    // The query may follow the flag; this gets as far as the login.
    let err = error(home.path(), &["search", "--team", "webhook", "retry"]);
    assert!(err.contains("not logged in"), "{err}");
}

#[test]
fn a_session_id_with_wide_characters_is_shortened_whole() {
    let home = tempfile::tempdir().unwrap();
    session(home.path(), "sessiönölçüm", "retry the webhook");
    assert!(ok(home.path(), &[]).contains("wend show sessiönö"));
}

#[test]
fn a_deleted_transcript_is_read_not_resumed() {
    let home = tempfile::tempdir().unwrap();
    session(home.path(), ONE, "retry the webhook with a backoff");
    ok(home.path(), &["index"]);
    let path = format!("projects/-work-payments/{ONE}.jsonl");
    std::fs::remove_file(home.path().join(path)).unwrap();
    let out = run(home.path(), &["resume", "1111"]);
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(out.stdout.is_empty(), "{:?}", out.stdout);
    assert!(err.contains("wend show 11111111"), "{err}");
    assert!(!err.contains("--cloud"), "{err}");
    assert!(ok(home.path(), &["show", "1111"]).contains("with a backoff"));
    // With a login the copy in the cloud is the other way back.
    std::fs::write(home.path().join("credentials.json"), "{}").unwrap();
    let err = error(home.path(), &["resume", "1111", "--local"]);
    assert!(err.contains("wend resume --cloud 11111111"), "{err}");
    assert!(err.contains("wend show --local 11111111"), "{err}");
    assert!(ok(home.path(), &["show", "--local", "11111111"]).contains("with a backoff"));
}

#[test]
fn a_moved_or_packed_transcript_is_not_called_gone() {
    let home = tempfile::tempdir().unwrap();
    session(home.path(), ONE, "retry the webhook with a backoff");
    session(home.path(), TWO, "webhook signature is wrong");
    ok(home.path(), &["index"]);
    let projects = home.path().join("projects");
    let from = projects.join(format!("-work-payments/{ONE}.jsonl"));
    std::fs::create_dir_all(projects.join("-work-moved")).unwrap();
    std::fs::rename(&from, projects.join(format!("-work-moved/{ONE}.jsonl"))).unwrap();
    assert!(ok(home.path(), &["resume", ONE]).contains(ONE));
    // Packed by hand: wend does not index the .gz, but it is there.
    let plain = projects.join(format!("-work-payments/{TWO}.jsonl"));
    std::fs::rename(&plain, plain.with_extension("jsonl.gz")).unwrap();
    let out = run(home.path(), &["resume", TWO]);
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8(out.stderr).unwrap().contains("gunzip -k"));
}

#[test]
fn a_gone_folder_leaves_no_cd_in_the_resume_command() {
    let home = tempfile::tempdir().unwrap();
    session(home.path(), ONE, "retry the webhook with a backoff");
    let out = run(home.path(), &["resume", "1111"]);
    assert!(out.status.success(), "{out:?}");
    let line = String::from_utf8(out.stdout).unwrap();
    assert_eq!(line.trim(), format!("claude --resume {ONE}"));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("/work/payments no longer exists"), "{err}");
}

/// `CLAUDE_CONFIG_DIR` and `CODEX_HOME` move the agents' own folders; wend
/// looks where the agent was told to write. wend's own variables win.
#[test]
fn sessions_are_found_where_the_agents_were_told_to_keep_them() {
    let home = tempfile::tempdir().unwrap();
    let doctor = |vars: &[(&str, &Path)]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_wend"));
        cmd.arg("doctor")
            .stdin(Stdio::null())
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .env("WEND_CREDENTIALS", home.path().join("credentials.json"))
            .env("WEND_DB", home.path().join("index.db"))
            .env("WEND_OPENCODE_DB", home.path().join("none.db"));
        for name in [
            "WEND_PROJECTS",
            "WEND_CODEX_SESSIONS",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "WEND_TOKEN",
            "WEND_SERVER",
        ] {
            cmd.env_remove(name);
        }
        let out = cmd.envs(vars.iter().copied()).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        let dir = |label: &str| {
            let line = text.lines().find(|l| l.starts_with(label)).unwrap();
            Path::new(line[label.len()..].trim()).to_path_buf()
        };
        (dir("claude dir:"), dir("codex dir:"), text)
    };
    let at = |p: &str| home.path().join(p);

    let (claude, codex, _) = doctor(&[]);
    assert_eq!(claude, at(".claude").join("projects"));
    assert_eq!(codex, at(".codex").join("sessions"));

    // `session` writes below `projects`, so the home doubles as the folder.
    session(home.path(), ONE, "retry the webhook with a backoff");
    let (claude, codex, text) = doctor(&[
        ("CLAUDE_CONFIG_DIR", home.path()),
        ("CODEX_HOME", &at("my-codex")),
    ]);
    assert_eq!(claude, at("projects"));
    assert_eq!(codex, at("my-codex").join("sessions"));
    assert!(text.contains("sessions:     1 (claude 1)"), "{text}");

    let (claude, codex, _) = doctor(&[
        ("CLAUDE_CONFIG_DIR", home.path()),
        ("CODEX_HOME", &at("my-codex")),
        ("WEND_PROJECTS", &at("mine")),
        ("WEND_CODEX_SESSIONS", &at("mine-too")),
    ]);
    assert_eq!(claude, at("mine"));
    assert_eq!(codex, at("mine-too"));

    // Set to nothing is not set.
    let empty = Path::new("");
    let (claude, codex, _) = doctor(&[("CLAUDE_CONFIG_DIR", empty), ("CODEX_HOME", empty)]);
    assert_eq!(claude, at(".claude").join("projects"));
    assert_eq!(codex, at(".codex").join("sessions"));
}

#[test]
fn doctor_says_how_many_sessions_only_the_index_still_holds() {
    let home = tempfile::tempdir().unwrap();
    session(home.path(), ONE, "retry the webhook with a backoff");
    session(home.path(), TWO, "webhook signature is wrong");
    let opencode = home.path().join("opencode.db");
    let db = rusqlite::Connection::open(&opencode).unwrap();
    db.execute_batch(
        "CREATE TABLE session (id TEXT, directory TEXT, title TEXT, time_created INTEGER,
             time_updated INTEGER, time_compacting INTEGER);
         CREATE TABLE message (id TEXT, session_id TEXT, data TEXT, time_created INTEGER);
         CREATE TABLE part (id TEXT, message_id TEXT, data TEXT, time_created INTEGER);
         INSERT INTO session VALUES ('ses_kept', '/work', 'kept', 1, 1, NULL),
             ('ses_dropped', '/work', 'dropped', 2, 2, NULL);",
    )
    .unwrap();
    let doctor = || {
        let out = Command::new(env!("CARGO_BIN_EXE_wend"))
            .arg("doctor")
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .env("WEND_CREDENTIALS", home.path().join("credentials.json"))
            .env("WEND_PROJECTS", home.path().join("projects"))
            .env("WEND_CODEX_SESSIONS", home.path().join("codex"))
            .env("WEND_DB", home.path().join("index.db"))
            .env("WEND_OPENCODE_DB", &opencode)
            .env_remove("WEND_TOKEN")
            .env_remove("WEND_SERVER")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let file = |id: &str| {
        home.path()
            .join("projects")
            .join("-work-payments")
            .join(format!("{id}.jsonl"))
    };
    assert!(!doctor().contains("index only"));

    // Packed beside its path is still on disk.
    std::fs::rename(file(ONE), file(ONE).with_extension("jsonl.gz")).unwrap();
    assert!(!doctor().contains("index only"));

    std::fs::remove_file(file(TWO)).unwrap();
    let out = doctor();
    assert!(out.contains("index only:   1 session with"), "{out}");
    assert!(out.contains("the only local copy of it"), "{out}");

    db.execute("DELETE FROM session WHERE id='ses_dropped'", [])
        .unwrap();
    let out = doctor();
    assert!(out.contains("index only:   2 sessions with"), "{out}");
    // Nor is a command printed that opencode could not run. `error` names no
    // database, which is an uninstalled opencode: its sessions are gone too.
    let err = error(home.path(), &["resume", "ses_dropped"]);
    assert!(err.contains("opencode cannot reopen it"), "{err}");
}

/// `run` with a wend cloud login on `server`.
fn logged_in(home: &Path, args: &[&str], server: &str) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_wend"))
        .args(args)
        .current_dir(home)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("WEND_CREDENTIALS", home.join("credentials.json"))
        .env("WEND_PROJECTS", home.join("projects"))
        .env("WEND_CODEX_SESSIONS", home.join("codex"))
        .env("WEND_DB", home.join("index.db"))
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        .env("WEND_TOKEN", "t")
        .env("WEND_SERVER", server)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_session_gone_from_both_folders_it_was_in_is_asked_from_the_cloud() {
    let home = tempfile::tempdir().unwrap();
    session(home.path(), ONE, "retry the webhook with a backoff");
    ok(home.path(), &["index"]);
    let projects = home.path().join("projects");
    let first = projects.join("-work-payments").join(format!("{ONE}.jsonl"));
    let second = projects.join("-work-moved").join(format!("{ONE}.jsonl"));
    std::fs::create_dir_all(second.parent().unwrap()).unwrap();
    std::fs::rename(&first, &second).unwrap();
    ok(home.path(), &["index"]);
    let (server, seen) = fake_server(vec![("GET ", r#"401 {}"#.into())]);

    // Still in its second folder: this machine has it.
    let (ok_, out, err) = logged_in(home.path(), &["resume", "11111111"], &server);
    assert!(ok_ && out.contains(ONE), "{out}{err}");
    assert!(seen.lock().unwrap().is_empty());

    std::fs::remove_file(&second).unwrap();
    let (ok_, _, err) = logged_in(home.path(), &["resume", "11111111"], &server);
    assert!(!ok_ && err.contains("not authorized"), "{err}");
}

#[test]
fn a_deleted_transcript_the_cloud_does_not_have_is_read_from_the_index() {
    let home = tempfile::tempdir().unwrap();
    session(home.path(), ONE, "retry the webhook with a backoff");
    ok(home.path(), &["index"]);
    let file = home
        .path()
        .join("projects")
        .join("-work-payments")
        .join(format!("{ONE}.jsonl"));
    let no_copy = fake_server(vec![
        ("GET /v1/sessions/", r#"404 {"error":"no session"}"#.into()),
        (
            "GET /v1/teams",
            r#"{"me":"a@x.io","pending_for_me":[],"teams":[]}"#.into(),
        ),
    ]);

    // Packed beside its path is on this machine: the cloud is not asked.
    std::fs::rename(&file, file.with_extension("jsonl.gz")).unwrap();
    let (ok_, out, err) = logged_in(home.path(), &["show", "11111111"], &no_copy.0);
    assert!(ok_ && out.contains("retry the webhook"), "{out}{err}");
    assert!(no_copy.1.lock().unwrap().is_empty());

    std::fs::remove_file(file.with_extension("jsonl.gz")).unwrap();
    let (ok_, out, err) = logged_in(home.path(), &["show", "11111111"], &no_copy.0);
    assert!(ok_ && out.contains("retry the webhook"), "{out}{err}");
    assert_eq!(err, "");
    assert!(!no_copy.1.lock().unwrap().is_empty());

    let (ok_, out, err) = logged_in(home.path(), &["resume", "11111111"], &no_copy.0);
    assert!(!ok_ && out.is_empty(), "{out}{err}");
    assert!(err.contains("no longer on disk"), "{err}");
    assert!(err.contains("wend show --local 11111111"), "{err}");
    assert!(!err.contains("--cloud"), "{err}");

    // Anything but "no copy" is said, not papered over.
    let refused = fake_server(vec![("GET ", r#"401 {}"#.into())]);
    for (server, said) in [
        (refused.0.as_str(), "not authorized"),
        ("http://127.0.0.1:1", "unreachable"),
    ] {
        for cmd in ["show", "resume"] {
            let (ok_, out, err) = logged_in(home.path(), &[cmd, "11111111"], server);
            assert!(!ok_ && out.is_empty(), "{cmd}: {out}{err}");
            assert!(err.contains(said), "{cmd}: {err}");
        }
    }

    // Asked for the cloud by name, the answer is the cloud's.
    let (ok_, _, err) = logged_in(home.path(), &["show", "--cloud", "11111111"], &no_copy.0);
    assert!(!ok_, "{err}");
}

#[test]
fn resume_prints_no_command_for_a_codex_rollout_that_is_gone() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("codex").join("2026");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("rollout-2026-06-10T10-00-00-{ONE}.jsonl"));
    let lines = [
        serde_json::json!({"type":"session_meta","payload":{"session_id":ONE,"cwd":"/work"}}),
        serde_json::json!({"type":"response_item","timestamp":"2026-06-10T10:00:00.000Z",
            "payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"retry it"}]}}),
    ];
    std::fs::write(&file, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
    ok(home.path(), &["index"]);
    // Codex packs old rollouts: still on this machine.
    let packed = zstd::encode_all(&std::fs::read(&file).unwrap()[..], 0).unwrap();
    std::fs::write(file.with_extension("jsonl.zst"), packed).unwrap();
    std::fs::remove_file(&file).unwrap();
    assert!(ok(home.path(), &["resume", ONE]).contains("codex resume"));
    std::fs::remove_file(file.with_extension("jsonl.zst")).unwrap();
    let err = error(home.path(), &["resume", ONE]);
    assert!(err.contains("Codex cannot reopen it"), "{err}");
}
