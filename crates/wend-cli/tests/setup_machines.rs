//! `wend setup` past the agents: the login, the machines from the SSH config
//! and the uploads. A stand-in `ssh` runs the real script in a second scratch
//! home, against a fake wend cloud. No real machine, agent or home is touched.
#![cfg(unix)]

mod common;

use common::{fake_server, Seen};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

struct World {
    tmp: tempfile::TempDir,
    server: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Homes `here` and `there` with one Codex session each, and an `ssh` that
/// reaches `web` and `db` (both are `there`), but not `gone`.
fn world() -> World {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for home in ["here", "there"] {
        let codex = root.join(home).join(".codex/sessions/2026/01/02");
        std::fs::create_dir_all(&codex).unwrap();
        std::fs::write(
            codex.join("rollout-2026-01-02T03-04-05-0199aaaa-bbbb-7ccc-8ddd-eeeeffff0001.jsonl"),
            format!("{{\"timestamp\":\"2026-01-02T03:04:05Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"0199aaaa-bbbb-7ccc-8ddd-eeeeffff0001\",\"cwd\":\"/w/{home}\"}}}}\n"),
        )
        .unwrap();
        std::fs::create_dir(root.join(home).join("bin")).unwrap();
    }
    std::fs::create_dir(root.join("here/.ssh")).unwrap();
    std::fs::write(
        root.join("here/.ssh/config"),
        "Host web\nHost web2\nHost db\nHost gone\nHost win\nHost twin-a twin-b\nHost code\nHost *\n  ForwardAgent yes\n",
    )
    .unwrap();
    // The other machine has this very wend, so nothing is downloaded.
    let wend = env!("CARGO_BIN_EXE_wend");
    std::os::unix::fs::symlink(wend, root.join("there/bin/wend")).unwrap();
    // Its login shell is noisy and is what knows the PATH.
    script(
        &root.join("there/bin/noisy"),
        "#!/bin/sh\necho welcome\nsleep 20 &\nPATH=\"$HOME/bin:/usr/bin:/bin\"\nexport PATH\nshift\neval \"$1\"\n",
    );
    script(
        &root.join("here/bin/ssh"),
        &format!(
            r#"#!/bin/sh
if [ "$1" = -G ]; then
  user=us; [ "$2" = code ] && user=git
  host=$2; jump=none
  case $2 in twin*) host=twin; jump=$2 ;; web2) host=web ;; esac
  printf 'user %s\nhostname %s.lan\nport 22\nproxyjump %s\n' "$user" "$host" "$jump"
  exit
fi
echo "$*" >>'{root}/ssh.log'
while [ "$1" != -- ]; do shift; done
[ "$2" != gone ] || {{ echo 'ssh: connect to host gone.lan port 22: Operation timed out' >&2; exit 255; }}
[ "$2" != win ] || {{ printf "'sh' is not recognized as an internal or external command,\\r\\noperable program or batch file.\\r\\n" >&2; exit 1; }}
shift 2
printf 'motd from .bashrc'
# Another login in the environment there: not the one it is connected to.
exec env -i WEND_TOKEN=theirs WEND_SERVER=http://127.0.0.1:9 HOME='{root}/there' SHELL='{root}/there/bin/noisy' PATH=/usr/bin:/bin \
  WEND_CREDENTIALS='{root}/there/credentials.json' WEND_DB='{root}/there/index.db' \
  WEND_OPENCODE_DB='{root}/there/none.db' "$@"
"#,
            root = root.display()
        ),
    );
    let (server, seen) = fake_server(vec![
        (
            "POST /v1/devices/enroll-token",
            r#"{"token":"wend_enr_forweb"}"#.into(),
        ),
        (
            "POST /v1/enroll",
            r#"{"device_id":7,"token":"wend_dev_t","email":"ada@x.io"}"#.into(),
        ),
        (
            "GET /v1/devices",
            r#"{"devices":[{"id":7,"name":"there"}]}"#.into(),
        ),
        ("GET /v1/manifest", r#"{"files":[],"tombstones":[]}"#.into()),
        ("PUT ", r#"{"received_hash":"{hash}"}"#.into()),
        ("POST /v1/upload", r#"{"received_hash":"{hash}"}"#.into()),
    ]);
    World { tmp, server, seen }
}

impl World {
    fn path(&self, p: &str) -> PathBuf {
        self.tmp.path().join(p)
    }

    /// `wend setup` with what the person types, one answer per line.
    fn setup(&self, typed: &str, env: &[(&str, &str)]) -> (bool, String) {
        let here = self.path("here");
        let mut child = Command::new(env!("CARGO_BIN_EXE_wend"))
            .args(["setup", "--yes"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_clear()
            .env("HOME", &here)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", here.join("bin").display()),
            )
            .env("WEND_CREDENTIALS", here.join("credentials.json"))
            .env("WEND_DB", here.join("index.db"))
            .env("WEND_OPENCODE_DB", here.join("none.db"))
            .env("WEND_ENROLL_SERVER", &self.server)
            .env("WEND_ALLOW_NONINTERACTIVE", "1")
            .envs(env.iter().copied())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(typed.as_bytes()).unwrap();
        drop(stdin);
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        (out.status.success(), text)
    }

    fn asked(&self, line: &str) -> usize {
        let seen = self.seen.lock().unwrap();
        seen.iter().filter(|s| s.line.starts_with(line)).count()
    }

    fn uploads(&self) -> usize {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .filter(|s| s.headers.contains("x-wend-hash: "))
            .count()
    }

    fn ssh_log(&self) -> String {
        std::fs::read_to_string(self.path("ssh.log")).unwrap_or_default()
    }
}

#[test]
fn enter_at_every_question_connects_and_contacts_nothing() {
    let w = world();
    let (ok, out) = w.setup("\n", &[]);
    assert!(ok && out.contains("Not connected."), "{out}");
    assert!(!out.contains("~/.ssh/config"), "{out}");
    assert_eq!(w.seen.lock().unwrap().len(), 0);

    // Connected, but no machine picked and no upload wanted.
    let (ok, out) = w.setup("\n\n", &[("WEND_ENROLL_TOKEN", "wend_enr_x")]);
    assert!(ok && out.contains("logged in as ada@x.io"), "{out}");
    // A second name of one machine is left out, two jump hosts are not.
    assert!(!out.contains("web2") && out.contains("twin-a") && out.contains("twin-b"));
    assert!(
        out.contains("us@web.lan") && !out.contains("code.lan"),
        "{out}"
    );
    assert!(w.ssh_log().is_empty(), "{}", w.ssh_log());
    assert_eq!(w.uploads(), 0);
    assert_eq!(w.asked("POST /v1/enroll"), 1);
}

#[test]
fn a_picked_machine_is_set_up_and_a_failed_one_does_not_stop_it() {
    let w = world();
    // A wrong name asks again; the invite may be the whole link.
    let (ok, out) = w.setup(
        "https://wend.usxperiments.com/start#wend_enr_x\n9\ngone win web\n\n",
        &[],
    );
    assert!(!ok, "{out}");
    assert!(out.contains("There is no 9 in the list."), "{out}");
    assert!(
        out.contains("gone: not set up. ssh: connect to host gone.lan port 22"),
        "{out}"
    );
    assert!(out.contains("win: not set up. It runs Windows"), "{out}");
    assert!(out.contains("web: ready.\n"), "{out}");
    assert!(out.contains("  logged in as ada@x.io"), "{out}");
    assert!(!out.contains("motd"), "{out}");
    let creds = std::fs::read_to_string(w.path("there/credentials.json")).unwrap();
    assert!(creds.contains(&w.server), "{creds}");
    assert!(w.path("there/.agents/skills/wend-share/SKILL.md").is_file());
    assert_eq!(w.uploads(), 0, "no yes, no upload");

    // One token per machine reached, never where others could read it.
    assert_eq!(w.asked("POST /v1/devices/enroll-token"), 1);
    assert!(!w.ssh_log().contains("wend_enr") && !out.contains("wend_enr"));

    // Again: it is on the account already, so it keeps its login.
    let (ok, out) = w.setup("web\n\n", &[]);
    assert!(ok && out.contains("web: ready."), "{out}");
    assert_eq!(w.asked("POST /v1/devices/enroll-token"), 1);
}

#[test]
fn a_yes_uploads_from_both() {
    let w = world();
    let (ok, out) = w.setup("web\nyes\n", &[("WEND_ENROLL_TOKEN", "wend_enr_x")]);
    assert!(
        out.contains("web: ready. Its sessions are uploading."),
        "{out}"
    );
    assert!(ok, "{out}");
    // The one over SSH goes on by itself.
    for _ in 0..100 {
        if w.uploads() == 2 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let log = std::fs::read_dir(w.path("there")).unwrap().count();
    panic!("{} uploads ({log} entries there): {out}", w.uploads());
}

#[test]
fn a_machine_on_another_account_is_left_alone() {
    let w = world();
    let theirs = format!(
        r#"{{"server":"{}","device_id":99,"token":"wend_dev_theirs"}}"#,
        w.server
    );
    std::fs::write(w.path("there/credentials.json"), &theirs).unwrap();
    let (ok, out) = w.setup("web\nyes\n", &[("WEND_ENROLL_TOKEN", "wend_enr_x")]);
    assert!(!ok && out.contains("connected to another account"), "{out}");
    let now = std::fs::read_to_string(w.path("there/credentials.json")).unwrap();
    assert_eq!(now, theirs);
    assert!(!w.path("there/.agents").exists());
    assert_eq!(w.asked("POST /v1/devices/enroll-token"), 0);
    assert_eq!(w.uploads(), 1, "only this machine");
}

#[test]
fn a_login_that_cannot_be_read_is_not_written_over() {
    let w = world();
    std::fs::write(w.path("there/credentials.json"), "{").unwrap();
    let (ok, out) = w.setup("web\n\n", &[("WEND_ENROLL_TOKEN", "wend_enr_x")]);
    assert!(!ok && out.contains("web: not set up."), "{out}");
    let now = std::fs::read_to_string(w.path("there/credentials.json")).unwrap();
    assert_eq!(now, "{");
    assert_eq!(w.asked("POST /v1/devices/enroll-token"), 0);
}
