//! wend CLI entry point.

mod cli;
mod cloud;
mod fresh;
mod machines;
mod render;
mod setup;
mod sync;
mod team;
mod update;
mod web;
mod why;

use anyhow::{Context, Result};
use clap::FromArgMatches;
use cli::{Cli, Command};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use wend_core::model::Block;
use wend_core::store::{SearchHit, SessionRef, Store};
use wend_core::{config, index, search};

fn main() -> std::process::ExitCode {
    let matches = cli::command().get_matches();
    let args = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    init_logging(args.verbose);

    match run(args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            // Errors can carry server text: printed through the sanitizer.
            eprintln!("{}", render::safe(&format!("error: {err:#}")));
            // Cloud trouble (unreachable, HTTP error) exits 2, like a clap
            // usage error; any other failure exits 1.
            let cloud = err.chain().any(|e| {
                e.is::<cloud::ServerError>() || e.to_string().starts_with("wend cloud unreachable")
            });
            if cloud {
                std::process::ExitCode::from(2)
            } else {
                std::process::ExitCode::FAILURE
            }
        }
    }
}

/// `wend messages | head -1` ends wend quietly, like any other Unix program.
/// Rust ignores the signal, and the next print then panics.
fn end_with_a_closed_pipe() {
    // SAFETY: restores the default action of one signal; no handler runs.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

fn run(args: Cli) -> Result<()> {
    let Some(command) = args.command else {
        end_with_a_closed_pipe();
        return fresh::start();
    };
    // These write to programs they start, which may end first; a closed pipe
    // is then an error to report, not the end of wend.
    if !matches!(
        command,
        Command::Setup { .. } | Command::SetupRemote | Command::Update { .. }
    ) {
        end_with_a_closed_pipe();
    }
    match command {
        Command::Index {
            incremental,
            include_subagents,
            include_compressed,
            embed,
        } => {
            let projects = config::projects_dir()?;
            let mut store = open_store()?;
            let mut stats = fresh::update(&mut store, incremental)?;
            let mut compressed = index::discover_compressed(&projects)?;
            if include_subagents {
                let (paths, gz) = index::discover_subagents(&projects)?;
                stats += index::index_files(&mut store, paths, incremental)?;
                compressed.extend(gz);
            }
            if include_compressed {
                stats += index::index_files(&mut store, compressed, incremental)?;
            } else {
                let mut left = 0;
                for path in &compressed {
                    // It may be in the index from before it was compressed.
                    let known = |p: &std::path::Path| store.file_stat(&p.to_string_lossy());
                    if known(path)?.is_none() && known(&path.with_extension(""))?.is_none() {
                        left += 1;
                    }
                }
                if left > 0 {
                    let subagents = if include_subagents {
                        " --include-subagents"
                    } else {
                        ""
                    };
                    println!("{left} compressed transcript(s) (.jsonl.gz) not indexed; to add them: wend index --incremental --include-compressed{subagents}");
                }
            }
            if stats.unreadable > 0 {
                println!(
                    "{} file(s) could not be read to the end and were left as they were (wend -v index names them)",
                    stats.unreadable
                );
            }
            let total = store.session_count()?;
            if total > 0 {
                let subagents = match total - store.all_sessions()?.len() as i64 {
                    0 => String::new(),
                    n => format!(", {n} of them subagents"),
                };
                println!(
                    "indexed {} session(s), {} unchanged, {total} in all{subagents}",
                    stats.indexed, stats.skipped_unchanged
                );
            }
            if stats.parse_skipped_lines > 0 {
                println!("{} damaged line(s) skipped", stats.parse_skipped_lines);
            }
            if embed {
                run_embed(&mut store)?;
            }
            if total == 0 {
                println!("{}", render::safe(&fresh::nothing_found()?));
            }
            Ok(())
        }

        Command::Search {
            query,
            semantic,
            json,
            role,
            source,
            live,
            limit,
            project,
            since,
            cloud,
            local,
            team,
        } => {
            cli::check_bare_team(team.as_deref(), &query, std::env::args().skip(1))?;
            let query = query.join(" ");
            let role = role.map(|r| r.as_db_str());
            let source = source.map(|s| s.as_db_str());
            let now = search::now_ms();
            let filters = search::SearchFilters {
                role: role.map(str::to_string),
                source: source.map(str::to_string),
                project: project.clone(),
                since_ms: since.map(|d| now - i64::from(d) * 86_400_000),
                paths: None,
            };
            if let Some(team) = team {
                sync::spawn_background();
                return team::search(&team, &query, limit, &filters, json);
            }
            if cloud && (semantic || live) {
                anyhow::bail!("--cloud searches by keyword; --semantic and --live are local only");
            }
            // Logged in: the cloud is the default (it covers every machine and
            // source); --local, --semantic and --live stay on this machine.
            if cloud || (!local && !semantic && !live && cloud::logged_in()) {
                sync::spawn_background();
                let client = cloud::Client::load()?;
                let hits = cloud::search(&client, &query, limit, &filters)?;
                if json {
                    // JSON is data: serde already escapes control characters.
                    println!("{}", serde_json::to_string(&hits)?);
                    return Ok(());
                }
                println!("{}", cloud::header(&client)?);
                if hits.is_empty() {
                    println!("{}", no_matches(&query, None, &filters));
                } else {
                    print_hits(&hits);
                    print_next(&hits[0]);
                }
                return Ok(());
            }
            if live {
                if semantic {
                    anyhow::bail!(
                        "--live and --semantic cannot be combined (live search is keyword-only)"
                    );
                }
                let projects = config::projects_dir()?;
                let codex = config::codex_sessions_dir()?;
                let opencode_db = config::opencode_db_path()?;
                let sources = index::Sources {
                    claude: &projects,
                    codex: &codex,
                    opencode_db: opencode_db.as_deref(),
                };
                let hits = wend_core::live::search_live(&sources, &query, limit, &filters)?;
                if json {
                    println!("{}", serde_json::to_string(&hits)?);
                } else if hits.is_empty() {
                    println!("{}", no_matches(&query, None, &filters));
                } else {
                    for (i, h) in hits.iter().enumerate() {
                        let head =
                            hit_head(i, &h.source, &h.project, &h.title, &h.session_id, h.ts);
                        println!("{head}\n{}", render::wrap("    ", 4, &h.snippet));
                    }
                }
                return Ok(());
            }
            let store = fresh::open()?;
            let mut filters = filters;
            let hits = if semantic {
                if filters.role.take().is_some() {
                    tracing::warn!(
                        "--role only applies to keyword search; ignored with --semantic"
                    );
                }
                #[cfg(any(feature = "semantic", feature = "azure"))]
                note_not_embedded(&store)?;
                run_semantic(&store, &query, limit, &filters)?
            } else {
                search::search(&store, &query, limit, &filters, now)?
            };
            if json {
                println!("{}", serde_json::to_string(&hits)?);
            } else if hits.is_empty() {
                match store.session_count().unwrap_or(0) {
                    0 => println!("{}", render::safe(&fresh::nothing_found()?)),
                    _ => {
                        let n = store.all_sessions()?.len() as i64;
                        println!("{}", no_matches(&query, Some(n), &filters));
                    }
                }
            } else {
                print_hits(&hits);
                print_next(&hits[0]);
            }
            Ok(())
        }

        Command::Recall {
            situation,
            json,
            limit,
        } => run_recall(&situation, json, limit),
        Command::Recap { id, full, json } => {
            let store = fresh::open()?;
            let sess = resolve_or_report(&store, &id)?;
            let r = wend_core::recap::session_recap(&store, sess.pk)?;

            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "session_id": sess.session_id,
                        "compactions": r.compactions,
                        "opening": r.opening,
                        "sections": r.recap.sections.iter()
                            .map(|(h, b)| serde_json::json!({"heading": h, "body": b}))
                            .collect::<Vec<_>>(),
                    })
                );
                return Ok(());
            }

            if let Some(open) = &r.opening {
                println!("opened with:\n  {}\n", one_line(open, 240));
            }
            if r.recap.is_empty() && r.compactions > 0 {
                println!("this session was compacted, but its summary has none of the usual headings; read it with: wend show {}", render::safe(short(&sess.session_id)));
                return Ok(());
            }
            if r.recap.is_empty() {
                // No summary means no compaction has happened yet. Say that
                // plainly rather than inferring pending work from raw turns —
                // action-item extraction is unreliable, and a confident wrong
                // list of open items is worse than none.
                println!("this session was never compacted, so there is no summary of it; read it with: wend show {}", render::safe(short(&sess.session_id)));
                return Ok(());
            }

            let wanted: &[&str] = if full {
                &wend_core::recap::HEADINGS
            } else {
                &[
                    "Primary Request and Intent",
                    "Pending Tasks",
                    "Current Work",
                ]
            };
            for h in wanted {
                if let Some(body) = r.recap.get(h) {
                    println!("── {h} ──\n{body}\n");
                }
            }
            println!(
                "(from {} compaction summary(ies) Claude Code already wrote)",
                r.compactions
            );
            Ok(())
        }

        Command::Messages {
            role,
            source,
            json,
            limit,
            tail,
        } => {
            if tail && limit.is_none() {
                anyhow::bail!("--tail needs --limit (it shows the last N messages)");
            }
            let store = fresh::open()?;
            let msgs = store.list_prose_messages(
                role.as_db_str(),
                limit,
                source.map(|s| s.as_db_str()),
                tail,
            )?;
            if json {
                println!("{}", serde_json::to_string(&msgs)?);
            } else {
                // Group by session so the conversation flow stays legible.
                let mut cur = String::new();
                for m in &msgs {
                    if m.session_id != cur {
                        let title = if m.title.is_empty() {
                            "(untitled)"
                        } else {
                            &m.title
                        };
                        println!(
                            "\n── [{}] {} · {} · {} ──",
                            m.source, title, m.project, m.session_id
                        );
                        cur = m.session_id.clone();
                    }
                    println!("{}", m.text);
                }
                if msgs.is_empty() {
                    println!("no messages");
                }
            }
            Ok(())
        }

        Command::Doctor => {
            let db = config::index_db_path()?;
            let projects = config::projects_dir()?;
            let codex = config::codex_sessions_dir()?;
            let opencode_db = config::opencode_db_path()?;
            let store = fresh::open()?;
            println!("wend {}", wend_core::VERSION);
            println!("claude dir:   {}", projects.display());
            println!("codex dir:    {}", codex.display());
            println!(
                "opencode db:  {}",
                opencode_db
                    .as_deref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "not installed".to_string())
            );
            println!("index db:     {}", db.display());
            let sessions = store.all_sessions()?;
            let counts = fresh::counts_by_source(&sessions)
                .iter()
                .map(|(s, n)| format!("{s} {n}"))
                .collect::<Vec<_>>()
                .join(", ");
            let total = store.session_count()?;
            if total > 0 {
                let subagents = match total - sessions.len() as i64 {
                    0 => String::new(),
                    1 => ", and 1 subagent".to_string(),
                    n => format!(", and {n} subagents"),
                };
                println!("sessions:     {} ({counts}){subagents}", sessions.len());
                println!("messages:     {}", store.message_count()?);
            }
            let only = transcripts_gone(&store)?;
            if only > 0 {
                let (s, them) = if only == 1 { ("", "it") } else { ("s", "them") };
                println!("index only:   {only} session{s} with no transcript on disk; the index is the only local copy of {them}");
            }
            println!("semantic:     {}", semantic_status(&store));
            let login = match cloud::credentials() {
                Ok(c) => format!("logged in to {}", render::safe(&c.server)),
                Err(_) => "not logged in (optional)".to_string(),
            };
            println!("wend cloud:   {login}");
            if total > 0 {
                println!("\nReady: wend search \"words you remember\"");
            } else {
                println!("\n{}", render::safe(&fresh::nothing_found()?));
            }
            Ok(())
        }

        Command::Show {
            id,
            recovered,
            head,
            tail,
            range,
            count,
            cloud,
            local,
            team,
            member,
            tools,
        } => {
            if cloud && recovered {
                anyhow::bail!("--recovered is local only for now; run it without --cloud");
            }
            let to_team = team.is_some() || member.is_some();
            // Logged in: the local copy wins when this machine has the session
            // (fresher, unscrubbed); then your cloud; then your teams. A session
            // the cloud does not have is read from the index when it is there.
            let asked = cloud || to_team;
            'cloud: {
                if !asked && (local || recovered || !cloud::logged_in() || on_this_machine(&id)) {
                    break 'cloud;
                }
                sync::spawn_background();
                let client = cloud::Client::load()?;
                let own = if to_team {
                    None
                } else {
                    match cloud::session(&client, &id) {
                        Ok(s) => Some(s),
                        Err(e) if team::is_not_found(&e) => None,
                        Err(e) => return Err(e),
                    }
                };
                if own.is_none() && !asked && indexed(&id) {
                    break 'cloud;
                }
                let (fetched, teammate) = match own {
                    Some(s) => (s, None),
                    None => {
                        let found =
                            team::find(&client, &id, team.as_deref(), member.as_deref(), tools)?;
                        let header = found.header();
                        (found.session, Some(header))
                    }
                };
                let chunks: Vec<String> = fetched
                    .messages
                    .iter()
                    .filter_map(|m| {
                        render_message_chunk(&m.content_json, &m.role, &m.rec_type, false)
                    })
                    .collect();
                if !count {
                    match &teammate {
                        Some(h) => println!("{}", render::safe(h)),
                        None => println!("{}", cloud::header(&client)?),
                    }
                }
                return print_transcript(
                    &fetched.session,
                    chunks,
                    None,
                    false,
                    Window {
                        head,
                        tail,
                        range,
                        count,
                    },
                );
            }
            let store = fresh::open()?;
            let sess = resolve_or_report(&store, &id)?;

            // Build printable chunks. With --recovered we interleave boundary
            // markers and flag the pre-compaction history the live UI hides.
            let mut chunks: Vec<String> = Vec::new();
            let mut header_extra: Option<String> = None;
            if recovered {
                let rec = wend_core::recover::recover_session(&store, sess.pk)?;
                let mut h = format!(
                    "  recovered: {} pre-compaction message(s) across {} boundary(ies) hidden by the live UI",
                    rec.recovered_count, rec.boundary_count
                );
                if rec.cross_file_boundaries > 0 {
                    h.push_str(&format!(
                        "\n  note: {} boundary(ies) continue from another session file, and that earliest history isn't included here",
                        rec.cross_file_boundaries
                    ));
                }
                header_extra = Some(h);
                for item in &rec.items {
                    match item {
                        wend_core::recover::Item::Boundary(b) => {
                            chunks.push(format!(
                                "─── ⟪ compaction boundary · {} · {}→{} tokens ⟫ ───",
                                b.trigger.as_deref().unwrap_or("?"),
                                opt_num(b.pre_tokens),
                                opt_num(b.post_tokens),
                            ));
                        }
                        wend_core::recover::Item::Message(rm) => {
                            if let Some(chunk) = render_message_chunk(
                                &rm.row.content_json,
                                &rm.row.role,
                                &rm.row.rec_type,
                                rm.pre_compaction,
                            ) {
                                chunks.push(chunk);
                            }
                        }
                    }
                }
            } else {
                for m in &store.session_messages(sess.pk)? {
                    if let Some(chunk) =
                        render_message_chunk(&m.content_json, &m.role, &m.rec_type, false)
                    {
                        chunks.push(chunk);
                    }
                }
            }

            print_transcript(
                &sess,
                chunks,
                header_extra,
                recovered,
                Window {
                    head,
                    tail,
                    range,
                    count,
                },
            )
        }

        Command::Resume {
            id,
            cloud,
            local,
            cwd,
            team,
            member,
            yes,
        } => {
            let to_team = team.is_some() || member.is_some();
            let asked = cloud || to_team;
            let mut no_copy = false;
            'cloud: {
                if !asked && (local || !cloud::logged_in() || on_this_machine(&id)) {
                    break 'cloud;
                }
                // The catch-up sync starts only after the transcript is
                // written: a fork must not wait behind it for the sync lock.
                let client = cloud::Client::load()?;
                let own = if to_team {
                    None
                } else {
                    match cloud::resume(&client, &id, cwd.clone()) {
                        Ok(r) => Some(r),
                        Err(e) if team::is_not_found(&e) => None,
                        Err(e) => return Err(e),
                    }
                };
                if own.is_none() && !asked && indexed(&id) {
                    no_copy = true;
                    break 'cloud;
                }
                let Some((sess, written)) = own else {
                    match team::resume(&client, &id, team.as_deref(), member.as_deref(), cwd, yes)?
                    {
                        Some(sess) => print_resume(&sess),
                        None => println!("nothing forked"),
                    }
                    sync::spawn_background();
                    return Ok(());
                };
                sync::spawn_background();
                if let Some(path) = written {
                    eprintln!(
                        "downloaded from wend cloud to {} (redacted parts stay redacted)",
                        path.display()
                    );
                }
                let sess = SessionRef {
                    project_path: cwd
                        .map(|c| c.to_string_lossy().into_owned())
                        .or(sess.project_path),
                    ..sess
                };
                print_resume(&sess);
                return Ok(());
            }
            let store = fresh::open()?;
            let mut sess = resolve_or_report(&store, &id)?;
            // The agent only finds the plain file.
            let mut path = store.session_file_path(sess.pk)?;
            if let Some(parent) = path
                .as_deref()
                .and_then(|p| wend_core::why::subagent_parent(std::path::Path::new(p)))
            {
                anyhow::bail!(
                    "{} is a subagent transcript; resume its parent session instead: wend resume {}",
                    render::safe(&sess.session_id),
                    render::safe(short(parent))
                );
            }
            // Claude Code deletes old transcripts; the index keeps their text.
            if let Some(p) = path.clone().filter(|p| missing(p) || gone(p)) {
                // A moved transcript leaves its old row behind: take the one still there.
                let mut moved = None;
                for other in store.find_sessions(&sess.session_id, 25)? {
                    let there = store
                        .session_file_path(other.pk)?
                        .filter(|p| !missing(p) && !gone(p));
                    if other.session_id == sess.session_id && there.is_some() {
                        moved = Some((other, there));
                        break;
                    }
                }
                if let Some(found) = moved {
                    (sess, path) = found;
                } else if gone(&p) {
                    let id = render::safe(short(&sess.session_id));
                    let logged_in = cloud::logged_in();
                    // With a login, `show` would ask the cloud for it.
                    let local = if logged_in { "--local " } else { "" };
                    let (what, agent) = match sess.source.as_str() {
                        "opencode" => (
                            "this session is no longer in opencode's database",
                            "opencode",
                        ),
                        "codex" => (
                            "the transcript of this session is no longer on disk",
                            "Codex",
                        ),
                        _ => (
                            "the transcript of this session is no longer on disk",
                            "Claude Code",
                        ),
                    };
                    // The cloud reopens no opencode session.
                    let cloud = if no_copy || sess.source == "opencode" {
                        String::new()
                    } else if sync::is_offloaded(std::path::Path::new(&p))? {
                        format!("\na copy in wend cloud can be reopened: wend resume --cloud {id}")
                    } else if logged_in {
                        format!(
                            "\nif wend cloud has a copy, this reopens it: wend resume --cloud {id}"
                        )
                    } else {
                        String::new()
                    };
                    anyhow::bail!(
                        "{what}, so {agent} cannot reopen it\nwend still has its text: wend show {local}{id}{cloud}"
                    );
                } else if p.ends_with(".jsonl.gz") {
                    // Unpacked since it was indexed.
                    path = None;
                } else if sess.source == "claude" {
                    path = Some(format!("{p}.gz"));
                }
            }
            if let Some(gz) = path.filter(|p| p.ends_with(".jsonl.gz")) {
                eprintln!(
                    "{}",
                    render::safe(&format!(
                        "this transcript is compressed; unpack it first: gunzip -k {}",
                        render::shell_quote(&gz)
                    ))
                );
            }
            print_resume(&sess);
            Ok(())
        }

        Command::Login {
            enroll,
            server,
            device_name,
        } => {
            require_terminal("wend login")?;
            cloud::login(enroll, server, device_name)
        }
        Command::Logout => cloud::logout(),
        Command::Devices { action } => {
            // A new machine's token, and a browser session below, are for
            // the person at the terminal, not for an agent.
            match action {
                Some(cli::DevicesAction::Add) => require_terminal("wend devices add")?,
                Some(cli::DevicesAction::Revoke { .. }) => require_terminal("wend devices revoke")?,
                None => {}
            }
            web::devices(action)
        }
        Command::Web { print } => {
            require_terminal("wend web")?;
            web::web(print)
        }
        Command::Why {
            target,
            team,
            local,
            json,
        } => why::run(&target, team, local, json),
        Command::Team { action } => {
            use cli::TeamAction as T;
            let name = match &action {
                T::Create { .. } => Some("wend team create"),
                T::Add { .. } => Some("wend team add"),
                T::Accept { .. } => Some("wend team accept"),
                T::Remove { .. } => Some("wend team remove"),
                T::Delete { .. } => Some("wend team delete"),
                // Leaving and listing never widen what is shared.
                T::Leave { .. } | T::Ls { .. } => None,
            };
            if let Some(name) = name {
                require_terminal(name)?;
            }
            team::run(action)
        }
        Command::Share {
            session,
            team,
            yes,
            folder,
        } => {
            require_terminal("wend share")?;
            team::share(team, yes, folder, session)
        }
        Command::ShareHook => team::share_hook(),
        Command::Setup { yes } => setup::setup(yes),
        Command::SetupRemote => {
            require_terminal("wend setup-remote")?;
            machines::remote()
        }
        Command::Unshare { name, team, yes } => team::unshare(name, team, yes),
        Command::Sync {
            dry_run,
            yes,
            background,
            include_compressed,
        } => sync::sync(dry_run, yes, background, include_compressed),
        Command::Offload {
            older_than,
            dry_run,
            yes,
        } => {
            if !dry_run {
                require_terminal("wend offload")?;
            }
            sync::offload(older_than, dry_run, yes)
        }

        Command::Name { id, alias } => {
            if alias.trim().is_empty() {
                anyhow::bail!("alias cannot be empty");
            }
            let mut store = fresh::open()?;
            let sess = resolve_or_report(&store, &id)?;
            store.set_custom_title(sess.pk, &alias)?;
            println!("named {} → {alias:?}", short(&sess.session_id));
            Ok(())
        }

        Command::Tree { project } => {
            use wend_core::topology::{self, Confidence};
            let store = fresh::open()?;
            let topo = topology::build(&store, project.as_deref())?;
            if topo.projects.is_empty() {
                match &project {
                    Some(p) => println!("no sessions match {p:?}"),
                    None => println!("{}", render::safe(&fresh::nothing_found()?)),
                }
                return Ok(());
            }
            for proj in &topo.projects {
                let n: usize = proj.main_sessions.len()
                    + proj
                        .worktrees
                        .iter()
                        .map(|w| w.sessions.len())
                        .sum::<usize>();
                println!("\n{}  ({n} session(s))", proj.repo);
                for s in &proj.main_sessions {
                    println!(
                        "  ├─ {}  {}  · {} msgs{}",
                        short(&s.session_id),
                        title_or(&s.title),
                        s.message_count,
                        source_tag(&s.source),
                    );
                }
                for w in &proj.worktrees {
                    let conf = match w.confidence {
                        Confidence::Explicit => "explicit",
                        Confidence::Inferred => "inferred",
                    };
                    let branch = w.branch.as_deref().unwrap_or("?");
                    println!("  ├─ ⌥ worktree: {} (branch {branch}) [{conf}]", w.name);
                    for s in &w.sessions {
                        println!(
                            "  │    └─ {}  {}  · {} msgs{}",
                            short(&s.session_id),
                            title_or(&s.title),
                            s.message_count,
                            source_tag(&s.source),
                        );
                    }
                }
            }
            Ok(())
        }
        Command::Export { .. } => {
            anyhow::bail!(
                "`export` is not implemented yet; use `wend show <id>` to read a transcript for now"
            )
        }
        Command::Update { check } => {
            let mut args = vec!["update".to_string()];
            if check {
                args.push("--check".to_string());
            }
            update::run(&args)?;
            Ok(())
        }
    }
}

