//! `wend setup`: wend inside the agents on this machine. Claude Code gets
//! the plugin through its own plugin commands; Codex and opencode read skills
//! from `~/.agents/skills`. The installer runs this too. Nothing is added to
//! anyone's agent without a yes.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};
use wend_core::config;

const PLUGIN: &str = "wend@wend";

/// The skills Codex and opencode get, as the plugin ships them.
const SKILLS: [(&str, &str); 2] = [
    (
        "wend-why",
        include_str!("../../../plugin/skills/wend-why/SKILL.md"),
    ),
    (
        "wend-share",
        include_str!("../../../plugin/skills/share/SKILL.md"),
    ),
];

/// `name` on PATH. On Windows npm installs agents as `.cmd` files.
fn on_path(name: &str) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        vec![format!("{name}.exe"), format!("{name}.cmd")]
    } else {
        vec![name.to_string()]
    };
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
        .find(|p| p.is_file())
}

/// One `claude plugin ...` command: its output, or what it said on failure.
fn claude(bin: &Path, args: &[&str]) -> std::result::Result<String, String> {
    let out = Command::new(bin)
        .arg("plugin")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return Ok(stdout);
    }
    let text = format!("{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let last = text.lines().rev().find(|l| !l.trim().is_empty());
    Err(last.unwrap_or("no message").trim().to_string())
}

fn add_plugin(bin: &Path) -> std::result::Result<(), String> {
    if let Err(e) = claude(bin, &["marketplace", "add", "us/wend"]) {
        // Known already: only its copy of the plugin list may be old.
        claude(bin, &["marketplace", "update", "wend"]).map_err(|_| e)?;
    }
    claude(bin, &["install", PLUGIN]).map(|_| ())
}

fn update_plugin(bin: &Path) -> std::result::Result<(), String> {
    claude(bin, &["marketplace", "update", "wend"])?;
    claude(bin, &["update", PLUGIN]).map(|_| ())
}

/// The skills under `dir` that are missing or not this version's. One that is
/// a link was put there by its owner and is left alone.
fn stale_skills(dir: &Path) -> Vec<(&'static str, &'static str)> {
    let linked = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_symlink());
    SKILLS
        .into_iter()
        .filter(|(name, text)| {
            let file = dir.join(name).join("SKILL.md");
            !linked(&dir.join(name))
                && !linked(&file)
                && std::fs::read_to_string(&file).map_or(true, |have| have != *text)
        })
        .collect()
}

fn write_skills(dir: &Path, skills: &[(&str, &str)]) -> Result<()> {
    for (name, text) in skills {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder)
            .and_then(|()| std::fs::write(folder.join("SKILL.md"), text))
            .with_context(|| format!("writing {}", folder.display()))?;
    }
    Ok(())
}

/// Enter is yes: the person ran the installer or this command to get wend.
fn ask() -> bool {
    eprint!("Add wend to them? [Y/n] ");
    std::io::stderr().flush().ok();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).is_ok_and(|n| n > 0)
        && matches!(
            answer.trim().to_ascii_lowercase().as_str(),
            "" | "y" | "yes"
        )
}

pub fn setup(yes: bool) -> Result<()> {
    let home = crate::team::home_folder().context("no home folder")?;
    let home = Path::new(&home);
    let claude_bin = on_path("claude");
    let codex = on_path("codex").is_some()
        || std::env::var_os("CODEX_HOME").is_some()
        || home.join(".codex").is_dir();
    let opencode = on_path("opencode").is_some()
        || config::opencode_db_path()?.is_some()
        || home.join(".config/opencode").is_dir();
    let readers: Vec<&str> = [(codex, "Codex"), (opencode, "opencode")]
        .into_iter()
        .filter_map(|(found, name)| found.then_some(name))
        .collect();
    if claude_bin.is_none() && readers.is_empty() {
        println!(
            "No Claude Code, Codex or opencode found here; run `wend setup` once you have one."
        );
        return Ok(());
    }

    let installed = claude_bin
        .as_deref()
        .is_some_and(|b| claude(b, &["list"]).is_ok_and(|l| l.contains(PLUGIN)));
    let dir = home.join(".agents").join("skills");
    let skills = if readers.is_empty() {
        Vec::new()
    } else {
        stale_skills(&dir)
    };

    let mut plan = Vec::new();
    if claude_bin.is_some() && !installed {
        plan.push("  Claude Code: the wend plugin (search, why and /wend:share)".to_string());
    }
    if !skills.is_empty() {
        let names: Vec<&str> = skills.iter().map(|(n, _)| *n).collect();
        plan.push(format!(
            "  {}: {} in ~/.agents/skills",
            readers.join(" and "),
            names.join(" and ")
        ));
    }
    let mut add = false;
    if !plan.is_empty() {
        println!("wend can also work inside your agents:");
        for l in &plan {
            println!("{l}");
        }
        if !yes && !std::io::stdin().is_terminal() {
            println!("Nothing added. `wend setup --yes` adds it.");
        } else {
            add = yes || ask();
            if !add {
                println!("Nothing added. `wend setup` asks again.");
            }
        }
    }

    let mut failed = false;
    if let Some(bin) = claude_bin.as_deref().filter(|_| installed || add) {
        eprintln!("Claude Code: getting the plugin...");
        let done = if installed {
            update_plugin(bin)
        } else {
            add_plugin(bin)
        };
        match done {
            Ok(()) if installed => println!("Claude Code: the wend plugin is up to date."),
            Ok(()) => println!("Claude Code: added. New sessions have it."),
            Err(e) => {
                failed = true;
                println!(
                    "Claude Code: that did not work: {}",
                    crate::render::safe(&e)
                );
                println!("  Try: claude plugin marketplace add us/wend");
                println!("       claude plugin install {PLUGIN}");
            }
        }
    }
    if add && !skills.is_empty() {
        match write_skills(&dir, &skills) {
            Ok(()) => println!("{}: added. New sessions have it.", readers.join(" and ")),
            Err(e) => {
                failed = true;
                println!("{}: that did not work: {e:#}", readers.join(" and "));
            }
        }
    } else if !readers.is_empty() && skills.is_empty() {
        println!("{}: the wend skills are up to date.", readers.join(" and "));
    }
    if failed {
        bail!("not every agent has wend yet");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_are_written_once_and_links_are_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("skills");
        assert_eq!(stale_skills(&dir).len(), 2);
        write_skills(&dir, &stale_skills(&dir)).unwrap();
        assert!(stale_skills(&dir).is_empty());
        // An older copy is replaced.
        std::fs::write(dir.join("wend-why/SKILL.md"), "old").unwrap();
        assert_eq!(stale_skills(&dir)[0].0, "wend-why");
        #[cfg(unix)]
        {
            let own = tmp.path().join("own");
            std::fs::create_dir(&own).unwrap();
            std::fs::remove_dir_all(dir.join("wend-why")).unwrap();
            std::os::unix::fs::symlink(&own, dir.join("wend-why")).unwrap();
            assert!(stale_skills(&dir).is_empty());
        }
    }
}
