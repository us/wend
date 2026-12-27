//! The part of `wend setup` for the person's other machines. The names come
//! from their SSH config, they pick, and the system's own `ssh` does the
//! rest: wend never sees a password or a key. On the picked machine a short
//! script (`remote.sh`) installs wend and starts `wend setup-remote`, which
//! talks to this side over the same connection. The one-time token goes
//! through it, never through an argument, a file or the screen.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::cloud::{self, Client};
use crate::render::safe;

const SCRIPT: &str = include_str!("remote.sh");
const INSTALLER: &str = include_str!("../../../install.sh");

/// Starts the one line `wend setup-remote` says to the other side.
const MARK: &str = "wend-setup:";

/// What `wend setup-remote` says first: the login that machine has, if any.
#[derive(Serialize, Deserialize, Default)]
struct Hello {
    server: Option<String>,
    device_id: Option<i64>,
}

/// What it gets back. No answer at all: it changes nothing more.
#[derive(Serialize, Deserialize)]
struct Answer {
    /// Server and one-time token, unless that machine is connected already.
    enroll: Option<(String, String)>,
    upload: bool,
}

/// A machine from the SSH config, as `ssh` itself resolves it.
pub struct Machine {
    pub name: String,
    target: String,
}

// ---------- the list ----------

/// The machines the SSH config names. Nothing is contacted: `ssh -G` only
/// reads the config. Git hosts and second names of one machine are left out.
pub fn list(home: &Path, ssh: &Path) -> Vec<Machine> {
    let folder = home.join(".ssh");
    let mut names = Vec::new();
    host_names(&folder.join("config"), &folder, home, 0, &mut names);
    let mut seen = HashSet::new();
    names
        .into_iter()
        .filter_map(|name| {
            let out = Command::new(ssh)
                .args(["-G", &name])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            let resolved = String::from_utf8_lossy(&out.stdout);
            let target = target(&resolved)?;
            // One address behind two jump hosts is two machines.
            let route: Vec<String> = resolved
                .lines()
                .filter(|l| l.starts_with("proxyjump ") || l.starts_with("proxycommand "))
                .map(str::to_string)
                .collect();
            seen.insert((target.clone(), route))
                .then_some(Machine { name, target })
        })
        .collect()
}

/// `user@host`, with the port when it is not 22, from what `ssh -G` prints.
fn target(resolved: &str) -> Option<String> {
    let get = |key: &str| {
        resolved.lines().find_map(|l| {
            let (k, v) = l.split_once(' ')?;
            (k == key).then_some(v.trim())
        })
    };
    let (user, host) = (get("user")?, get("hostname")?);
    if user == "git" || matches!(host, "github.com" | "gitlab.com" | "bitbucket.org") {
        return None;
    }
    Some(match get("port") {
        None | Some("22") => format!("{user}@{host}"),
        Some(port) => format!("{user}@{host}:{port}"),
    })
}

/// The `Host` names of one config file and the files it includes. Patterns
/// are rules, not machines.
fn host_names(file: &Path, folder: &Path, home: &Path, depth: u8, names: &mut Vec<String>) {
    // The same limit as ssh, which also ends a file that includes itself.
    if depth > 16 {
        return;
    }
    let Ok(text) = std::fs::read_to_string(file) else {
        return;
    };
    for line in text.lines() {
        let words = words(line);
        let Some((key, values)) = words.split_first() else {
            continue;
        };
        if key.eq_ignore_ascii_case("host") {
            for v in values {
                // A leading dash would reach ssh as an option.
                let plain = !v.starts_with('-') && !v.contains(['*', '?', '!']);
                if plain && !names.contains(v) {
                    names.push(v.clone());
                }
            }
        } else if key.eq_ignore_ascii_case("include") {
            for v in values {
                for f in included(v, folder, home) {
                    host_names(&f, folder, home, depth + 1, names);
                }
            }
        }
    }
}

/// A config line as words: `Key value`, `Key=value`, double quotes, comments.
fn words(line: &str) -> Vec<String> {
    let line = line.trim();
    if line.starts_with('#') {
        return Vec::new();
    }
    let line = match line.split_once('=') {
        Some((key, rest)) if !key.trim_end().contains([' ', '\t']) => format!("{key} {rest}"),
        _ => line.to_string(),
    };
    let (mut words, mut word, mut quoted) = (Vec::new(), String::new(), false);
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            '#' if word.is_empty() && !quoted => return words,
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// The files an `Include` names: below `~/.ssh` unless absolute, with `*` in
/// the file name.
fn included(pattern: &str, folder: &Path, home: &Path) -> Vec<PathBuf> {
    let path = match pattern.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => folder.join(pattern),
    };
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let Some((before, after)) = name.split_once('*') else {
        return vec![path];
    };
    let entries = path.parent().and_then(|p| std::fs::read_dir(p).ok());
    let mut files: Vec<PathBuf> = entries
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.len() >= before.len() + after.len()
                && n.starts_with(before)
                && n.ends_with(after)
                && !n.starts_with('.')
        })
        .map(|e| e.path())
        .collect();
    files.sort();
    files
}

// ---------- the choice ----------