/// Commands that change what is shared or deleted run only when a person
/// is at a terminal: an agent reading planted text in a teammate's session
/// must not be able to run them, `--yes` or not. `WEND_ALLOW_NONINTERACTIVE=1`
/// is the explicit opt-in for scripts; the refusal never names it, so an
/// injected instruction cannot simply prefix it.
pub(crate) fn require_terminal(command: &str) -> Result<()> {
    use std::io::IsTerminal;
    check_terminal(
        command,
        std::io::stdin().is_terminal(),
        std::env::var("WEND_ALLOW_NONINTERACTIVE").ok().as_deref(),
    )
}

fn check_terminal(command: &str, terminal: bool, allow: Option<&str>) -> Result<()> {
    if terminal || allow == Some("1") {
        return Ok(());
    }
    anyhow::bail!("{command} changes what you share; run it yourself in a terminal")
}

fn open_store() -> Result<Store> {
    let db = config::index_db_path()?;
    Store::open(&db).with_context(|| format!("opening index at {}", db.display()))
}

/// One-line semantic status for `doctor`: which backend this build+environment
/// resolves to, and how many chunks are embedded *under that backend's model*.
/// A count taken across all models would claim the index is ready right after a
/// backend switch, when in fact none of those vectors are usable.
#[cfg(any(feature = "semantic", feature = "azure"))]
fn semantic_status(store: &Store) -> String {
    // Both come from the same `select()`, so if the model id resolved, so does
    // the backend — the `?`-free shape here just keeps `doctor` printing a
    // useful line instead of aborting when nothing is configured.
    match (
        wend_core::embed::current_model_id(),
        wend_core::embed::active_backend(),
    ) {
        (Ok(model), Ok(backend)) => {
            let n = store.chunk_vector_count(Some(&model)).unwrap_or(0);
            let other = store.chunk_vector_count(None).unwrap_or(0) - n;
            let stale = if other > 0 {
                format!(", {other} from another model; rerun `wend index --embed`")
            } else {
                String::new()
            };
            format!("{backend} [{model}] ({n} chunk(s) embedded{stale})")
        }
        (Err(e), _) | (_, Err(e)) => format!("built-in but not configured: {e}"),
    }
}

