//! A project folder that is a link to another one, through the real binary, on
//! scratch folders only.
#![cfg(unix)]

use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Stdio};

const SESSION: &str = "5b0c2f7e-1111-4222-8333-444455556666";

fn wend(home: &Path, cwd: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_wend"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .env("HOME", home)
        .env("CODEX_HOME", home.join("codex-home"))
        .env("WEND_CREDENTIALS", home.join("credentials.json"))
        .env("WEND_PROJECTS", home.join("projects"))
        .env("WEND_CODEX_SESSIONS", home.join("codex"))
        .env("WEND_DB", home.join("index.db"))
        .env("WEND_OPENCODE_DB", home.join("none.db"))
        .env_remove("WEND_TOKEN")
        .env_remove("WEND_SERVER")
        .output()
        .unwrap();
    assert!(out.status.success(), "wend {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn write(dir: &Path, cwd: &Path) {
    let line = |uuid: &str| {
        format!(
            "{{\"type\":\"user\",\"uuid\":\"{uuid}\",\"cwd\":\"{}\",\
             \"timestamp\":\"2026-11-01T10:00:00.000Z\",\
             \"message\":{{\"role\":\"user\",\"content\":\"move the kafka consumer\"}}}}\n",
            cwd.display()
        )
    };
    let sub = dir.join(SESSION).join("subagents");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(dir.join(format!("{SESSION}.jsonl")), line("u1")).unwrap();
    std::fs::write(sub.join("agent-a1.jsonl"), line("s1")).unwrap();
}

fn hits(home: &Path) -> usize {
    let out = wend(home, home, &["search", "kafka", "--json"]);
    serde_json::from_str::<Vec<serde_json::Value>>(&out)
        .unwrap()
        .len()
}

#[test]
fn a_linked_project_folder_is_read_once() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let (shop, old) = (home.join("shop"), home.join("old-shop"));
    std::fs::create_dir_all(&shop).unwrap();
    symlink(&shop, &old).unwrap();
    let projects = home.join("projects");
    let real = projects.join("-w-shop");
    // Sorts before the folder it points to.
    let link = projects.join("-a-old-shop");
    write(&real, &shop);
    // Two copies first: what the index of a wend that followed the link holds.
    write(&link, &shop);
    wend(home, home, &["index", "--include-subagents"]);
    let start = wend(home, home, &[]);
    assert!(start.starts_with("4 sessions on this machine"), "{start}");
    // The user's name, on the row that is about to go.
    let mut store = wend_core::store::Store::open(&home.join("index.db")).unwrap();
    let at = link.join(format!("{SESSION}.jsonl"));
    let pk = store
        .all_sessions()
        .unwrap()
        .iter()
        .find(|s| store.session_file_path(s.pk).unwrap().as_deref() == at.to_str())
        .unwrap()
        .pk;
    store.set_custom_title(pk, "Queue move").unwrap();
    drop(store);

    std::fs::remove_dir_all(&link).unwrap();
    symlink("-w-shop", &link).unwrap();
    symlink("nowhere", projects.join("-nowhere")).unwrap();
    symlink("-self", projects.join("-self")).unwrap();

    // One session and one subagent, and the next command already says so.
    assert_eq!(hits(home), 2);
    let found = wend(home, home, &["search", "kafka", "--json"]);
    assert!(!found.contains("-a-old-shop"), "{found}");
    let start = wend(home, home, &[]);
    assert!(start.starts_with("2 sessions on this machine"), "{start}");
    assert!(start.contains("Queue move"), "{start}");
    wend(home, home, &["index", "--include-subagents"]);
    assert_eq!(hits(home), 2);
    for cwd in [&shop, &old] {
        let out = wend(home, cwd, &["resume", SESSION]);
        assert!(out.contains("claude --resume"), "{out}");
    }

    // A deleted transcript keeps its row: the index has the only copy.
    std::fs::remove_file(real.join(format!("{SESSION}.jsonl"))).unwrap();
    assert_eq!(hits(home), 2);
}

#[test]
fn a_double_with_a_name_of_its_own_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let shop = home.join("shop");
    std::fs::create_dir_all(&shop).unwrap();
    let projects = home.join("projects");
    let link = projects.join("-a-old-shop");
    write(&projects.join("-w-shop"), &shop);
    write(&link, &shop);
    wend(home, home, &["index"]);
    let mut store = wend_core::store::Store::open(&home.join("index.db")).unwrap();
    for (n, s) in store.all_sessions().unwrap().iter().enumerate() {
        store.set_custom_title(s.pk, &format!("Name {n}")).unwrap();
    }
    drop(store);
    std::fs::remove_dir_all(&link).unwrap();
    symlink("-w-shop", &link).unwrap();
    let start = wend(home, home, &[]);
    assert!(
        start.contains("Name 0") && start.contains("Name 1"),
        "{start}"
    );
}
