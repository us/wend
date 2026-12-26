//! `wend index --include-compressed` through the real binary, on scratch
//! folders only.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const SESSION: &str = "5b0c2f7e-1111-4222-8333-444455556666";
const HINT: &str = "1 compressed transcript(s) (.jsonl.gz) not indexed";

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join("projects/-w-shop")).unwrap();
        Home(home)
    }

    fn plain(&self) -> PathBuf {
        self.0
            .path()
            .join(format!("projects/-w-shop/{SESSION}.jsonl"))
    }

    fn gz(&self) -> PathBuf {
        self.plain().with_extension("jsonl.gz")
    }

    fn wend(&self, args: &[&str]) -> String {
        let out = self.output(args);
        assert!(out.status.success(), "wend {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn output(&self, args: &[&str]) -> Output {
        let home = self.0.path();
        Command::new(env!("CARGO_BIN_EXE_wend"))
            .args(args)
            .stdin(Stdio::null())
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("CODEX_HOME", home.join("codex-home"))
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

    fn hits(&self) -> Vec<String> {
        let out = self.wend(&["search", "kafka", "--json"]);
        serde_json::from_str::<Vec<serde_json::Value>>(&out)
            .unwrap()
            .iter()
            .map(|h| format!("{} {}", h["session_id"], h["title"]).replace('"', ""))
            .collect()
    }
}

fn transcript() -> String {
    (0..200)
        .map(|i| {
            format!(
                "{{\"type\":\"user\",\"uuid\":\"u{i}\",\"parentUuid\":null,\"cwd\":\"/w/shop\",\
                 \"timestamp\":\"2026-11-01T10:00:00.000Z\",\
                 \"message\":{{\"role\":\"user\",\"content\":\"move the kafka consumer {i}\"}}}}\n"
            )
        })
        .collect()
}

fn gzip(path: &Path, text: &str) -> Vec<u8> {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(text.as_bytes()).unwrap();
    let bytes = enc.finish().unwrap();
    std::fs::write(path, &bytes).unwrap();
    bytes
}

#[test]
fn compressed_transcripts_are_indexed_on_request_only() {
    let h = Home::new();
    let before = gzip(&h.gz(), &transcript());
    assert!(h.wend(&["index"]).contains(HINT));
    assert!(h.hits().is_empty());

    let out = h.wend(&["index", "--include-compressed"]);
    assert!(!out.contains("not indexed"), "{out}");
    assert_eq!(h.hits().len(), 1);
    assert!(h.hits()[0].starts_with(SESSION));
    // Later runs keep it and say nothing about it.
    let out = h.wend(&["index"]);
    assert!(!out.contains("not indexed"), "{out}");
    assert_eq!(h.hits().len(), 1);
    // The file itself is only read.
    assert_eq!(std::fs::read(h.gz()).unwrap(), before);

    let out = h.output(&["resume", SESSION]);
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("gunzip -k"), "{err}");
}

#[test]
fn compressing_an_indexed_transcript_keeps_one_session_and_its_name() {
    let h = Home::new();
    std::fs::write(h.plain(), transcript()).unwrap();
    h.wend(&["index"]);
    h.wend(&["name", SESSION, "Queue move"]);
    let mtime = std::fs::metadata(h.plain()).unwrap().modified().unwrap();

    // Both files: the plain one counts.
    gzip(&h.gz(), &transcript());
    let out = h.wend(&["index", "--include-compressed"]);
    assert!(out.contains("indexed 1 session(s)"), "{out}");

    std::fs::remove_file(h.plain()).unwrap();
    let out = h.wend(&["index"]);
    assert!(!out.contains("not indexed"), "still in the index: {out}");
    h.wend(&["index", "--include-compressed"]);
    assert_eq!(h.hits(), vec![format!("{SESSION} Queue move")]);

    // Unpacked again, with the time and size it had at first.
    std::fs::remove_file(h.gz()).unwrap();
    std::fs::write(h.plain(), transcript()).unwrap();
    std::fs::File::options()
        .write(true)
        .open(h.plain())
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let out = h.wend(&["index", "--incremental"]);
    assert!(out.contains("indexed 1 session(s)"), "{out}");
    assert_eq!(h.hits(), vec![format!("{SESSION} Queue move")]);
    let err = String::from_utf8(h.output(&["resume", SESSION]).stderr).unwrap();
    assert!(!err.contains("gunzip"), "{err}");
}

#[test]
fn the_hint_for_subagents_names_a_command_that_adds_them() {
    let h = Home::new();
    let dir = h.plain().with_extension("").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    gzip(&dir.join("agent-a1.jsonl.gz"), &transcript());
    let out = h.wend(&["index", "--include-subagents"]);
    let hint = out.lines().find(|l| l.contains(HINT)).expect(&out);
    let args: Vec<&str> = hint.split("wend ").nth(1).unwrap().split(' ').collect();
    let out = h.wend(&args);
    assert!(out.contains("indexed 1 session(s)"), "{out}");
}

#[test]
fn a_damaged_file_never_replaces_what_the_index_holds() {
    let h = Home::new();
    std::fs::write(h.plain(), transcript()).unwrap();
    h.wend(&["index"]);
    let count = |h: &Home| h.wend(&["show", SESSION, "--count"]);
    let whole = count(&h);

    let bytes = gzip(&h.gz(), &transcript());
    std::fs::write(h.gz(), &bytes[..bytes.len() / 2]).unwrap();
    std::fs::remove_file(h.plain()).unwrap();
    let out = h.wend(&["index", "--include-compressed"]);
    assert!(out.contains("1 file(s) could not be read"), "{out}");
    assert_eq!(count(&h), whole);
}