#[cfg(not(any(feature = "semantic", feature = "azure")))]
fn semantic_status(store: &Store) -> String {
    let kept = match store.chunk_vector_count(None).unwrap_or(0) {
        0 => String::new(),
        n => format!("; {n} embedded chunk(s) from another build kept"),
    };
    format!("off, this build searches by keyword{kept}")
}

#[cfg(any(feature = "semantic", feature = "azure"))]
fn run_recall(situation: &str, json: bool, limit: usize) -> Result<()> {
    use wend_core::embed::cases::{recall, Recall};

    let store = fresh::open()?;
    note_not_embedded(&store)?;
    match recall(&store, situation, limit)? {
        Recall::NoPrecedent { best, floor } => {
            if json {
                // Same top-level shape as the found branch: a consumer must not
                // have to switch on whether it got an object or an array.
                println!(
                    "{}",
                    serde_json::json!({
                        "precedents": [],
                        "abstained": true,
                        "best_relevance": best,
                        "floor": floor,
                    })
                );
            } else {
                println!(
                    "no confident precedent (best {best:.2} < floor {floor:.2}): \
                     roughly a quarter of reactions start a new topic rather than \
                     answering the last one, and this looks like one of those"
                );
            }
        }
        Recall::Found(ps) => {
            if json {
                let rows: Vec<_> = ps
                    .iter()
                    .map(|p| {
                        serde_json::json!({
                            "session_id": p.session_id, "project": p.project,
                            "situation": p.situation, "reaction": p.reaction,
                            "relevance": p.relevance, "diagnosticity": p.diagnosticity,
                        })
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::json!({ "precedents": rows, "abstained": false })
                );
            } else {
                // Printed weakest-first: the most diagnostic precedent is last,
                // where it carries the most weight in whatever reads this.
                for p in &ps {
                    println!(
                        "rel {:.2} diag {:.2} · {} · {}",
                        p.relevance, p.diagnosticity, p.project, p.session_id
                    );
                    println!("  then: …{}", tail(&p.situation, 160));
                    println!("  said: {}\n", p.reaction);
                }
                // Framed as standards rather than a forecast on purpose: measured
                // over 477 held-out probes, these do NOT predict which way the
                // user will go (no better than random), but they do surface the
                // criteria he raises. See evals/RESULTS.md.
                println!(
                    "{} precedent(s): standards they have applied here before, \
                     not a prediction of what they will say, and not their approval.",
                    ps.len()
                );
            }
        }
    }
    Ok(())
}

#[cfg(not(any(feature = "semantic", feature = "azure")))]
fn run_recall(_situation: &str, _json: bool, _limit: usize) -> Result<()> {
    anyhow::bail!("recall needs a build with --features semantic (or azure)")
}

/// Last `n` chars, without splitting a multi-byte character.
#[cfg(any(feature = "semantic", feature = "azure"))]
fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

/// The index follows your sessions by itself, embeddings do not: say how many
/// sessions a search by meaning cannot see yet.
#[cfg(any(feature = "semantic", feature = "azure"))]
fn note_not_embedded(store: &Store) -> Result<()> {
    let n = wend_core::embed::sessions_to_embed(store)?;
    if n > 0 {
        eprintln!(
            "note: {n} new or changed session(s) not searched by meaning yet; run: wend index --embed"
        );
    }
    Ok(())
}

#[cfg(any(feature = "semantic", feature = "azure"))]
fn run_embed(store: &mut Store) -> Result<()> {
    use wend_core::embed;

    let backend = embed::active_backend()?;

    // Chunk first: on a fresh index nothing is chunked yet, so counting pending
    // work before this would report zero and quote a $0.00 estimate.
    let created = embed::build_chunks(store)? + embed::cases::build_cases(store)?;
    let pending = store.chunks_needing_vectors_count(&embed::current_model_id()?, None)? as usize;

    // Only the local backend is CPU-bound and thread-tunable; saying so on the
    // Azure path would be nonsense.
    #[cfg(feature = "semantic")]
    if backend == embed::Backend::Local {
        eprintln!(
            "building semantic index via {backend}: {pending} chunk(s), CPU-bound, \
             using {} thread(s) (set WEND_EMBED_THREADS to change; first run also \
             downloads the model)…",
            embed::embed_threads()
        );
    }
    if backend == embed::Backend::Azure {
        // Azure bills per token, so say what this will cost before spending it.
        // 344 tokens/chunk is the measured mean over a real corpus.
        let tokens = pending as f64 * 344.0;
        eprintln!(
            "building semantic index via {backend}: {pending} chunk(s), \
             ~{:.2}M token(s), ~${:.2}; text is redacted before it leaves this machine…",
            tokens / 1e6,
            tokens / 1e6 * 0.13
        );
    }

    let embedded = embed::embed_pending(store)?;
    println!("semantic: {created} new chunk(s) created, {embedded} embedded");
    Ok(())
}

#[cfg(not(any(feature = "semantic", feature = "azure")))]
fn run_embed(_store: &mut Store) -> Result<()> {
    tracing::warn!("--embed needs a build with --features semantic (or azure); skipping");
    Ok(())
}

#[cfg(any(feature = "semantic", feature = "azure"))]
fn run_semantic(
    store: &Store,
    query: &str,
    limit: usize,
    filters: &search::SearchFilters,
) -> Result<Vec<SearchHit>> {
    Ok(wend_core::embed::hybrid_search(
        store, query, limit, filters,
    )?)
}

#[cfg(not(any(feature = "semantic", feature = "azure")))]
fn run_semantic(
    store: &Store,
    query: &str,
    limit: usize,
    filters: &search::SearchFilters,
) -> Result<Vec<SearchHit>> {
    tracing::warn!("--semantic needs a build with --features semantic (or azure); keyword only");
    Ok(search::search(
        store,
        query,
        limit,
        filters,
        search::now_ms(),
    )?)
}

/// Is the transcript behind an indexed path no longer on this machine? A packed
/// copy beside the path counts as there. A relative path (a relative
/// `WEND_PROJECTS`) cannot be judged from another folder and counts as there.
fn gone(path: &str) -> bool {
    if let Some(id) = path.strip_prefix("opencode:") {
        return opencode_ids().is_some_and(|ids| !ids.contains(id));
    }
    let plain = path
        .strip_suffix(".gz")
        .or_else(|| path.strip_suffix(".zst"))
        .unwrap_or(path);
    ["", ".gz", ".zst"]
        .iter()
        .all(|ext| missing(&format!("{plain}{ext}")))
}

/// The session ids in opencode's database, read once. `None` when the database
/// is there but cannot be read.
fn opencode_ids() -> Option<&'static HashSet<String>> {
    static IDS: OnceLock<Option<HashSet<String>>> = OnceLock::new();
    IDS.get_or_init(|| {
        let ids = RefCell::new(HashSet::new());
        if let Some(db) = config::opencode_db_path().ok()? {
            // Keeps nothing, so no message is read.
            let note = |id: &str, _, _| {
                ids.borrow_mut().insert(id.to_string());
                false
            };
            wend_core::index::opencode::export_sessions(&db, &note).ok()?;
        }
        Some(ids.into_inner())
    })
    .as_ref()
}