/// Asks which of `machines` to set up. Enter is none.
pub fn pick(machines: Vec<Machine>) -> Vec<Machine> {
    println!("\nYour other machines, from ~/.ssh/config:");
    let width = machines
        .iter()
        .map(|m| m.name.chars().count())
        .max()
        .unwrap_or(0);
    for (i, m) in machines.iter().enumerate() {
        println!(
            "  {:>2}  {:<width$}  {}",
            i + 1,
            safe(&m.name),
            safe(&m.target)
        );
    }
    println!("wend can install itself there, add itself to their agents and connect them.");
    let names: Vec<&str> = machines.iter().map(|m| m.name.as_str()).collect();
    let chosen = loop {
        let line = cloud::ask("Which ones? Numbers, names or all, Enter for none: ");
        match choose(&line, &names) {
            Ok(chosen) => break chosen,
            Err(word) => println!("There is no {} in the list.", safe(&word)),
        }
    };
    machines
        .into_iter()
        .enumerate()
        .filter_map(|(i, m)| chosen.contains(&i).then_some(m))
        .collect()
}

/// `1 3`, `1,3`, `2-4`, names, `all`. The word that fits nothing is the error.
fn choose(line: &str, names: &[&str]) -> std::result::Result<HashSet<usize>, String> {
    let number = |w: &str| {
        let n: usize = w.parse().ok()?;
        (1..=names.len()).contains(&n).then(|| n - 1)
    };
    let mut chosen = HashSet::new();
    for word in line.split([' ', '\t', ',']).filter(|w| !w.is_empty()) {
        if let Some(i) = names.iter().position(|n| *n == word) {
            chosen.insert(i);
        } else if word.eq_ignore_ascii_case("all") {
            chosen.extend(0..names.len());
        } else if let Some(i) = number(word) {
            chosen.insert(i);
        } else {
            let range = word
                .split_once('-')
                .and_then(|(a, b)| Some(number(a)?..=number(b)?))
                .filter(|r| !r.is_empty());
            chosen.extend(range.ok_or(word)?);
        }
    }
    Ok(chosen)
}

// ---------- this side ----------

/// Sets up each machine in turn. One that fails does not stop the others.
pub fn set_up(ssh: &Path, client: &Client, machines: &[Machine], upload: bool) -> Result<()> {
    let mut failed = Vec::new();
    for m in machines {
        let name = safe(&m.name);
        println!("\n{name}: setting up...");
        match set_up_one(ssh, client, m, upload) {
            Ok(()) if upload => println!("{name}: ready. Its sessions are uploading."),
            Ok(()) => println!("{name}: ready."),
            Err(e) => {
                println!("{name}: not set up. {}", safe(&format!("{e:#}")));
                failed.push(name);
            }
        }
    }
    if !failed.is_empty() {
        bail!(
            "not set up: {}. `wend setup` tries again",
            failed.join(", ")
        );
    }
    Ok(())
}

