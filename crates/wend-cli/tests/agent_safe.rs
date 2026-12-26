//! Commands that widen what is shared refuse to run without a person at a
//! terminal, and the plugin only pre-approves read-only wend commands.

use std::path::Path;
use std::process::{Command, Stdio};

const REFUSED: &str = "changes what you share";

/// Run `wend` with stdin not a terminal, everything pointed at `home`, and a
/// server that refuses connections (nothing can succeed past the guard).
fn wend(home: &Path, args: &[&str], allow: bool) -> (bool, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wend"));
    cmd.args(args)
        .current_dir(home)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("WEND_CREDENTIALS", home.join("wend/credentials.json"))
        .env("WEND_PROJECTS", home.join("projects"))
        .env("WEND_CODEX_SESSIONS", home.join("codex"))
        .env("WEND_DB", home.join("index.db"))
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        .env("WEND_TOKEN", "t")
        .env("WEND_SERVER", "http://127.0.0.1:9")
        .env_remove("WEND_ALLOW_NONINTERACTIVE");
    if allow {
        cmd.env("WEND_ALLOW_NONINTERACTIVE", "1");
    }
    let out = cmd.output().unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const ID: &str = "7242d5ee-3e5c-43aa-89e6-ce3b2754602c";

#[test]
fn widening_commands_refuse_without_a_terminal() {
    let home = tempfile::tempdir().unwrap();
    let guarded: &[&[&str]] = &[
        &["share", "--yes"],
        &["share", ID, "--yes"],
        &["team", "create", "core"],
        &["team", "add", "core", "a@b.io"],
        &["team", "accept"],
        &["team", "remove", "core", "a@b.io"],
        &["team", "delete", "core", "--yes"],
        &["offload", "--older-than", "30", "--yes"],
        &["login", "--enroll", "tok", "--server", "http://127.0.0.1:9"],
        &["devices", "add"],
        &["devices", "revoke", "5"],
        &["web", "--print"],
        &["resume", ID, "--team", "core", "--yes"],
    ];
    for args in guarded {
        let (ok, err) = wend(home.path(), args, false);
        assert!(!ok && err.contains(REFUSED), "{args:?}: {err}");
        assert!(!err.contains("WEND_ALLOW"), "{args:?}: {err}");
        // The explicit opt-in lets it past the guard (it then fails on the
        // unreachable server or the missing repository, not on the guard).
        let (_, err) = wend(home.path(), args, true);
        assert!(!err.contains(REFUSED), "{args:?}: {err}");
    }
    assert!(!home.path().join("wend/credentials.json").exists());
}

/// A server that answers the manifest with nothing synced yet and every
/// other request with `{}`. Returns its URL.
fn fake_server() -> String {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut request = String::new();
            let mut len = 0usize;
            let mut line = String::new();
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
            let reply = if request.starts_with("GET /v1/manifest") {
                r#"{"files":[],"tombstones":[]}"#
            } else {
                "{}"
            };
            let _ = write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    url
}

/// `wend sync --yes` against the fake server, stdin not a terminal.
fn sync_yes(home: &Path, server: &str, allow: bool) -> (bool, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wend"));
    cmd.args(["sync", "--yes"])
        .current_dir(home)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("WEND_CREDENTIALS", home.join("wend/credentials.json"))
        .env("WEND_PROJECTS", home.join("projects"))
        .env("WEND_CODEX_SESSIONS", home.join("codex"))
        .env("WEND_DB", home.join("index.db"))
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        .env("WEND_TOKEN", "t")
        .env("WEND_SERVER", server)
        .env_remove("WEND_ALLOW_NONINTERACTIVE");
    if allow {
        cmd.env("WEND_ALLOW_NONINTERACTIVE", "1");
    }
    let out = cmd.output().unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn sync_yes_consents_a_new_source_only_from_a_terminal() {
    let home = tempfile::tempdir().unwrap();
    let server = fake_server();
    let session = home.path().join("projects/-p");
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(
        session.join("7242d5ee-3e5c-43aa-89e6-ce3b2754602c.jsonl"),
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
    )
    .unwrap();
    let consent = home.path().join("wend/consent.json");

    // A source never consented: refused, nothing recorded, nothing named.
    let (ok, err) = sync_yes(home.path(), &server, false);
    assert!(
        !ok && err.contains("wend sync --yes changes what you share"),
        "{err}"
    );
    assert!(!err.contains("WEND_ALLOW"), "{err}");
    assert!(!consent.exists());

    // The explicit opt-in consents and uploads.
    let (ok, err) = sync_yes(home.path(), &server, true);
    assert!(ok, "{err}");
    assert!(std::fs::read_to_string(&consent)
        .unwrap()
        .contains("claude"));

    // Already consented: syncing without a terminal stays allowed.
    std::fs::write(
        session.join("11111111-2222-4333-8444-555555555555.jsonl"),
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"more\"}}\n",
    )
    .unwrap();
    let (ok, err) = sync_yes(home.path(), &server, false);
    assert!(ok && !err.contains(REFUSED), "{err}");
}

#[test]
fn narrowing_and_reading_commands_still_run_without_a_terminal() {
    let home = tempfile::tempdir().unwrap();
    for args in [
        &["team", "leave", "core"][..],
        &["team", "ls"],
        &["unshare", "x", "--team", "core"],
        &["offload", "--older-than", "30", "--dry-run"],
        &["search", "--team", "q"],
    ] {
        let (_, err) = wend(home.path(), args, false);
        assert!(!err.contains(REFUSED), "{args:?}: {err}");
    }
}

#[test]
fn the_plugin_pre_approves_only_read_only_wend_commands() {
    let plugin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin");
    let allowed = [
        "wend search *",
        "wend show *",
        "wend resume *",
        "wend tree",
        "wend tree *",
        "wend name *",
        "wend index *",
        "wend messages *",
        "wend search --local *",
        "wend why *",
        "wend team ls*",
    ];
    // A skill that may also run an interpreter could pass what it reads to
    // code, so it may only read this machine's own index.
    let local_only = ["wend index *", "wend messages *", "wend search --local *"];
    let interpreters = [
        "Bash(python",
        "Bash(uv run",
        "Bash(node",
        "Bash(bun",
        "Bash(deno",
    ];
    let mut seen = 0;
    let mut dirs = vec![plugin];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "md") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for line in text.lines().filter(|l| l.starts_with("allowed-tools:")) {
                seen += 1;
                assert!(!line.contains("Bash(wend *)"), "{}", path.display());
                let runs_code = interpreters.iter().any(|i| line.contains(i));
                for rule in line.split("Bash(").skip(1) {
                    let rule = rule.split(')').next().unwrap();
                    if rule.starts_with("wend") {
                        assert!(allowed.contains(&rule), "{}: {rule}", path.display());
                        assert!(
                            !runs_code || local_only.contains(&rule),
                            "{} runs code and allows {rule}",
                            path.display()
                        );
                    }
                }
            }
        }
    }
    assert!(seen >= 4, "found {seen} allowlists");
}