/// How many sessions have no transcript left anywhere they were indexed from
/// (a moved one keeps its old row too).
fn transcripts_gone(store: &Store) -> Result<usize> {
    let mut there = HashMap::new();
    for s in store.all_sessions()? {
        let path = store.session_file_path(s.pk)?;
        *there.entry((s.source, s.session_id)).or_insert(false) |= !path.is_some_and(|p| gone(&p));
    }
    Ok(there.values().filter(|there| !**there).count())
}

/// Is there no file at this path? A relative one counts as there.
fn missing(path: &str) -> bool {
    let path = std::path::Path::new(path);
    path.is_absolute() && !path.exists()
}

/// Is the session in the local index *and* its transcript still on disk? An
/// offloaded session stays in the index but its file is gone.
fn on_this_machine(id: &str) -> bool {
    let Ok(store) = fresh::open() else {
        return false;
    };
    let Ok(found) = store.find_sessions(id, 25) else {
        return false;
    };
    // More than one session: the local lookup says which ones.
    if found.iter().any(|s| s.session_id != found[0].session_id) {
        return true;
    }
    // A session that came back from the cloud has a row for each folder it was in.
    found
        .iter()
        .any(|s| matches!(store.session_file_path(s.pk), Ok(Some(p)) if !gone(&p)))
}

