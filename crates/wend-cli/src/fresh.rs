//! The local index, kept up to date by the commands that read it. Nobody has
//! to run `wend index` before a search, and a search never misses a session
//! because nobody did.

use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use wend_core::config;
use wend_core::index::{self, IndexStats, Sources};
use wend_core::store::{SessionBrief, Store};

use crate::render;

/// Files to read before the progress line shows; fewer are done at once.
const SHOW_PROGRESS_FROM: usize = 100;

/// Bring `store` up to date with every source.
pub fn update(store: &mut Store, incremental: bool) -> Result<IndexStats> {
    let projects = config::projects_dir()?;
    let codex = config::codex_sessions_dir()?;
    let opencode_db = config::opencode_db_path()?;
    let sources = Sources {
        claude: &projects,
        codex: &codex,
        opencode_db: opencode_db.as_deref(),
    };
    let terminal = std::io::stderr().is_terminal();
    let mut progress = |done: usize, total: usize| {
        if terminal && total >= SHOW_PROGRESS_FROM {
            let mut err = std::io::stderr();
            let line = match done {
                n if n == total => String::new(),
                n => format!("reading your sessions: {n} of {total}"),
            };
            // Spaces wipe the longer line before it; no escape codes needed.
            let _ = write!(err, "\r{:60}\r{line}", "");
            let _ = err.flush();
        }
    };
    let stats = index::index_all_sources(store, &sources, incremental, &mut progress)
        .context("reading your sessions")?;
    // Edit spans for sessions indexed before `why` existed; once.
    let filled = store
        .backfill_spans()
        .context("filling edit spans for why")?;
    if filled > 0 {
        tracing::info!(sessions = filled, "edit spans filled");
    }
    // Messages typed while the agent worked, dropped by older parsers; once.
    store
        .backfill_typed()
        .context("reading messages typed while the agent worked")?;
    Ok(stats)
}

/// The local index, up to date. When it cannot be updated (a read-only disk,
/// another wend writing for long) what it already holds is still good.
pub fn open() -> Result<Store> {
    // Once per run: a command may open the index twice.
    static DONE: AtomicBool = AtomicBool::new(false);
    let mut store = crate::open_store()?;
    if DONE.swap(true, Ordering::Relaxed) {
        return Ok(store);
    }
    if let Err(e) = update(&mut store, true) {
        let line = format!("warning: newest sessions may be missing: {e:#}");
        eprintln!("{}", render::safe(&line));
    }
    Ok(store)
}

/// Said instead of an empty result when there is no session at all.
pub fn nothing_found() -> Result<String> {
    let opencode = match config::opencode_db_path()? {
        Some(p) => p.display().to_string(),
        None => "not installed".into(),
    };
    Ok(format!(
        "No sessions on this machine yet. wend looked here:\n  \
         Claude Code  {}\n  Codex        {}\n  opencode     {opencode}\n\
         Use one of them, then run `wend` again. Sessions in another folder: https://usxperiments.com/wend/install/",
        config::projects_dir()?.display(),
        config::codex_sessions_dir()?.display(),
    ))
}

/// Sessions the start screen lists.
const RECENT: usize = 10;

/// `wend` alone: the newest sessions and what to do with them.
pub fn start() -> Result<()> {
    let store = open()?;
    let sessions = store.all_sessions()?;
    let Some(first) = sessions.first() else {
        println!("{}", render::safe(&nothing_found()?));
        return Ok(());
    };
    let counts: Vec<String> = store
        .session_counts_by_source()?
        .iter()
        .map(|(source, n)| format!("{} {n}", source_name(source)))
        .collect();
    let plural = if sessions.len() == 1 { "" } else { "s" };
    println!(
        "{} session{plural} on this machine ({})\n",
        sessions.len(),
        counts.join(", ")
    );
    let now = wend_core::search::now_ms();
    for s in sessions.iter().take(RECENT) {
        println!("{}", render::safe(&recent_line(s, now)));
    }
    let id = render::safe(crate::short(&first.session_id));
    println!(
        "\nFind one by what was said  wend search \"words you remember\"\n\
         Read one                   wend show {id}\n\
         Reopen one                 wend resume {id}\n\
         Every command              wend --help"
    );
    Ok(())
}

/// `1f3a9c22  2h ago     Fix the webhook retry · payments`, wrapped under the
/// title at 80 columns so nothing is cut off.
fn recent_line(s: &SessionBrief, now: i64) -> String {
    let age = s.last_ts.map_or("no date".into(), |t| {
        crate::cloud::human_age((now - t) / 1000)
    });
    let project = s.project_name.as_deref().unwrap_or("no project");
    let tool = match s.source.as_str() {
        "claude" => String::new(),
        other => format!(" · {}", source_name(other)),
    };
    let text = format!("{} · {project}{tool}", crate::title_or(&s.title));
    let mut out = format!("{:<8}  {age:<9}  ", crate::short(&s.session_id));
    let indent = 21;
    let mut column = indent;
    for (i, word) in text.split_whitespace().enumerate() {
        let len = word.chars().count();
        if i > 0 && column + 1 + len > 80 {
            out.push('\n');
            out.push_str(&" ".repeat(indent));
            column = indent;
        } else if i > 0 {
            out.push(' ');
            column += 1;
        }
        out.push_str(word);
        column += len;
    }
    out
}

fn source_name(source: &str) -> &str {
    match source {
        "claude" => "Claude Code",
        "codex" => "Codex",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_title_wraps_under_itself_and_is_never_cut() {
        let title = "word ".repeat(40);
        let s = SessionBrief {
            pk: 1,
            session_id: "0123456789".into(),
            source: "codex".into(),
            project_path: None,
            project_name: Some("payments".into()),
            title: title.trim().into(),
            last_ts: Some(0),
            message_count: 1,
        };
        let line = recent_line(&s, 7_200_000);
        assert!(line.starts_with("01234567  2h ago     word word"), "{line}");
        assert!(line.lines().all(|l| l.chars().count() <= 80), "{line}");
        assert!(line.lines().skip(1).all(|l| l.starts_with(&" ".repeat(21))));
        assert_eq!(line.matches("word").count(), 40);
        assert!(line.ends_with("payments · Codex"), "{line}");
    }
}
