//! `wend setup` on a scratch home with a stand-in `claude` on PATH.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// A `claude` that logs what it is asked and says `list` for `plugin list`.
fn home(list: &str, marketplace_add: &str) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    std::fs::create_dir(home.path().join(".codex")).unwrap();
    let log = home.path().join("log");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >>'{}'\ncase \"$*\" in\n  'plugin list') echo '{list}' ;;\n  'plugin marketplace add us/wend') {marketplace_add} ;;\nesac\n",
        log.display()
    );
    let claude = bin.join("claude");
    std::fs::write(&claude, script).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    home
}

fn setup(home: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_wend"))
        .arg("setup")
        .args(args)
        .stdin(Stdio::null())
        .env_clear()
        .env("HOME", home)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", home.join("bin").display()),
        )
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        .output()
        .unwrap();
    let log = std::fs::read_to_string(home.join("log")).unwrap_or_default();
    let _ = std::fs::remove_file(home.join("log"));
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        log,
    )
}

#[test]
fn nothing_is_added_without_a_yes() {
    let home = home("none", "true");
    let (ok, out, log) = setup(home.path(), &[]);
    assert!(
        ok && out.contains("Nothing added. `wend setup --yes` adds it."),
        "{out}"
    );
    assert!(
        out.contains("Claude Code: the wend plugin")
            && out.contains("Codex: wend-why and wend-share")
    );
    assert_eq!(log, "plugin list\n");
    assert!(!home.path().join(".agents").exists());
}

#[test]
fn yes_adds_the_plugin_and_the_skills_and_a_second_run_updates() {
    let home = home("none", "true");
    let (ok, out, log) = setup(home.path(), &["--yes"]);
    assert!(ok, "{out}");
    assert_eq!(
        log,
        "plugin list\nplugin marketplace add us/wend\nplugin install wend@wend\n"
    );
    let skill = home.path().join(".agents/skills/wend-share/SKILL.md");
    assert!(std::fs::read_to_string(&skill)
        .unwrap()
        .contains("name: wend-share"));

    let again = self::home("wend@wend", "true");
    std::fs::create_dir_all(again.path().join(".agents")).unwrap();
    // What is there already is updated without a question.
    let (ok, out, log) = setup(again.path(), &[]);
    assert!(ok && out.contains("the wend plugin is up to date"), "{out}");
    assert_eq!(
        log,
        "plugin list\nplugin marketplace update wend\nplugin update wend@wend\n"
    );
}

#[test]
fn one_agent_that_fails_does_not_stop_the_other() {
    // The marketplace is known already and cannot be added again.
    let known = home("none", "echo already added; exit 1");
    let (ok, _, log) = setup(known.path(), &["--yes"]);
    assert!(ok && log.contains("plugin marketplace update wend\nplugin install wend@wend"));

    let broken = home("none", "true");
    let claude = broken.path().join("bin/claude");
    std::fs::write(&claude, "#!/bin/sh\necho no network >&2\nexit 1\n").unwrap();
    let (ok, out, _) = setup(broken.path(), &["--yes"]);
    assert!(
        !ok && out.contains("that did not work: no network"),
        "{out}"
    );
    assert!(out.contains("claude plugin install wend@wend"));
    assert!(broken
        .path()
        .join(".agents/skills/wend-why/SKILL.md")
        .exists());
}