fn indexed(id: &str) -> bool {
    fresh::open()
        .and_then(|store| Ok(store.find_sessions(id, 1)?))
        .is_ok_and(|found| !found.is_empty())
}

/// Print search hits (local and cloud share the format).
fn print_hits(hits: &[SearchHit]) {
    for (i, h) in hits.iter().enumerate() {
        let id = match wend_core::why::subagent_parent(std::path::Path::new(&h.file_path)) {
            Some(parent) => format!("{}, a subagent of {}", h.session_id, short(parent)),
            None => h.session_id.clone(),
        };
        let head = hit_head(i, &h.source, &h.project, &h.title, &id, h.last_ts);
        let line = format!("{head}\n{}", render::wrap("    ", 4, &h.snippet));
        println!("{}", render::safe(&line));
    }
}

/// `1. 3d ago  [claude|payments] Fix the webhook retry · 1f3a9c22-...`: the
/// first line of every hit, wrapped. The caller makes it safe to print.
fn hit_head(
    i: usize,
    source: &str,
    project: &str,
    title: &str,
    id: &str,
    ts: Option<i64>,
) -> String {
    let start = format!("{}. {}  ", i + 1, cloud::age(ts, search::now_ms()));
    let text = format!("[{source}|{project}] {} · {id}", title_or(title));
    render::wrap(&start, 4, &text)
}