/// The share skill reaches a model as text only: it can run nothing, and
/// Claude Code never picks it by itself.
#[test]
fn the_share_skill_approves_no_command() {
    let plugin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin");
    let skill = std::fs::read_to_string(plugin.join("skills/share/SKILL.md")).unwrap();
    assert!(skill.contains("\ndisable-model-invocation: true\n"));
    assert!(!skill.contains("allowed-tools"));
}

/// An agent that pipes something into `wend share-hook` from its shell is
/// refused; every other command passes without a word.
#[cfg(unix)]
#[test]
fn an_agents_shell_may_not_answer_for_the_person() {
    use std::io::Write;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin/hooks/no-agent-share.sh");
    let run = |command: &str| {
        let mut child = Command::new(&script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = serde_json::json!({"tool_name":"Bash","tool_input":{"command":command}});
        write!(child.stdin.take().unwrap(), "{input}").unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    let refused = run("echo '{\"session_id\":\"x\"}' | wend share-hook");
    let refused: serde_json::Value = serde_json::from_str(&refused).unwrap();
    assert_eq!(refused["hookSpecificOutput"]["permissionDecision"], "deny");
    assert_eq!(run("wend search share"), "");
}

/// Typing /wend:share with no wend, or one from before `share-hook`, says what
/// to do instead of handing the request to the model.
#[cfg(unix)]
#[test]
fn a_missing_or_old_wend_is_said_to_the_person() {
    use std::os::unix::fs::PermissionsExt;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin/hooks/share.sh");
    let bin = tempfile::tempdir().unwrap();
    let run = || {
        let out = Command::new(&script)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.path().display()))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success());
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["decision"], "block");
        reply["reason"].as_str().unwrap().to_string()
    };
    assert!(run().contains("not installed"));
    let old = bin.path().join("wend");
    std::fs::write(&old, "#!/bin/sh\nexit 2\n").unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(run().contains("wend update"));
}