fn set_up_one(ssh: &Path, client: &Client, machine: &Machine, upload: bool) -> Result<()> {
    let mut child = Command::new(ssh)
        .args([
            "-T",
            "-a",
            "-x",
            "-o",
            "ClearAllForwardings=yes",
            "-o",
            "RemoteCommand=none",
            "-o",
            "ConnectTimeout=10",
            // A master left behind would keep our end of stderr open.
            "-o",
            "ControlMaster=no",
            "-o",
            "ServerAliveInterval=15",
            // Banners would hide the line that says what went wrong.
            "-o",
            "LogLevel=ERROR",
            "--",
            &machine.name,
            "sh",
            "-s",
            env!("CARGO_PKG_VERSION"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("ssh did not start")?;
    let mut stderr = child.stderr.take().context("no stderr")?;
    let said = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let mut stdin = child.stdin.take().context("no stdin")?;
    let stdout = BufReader::new(child.stdout.take().context("no stdout")?);

    // A connection that ends early is told by its exit status below.
    let _ = stdin.write_all(SCRIPT.replace("@INSTALL_SH@", INSTALLER).as_bytes());
    let talked = talk(stdout, stdin, client, upload);
    if talked.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let said = said.join().unwrap_or_default();
    if talked? && status.success() {
        return Ok(());
    }
    // cmd.exe and PowerShell, neither of which has an `sh`.
    if said.contains("not recognized as an internal or external command")
        || said.contains("CommandNotFoundException")
    {
        bail!("It runs Windows: run the install command on that machine itself.");
    }
    let last = said.lines().rev().find(|l| !l.trim().is_empty());
    let last = last.unwrap_or("The connection ended early.").trim();
    bail!("{last}")
}

/// Answers the other wend and shows what it says after that. False when it
/// never spoke.
fn talk(
    stdout: impl BufRead,
    mut stdin: impl Write,
    client: &Client,
    upload: bool,
) -> Result<bool> {
    let mut met = false;
    for line in stdout.split(b'\n') {
        let line = String::from_utf8_lossy(&line?).into_owned();
        if met {
            println!("  {}", safe(line.trim_end()));
        } else if let Some(hello) = line.strip_prefix(MARK) {
            let hello: Hello = serde_json::from_str(hello).context("unexpected answer")?;
            let answer = Answer {
                enroll: enroll_for(&hello, client)?,
                upload,
            };
            writeln!(stdin, "{}", serde_json::to_string(&answer)?)?;
            stdin.flush()?;
            met = true;
        }
        // Anything before that is the login shell talking.
    }
    Ok(met)
}

/// A token for a machine that has no login. One on this account keeps the
/// login it has; one on another account is left alone.
fn enroll_for(hello: &Hello, client: &Client) -> Result<Option<(String, String)>> {
    let Some(id) = hello.device_id else {
        let token = crate::web::mint(client, "wend setup")?;
        return Ok(Some((client.server.clone(), token)));
    };
    let same = hello.server.as_deref() == Some(client.server.as_str());
    if same && crate::web::device_ids(client, "wend setup")?.contains(&id) {
        return Ok(None);
    }
    Err(anyhow!(
        "wend there is connected to another account, so its login was not changed. To move it, run `wend logout` there first."
    ))
}

// ---------- the other side ----------

/// `wend setup-remote`, on the picked machine, at the end of `remote.sh`.
pub fn remote() -> Result<()> {
    let hello = match Client::from_file() {
        Ok(client) => match crate::web::device_ids(&client, "wend setup") {
            Ok(_) => Hello {
                server: Some(client.server.clone()),
                device_id: client.device_id,
            },
            // Signed out from elsewhere: the same as never connected.
            Err(e) if crate::sync::server_status(&e) == Some(401) => Hello::default(),
            Err(e) => return Err(e),
        },
        // A login that cannot be read is not written over.
        Err(e) if wend_core::config::credentials_path()?.exists() => return Err(e),
        Err(_) => Hello::default(),
    };
    // On a line of its own, also after a login file that ends without one.
    println!("\n{MARK}{}", serde_json::to_string(&hello)?);
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    if line.trim().is_empty() {
        bail!("no answer from the other side; nothing was changed");
    }
    let answer: Answer = serde_json::from_str(&line).map_err(|_| anyhow!("unexpected answer"))?;
    if let Some((server, token)) = answer.enroll {
        cloud::enroll(&token, Some(&server), None)?;
    }
    // It says itself what did not work; the machine is connected all the same.
    let _ = crate::setup::agents(true);
    if answer.upload {
        crate::sync::spawn_first_upload()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_names_come_without_patterns_and_with_includes() {
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir_all(ssh.join("config.d")).unwrap();
        std::fs::write(
            ssh.join("config"),
            "# Host nope\nInclude config.d/*.conf\nInclude config\nHost *\n  User us\n\
             host web db-? !old\n  HostName 10.0.0.4\nHost=\"lab box\" gpu # note\nHost -oProxyCommand=x web\n",
        )
        .unwrap();
        std::fs::write(ssh.join("config.d/b.conf"), "Host b\n").unwrap();
        std::fs::write(ssh.join("config.d/a.conf"), "Host a\r\n").unwrap();
        std::fs::write(ssh.join("config.d/c.off"), "Host c\n").unwrap();
        let mut names = Vec::new();
        host_names(&ssh.join("config"), &ssh, home.path(), 0, &mut names);
        assert_eq!(names, ["a", "b", "web", "lab box", "gpu"]);
    }

    #[test]
    fn a_target_is_a_machine_and_not_a_git_host() {
        let of = |user: &str, host: &str, port: &str| {
            target(&format!("user {user}\nhostname {host}\nport {port}\n"))
        };
        assert_eq!(of("us", "10.0.0.4", "22").unwrap(), "us@10.0.0.4");
        assert_eq!(of("us", "gpu.lan", "2222").unwrap(), "us@gpu.lan:2222");
        assert!(of("git", "code.example.com", "22").is_none());
        assert!(of("us", "github.com", "22").is_none());
        assert!(target("").is_none());
    }

    #[test]
    fn a_choice_is_numbers_names_ranges_or_all() {
        let names = ["web", "db", "gpu-box", "4"];
        let sorted = |line: &str| {
            choose(line, &names).map(|c| {
                let mut v: Vec<usize> = c.into_iter().collect();
                v.sort();
                v
            })
        };
        assert_eq!(sorted("").unwrap(), Vec::<usize>::new());
        assert_eq!(sorted("1, gpu-box").unwrap(), [0, 2]);
        assert_eq!(sorted("2-4").unwrap(), [1, 2, 3]);
        assert_eq!(sorted("ALL").unwrap(), [0, 1, 2, 3]);
        for bad in ["5", "0", "3-1", "1 nope", "-1", "y"] {
            assert!(sorted(bad).is_err(), "{bad}");
        }
        assert_eq!(sorted("1 nope").unwrap_err(), "nope");
    }

    #[test]
    fn the_script_ends_on_one_line_and_holds_the_installer() {
        assert!(SCRIPT.ends_with("\nmain \"$@\"; exit\n"));
        assert_eq!(SCRIPT.matches("@INSTALL_SH@").count(), 1);
        assert!(!INSTALLER.contains("WEND_INSTALL_SH"));
    }
}