/// Said instead of hits: the likeliest way to one, and how many sessions were
/// searched when that is known (`sessions`) and no filter left some out.
fn no_matches(query: &str, sessions: Option<i64>, filters: &search::SearchFilters) -> String {
    let given: Vec<&str> = [
        ("--role", filters.role.is_some()),
        ("--source", filters.source.is_some()),
        ("--project", filters.project.is_some()),
        ("--since", filters.since_ms.is_some()),
    ]
    .into_iter()
    .filter_map(|(name, set)| set.then_some(name))
    .collect();
    if !given.is_empty() {
        let given = given.join(", ");
        return format!("no matches for {query:?}\nTry it without {given}.");
    }
    let searched = match sessions {
        Some(1) => " in 1 session".into(),
        Some(n) => format!(" in {n} sessions"),
        None => String::new(),
    };
    format!("no matches for {query:?}{searched}\nTry another word for it; one word is enough.")
}

/// What to do with a hit, for a person at a terminal only: agents and
/// scripts read the hits.
fn print_next(hit: &SearchHit) {
    use std::io::IsTerminal;
    if std::io::stdout().is_terminal() && std::io::stderr().is_terminal() {
        eprintln!("\n{}", render::safe(&next_steps(hit)));
    }
}

/// The start of a subagent's id is shared by many, and only its parent session
/// can be resumed.
fn next_steps(hit: &SearchHit) -> String {
    let id = &hit.session_id;
    match wend_core::why::subagent_parent(std::path::Path::new(&hit.file_path)) {
        Some(parent) => format!(
            "read one: wend show {id}\nreopen its session: wend resume {}",
            short(parent)
        ),
        None => format!(
            "read one: wend show {0}\nreopen it: wend resume {0}",
            short(id)
        ),
    }
}

/// Print the command that resumes a session in its own agent CLI.
fn print_resume(sess: &SessionRef) {
    if let Some(cwd) = &sess.project_path {
        if !std::path::Path::new(cwd).is_dir() {
            // Claude Code opens a session by its id from any folder.
            if sess.source == "claude" {
                eprintln!(
                    "{}",
                    render::safe(&format!(
                        "{cwd} no longer exists; run this in the folder you want to go on in"
                    ))
                );
                let gone = SessionRef {
                    project_path: None,
                    ..sess.clone()
                };
                println!("{}", resume_command(&gone));
                return;
            }
            eprintln!(
                "{}",
                render::safe(&format!(
                    "warning: project dir no longer exists: {cwd} (the cd will fail; resume manually from another dir if needed)"
                ))
            );
        }
    }
    println!("{}", resume_command(sess));
}

/// The command that resumes a session in its own agent CLI, sanitized (the
/// path and id may come from wend cloud). The `cd` matters because the
/// session is rooted in its original working directory.
fn resume_command(sess: &SessionRef) -> String {
    let resume_cmd = match sess.source.as_str() {
        "codex" => "codex resume",
        "opencode" => "opencode run --session",
        _ => "claude --resume",
    };
    let resume_cmd = format!("{resume_cmd} {}", render::shell_quote(&sess.session_id));
    render::safe(&match &sess.project_path {
        Some(cwd) => format!("cd {} && {resume_cmd}", render::shell_quote(cwd)),
        None => resume_cmd,
    })
}

/// Which part of a transcript `show` prints.
struct Window {
    head: Option<usize>,
    tail: Option<usize>,
    range: Option<String>,
    count: bool,
}

/// Print a session header and the chosen window of its rendered messages.
fn print_transcript(
    sess: &SessionRef,
    chunks: Vec<String>,
    header_extra: Option<String>,
    recovered: bool,
    w: Window,
) -> Result<()> {
    let total = chunks.len();

    // --count: just the number.
    if w.count {
        println!("{total}");
        return Ok(());
    }

    // Pick the window [start..end) (0-based). Priority: range > head >
    // tail > a soft default cap so a huge session doesn't flood the term.
    const DEFAULT_CAP: usize = 200;
    let (start, end, note): (usize, usize, Option<String>) = if let Some(r) = &w.range {
        let (a, b) = parse_range(r)?; // 1-based inclusive
        let s = a.saturating_sub(1).min(total);
        let e = b.min(total).max(s);
        (
            s,
            e,
            Some(format!("messages {} to {} of {total}", s + 1, e)),
        )
    } else if let Some(n) = w.head {
        let e = n.min(total);
        (0, e, Some(format!("first {e} of {total}")))
    } else if let Some(n) = w.tail {
        let s = total.saturating_sub(n);
        (s, total, Some(format!("last {} of {total}", total - s)))
    } else if total > DEFAULT_CAP {
        // --recovered: the hidden early history is what you want → from start.
        if recovered {
            (
                0,
                DEFAULT_CAP,
                Some(format!("first {DEFAULT_CAP} of {total}")),
            )
        } else {
            (
                total - DEFAULT_CAP,
                total,
                Some(format!("last {DEFAULT_CAP} of {total}")),
            )
        }
    } else {
        (0, total, None)
    };

    let title = if sess.title.is_empty() {
        "(untitled)"
    } else {
        &sess.title
    };
    // The transcript may come from wend cloud: every line is sanitized.
    let say = |s: &str| println!("{}", render::safe(s));
    say(&format!("# {title}  [{}]", sess.session_id));
    say(&format!("  source: {}", sess.source));
    if let Some(p) = &sess.project_path {
        say(&format!("  project: {p}"));
    }
    println!("  {total} messages");
    if let Some(h) = header_extra {
        println!("{h}");
    }
    if let Some(note) = note {
        println!("  showing {note}  (--head N / --tail N / --range A:B / --count)");
    }
    for (i, c) in chunks[start..end].iter().enumerate() {
        say(&format!("\n[{}] {c}", start + i + 1));
    }
    Ok(())
}

/// Resolve a short session-id prefix to exactly one session, or report candidates.
fn resolve_or_report(store: &Store, id: &str) -> Result<SessionRef> {
    let candidates = store.find_sessions(id, 25)?;
    match candidates.len() {
        0 => anyhow::bail!("no session matching '{id}'; run `wend search` to find one"),
        1 => Ok(candidates.into_iter().next().unwrap()),
        n => {
            // an exact full-id match disambiguates
            if let Some(exact) = candidates.iter().find(|s| s.session_id == id) {
                return Ok(exact.clone());
            }
            // Codex subagents are indexed under their session's id: still one.
            if candidates[1..]
                .iter()
                .all(|s| s.session_id == candidates[0].session_id)
            {
                return Ok(candidates[0].clone());
            }
            eprintln!("ambiguous id '{id}': {n} sessions match:");
            for c in &candidates {
                let title = if c.title.is_empty() {
                    "(untitled)"
                } else {
                    &c.title
                };
                eprintln!(
                    "  {}  [{}|{}]  {title}",
                    short(&c.session_id),
                    c.source,
                    c.project_path.as_deref().unwrap_or("?")
                );
            }
            anyhow::bail!("disambiguate with a longer id prefix");
        }
    }
}

fn short(session_id: &str) -> &str {
    match session_id.char_indices().nth(8) {
        Some((end, _)) => &session_id[..end],
        None => session_id,
    }
}

/// Empty for Claude Code (the historical default); ` · <source>` otherwise, so
/// mixed-source trees stay readable without changing claude-only output.
fn source_tag(source: &str) -> String {
    if source == "claude" {
        String::new()
    } else {
        format!(" · {source}")
    }
}

fn title_or(t: &str) -> &str {
    if t.is_empty() {
        "(untitled)"
    } else {
        t
    }
}

/// Parse a 1-based inclusive range like `10:20` or `10-20` into `(start, end)`.
fn parse_range(s: &str) -> Result<(usize, usize)> {
    let parts: Vec<&str> = s.splitn(2, [':', '-']).collect();
    if parts.len() != 2 {
        anyhow::bail!("range must be A:B, e.g. 10:20");
    }
    let a: usize = parts[0]
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("bad range start: {:?}", parts[0]))?;
    let b: usize = parts[1]
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("bad range end: {:?}", parts[1]))?;
    if a < 1 {
        anyhow::bail!("range is 1-based; start must be >= 1");
    }
    if b < a {
        anyhow::bail!("range end ({b}) is before start ({a})");
    }
    Ok((a, b))
}

/// Render one stored message into a printable chunk, or `None` if it has no
/// visible body (empty graph nodes like system/progress).
fn render_message_chunk(
    content_json: &str,
    role: &Option<String>,
    rec_type: &str,
    pre_compaction: bool,
) -> Option<String> {
    let blocks: Vec<Block> = serde_json::from_str(content_json).unwrap_or_default();
    let body = render::render_blocks(&blocks);
    if body.trim().is_empty() {
        return None;
    }
    let who = role.clone().unwrap_or_else(|| rec_type.to_string());
    let tag = if pre_compaction {
        "  ⟨pre-compaction · hidden by UI⟩"
    } else {
        ""
    };
    Some(format!("## {who}{tag}\n{}", body.trim_end()))
}

fn opt_num(n: Option<i64>) -> String {
    n.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string())
}

/// Initialize tracing to **stderr** (stdout is reserved for command output/JSON,
/// so the skill and shell pipes stay clean).
fn init_logging(verbose: u8) {
    use tracing_subscriber::{fmt, EnvFilter};

    let default_level = match verbose {
        0 => "warn",
        1 => "info",
        2 => "debug",
        _ => "trace",
    };
    let filter =
        EnvFilter::try_from_env("WEND_LOG").unwrap_or_else(|_| EnvFilter::new(default_level));

    fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();
}

/// Collapse to one line and cap by chars, so a long opening ask stays readable
/// and multi-byte text is never cut mid-character.
fn one_line(s: &str, n: usize) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= n {
        joined
    } else {
        format!("{}…", joined.chars().take(n).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::{check_terminal, parse_range, resume_command};

    #[test]
    fn sharing_commands_need_a_person_or_an_explicit_opt_in() {
        let err = check_terminal("wend share", false, None)
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "wend share changes what you share; run it yourself in a terminal"
        );
        assert!(!err.contains("WEND_"), "the override is never advertised");
        assert!(check_terminal("wend share", false, Some("0")).is_err());
        assert!(check_terminal("wend share", false, Some("1")).is_ok());
        assert!(check_terminal("wend share", true, None).is_ok());
    }

    #[test]
    fn resume_commands_from_cloud_data_are_sanitized() {
        let sess = wend_core::store::SessionRef {
            pk: 0,
            session_id: "7242d5ee-3e5c-43aa-89e6-ce3b2754602c".into(),
            source: "claude".into(),
            project_path: Some("/x/\u{1b}]0;pwn\u{7}\u{202e}repo".into()),
            title: String::new(),
        };
        let line = resume_command(&sess);
        assert!(
            !line.contains('\u{1b}') && !line.contains('\u{202e}'),
            "{line:?}"
        );
        assert!(line.ends_with("claude --resume 7242d5ee-3e5c-43aa-89e6-ce3b2754602c"));
    }

    #[test]
    fn a_hostile_path_or_id_stays_one_quoted_word() {
        let sess = wend_core::store::SessionRef {
            pk: 0,
            session_id: "s1;touch canary".into(),
            source: "codex".into(),
            project_path: Some("/w/a;touch canary&b".into()),
            title: String::new(),
        };
        assert_eq!(
            resume_command(&sess),
            "cd '/w/a;touch canary&b' && codex resume 's1;touch canary'"
        );
    }

    #[test]
    fn parse_range_accepts_colon_and_dash() {
        assert_eq!(parse_range("3:5").unwrap(), (3, 5));
        assert_eq!(parse_range("10-20").unwrap(), (10, 20));
        assert_eq!(parse_range(" 1 : 9 ").unwrap(), (1, 9));
    }

    #[test]
    fn parse_range_rejects_bad_input() {
        assert!(parse_range("0:5").is_err()); // 1-based
        assert!(parse_range("20:5").is_err()); // end < start
        assert!(parse_range("abc").is_err());
        assert!(parse_range("5").is_err());
    }
}
