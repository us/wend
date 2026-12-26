//! One session shared with a team: `wend share <session>`, `/wend:share`
//! inside Claude Code, and `wend unshare <session>`.

use super::*;
use crate::sync::one::{self, One, Ready};

/// One session shared on its own, as the server lists it.
#[derive(Deserialize)]
pub(super) struct SessionShare {
    member: String,
    session_id: String,
    name: String,
    /// Teammates can read it: it is synced and indexed.
    #[serde(default)]
    ready: bool,
}

/// The least characters of a session id that name one here.
const SHORT: usize = 8;

/// Enough of `id` to name one session. Codex ids start with the time, so
/// their first characters repeat: those, and opencode's, are printed whole.
fn arg(source: &str, id: &str) -> String {
    match source {
        "claude" => crate::short(id).to_string(),
        _ => shell_quote(id),
    }
}

/// `wend team ls`: the sessions shared on their own.
pub(super) fn ls_lines(all: &Teams, t: &Team) -> Vec<String> {
    if t.session_shares.is_empty() {
        return Vec::new();
    }
    let mut out = vec!["  sessions shared on their own:".to_string()];
    out.extend(t.session_shares.iter().map(|s| {
        format!(
            "    {}  by {}  {}{}",
            s.name,
            all.who(&s.member),
            s.session_id,
            if s.ready { "" } else { "  (not readable yet)" }
        )
    }));
    out
}

fn messages(n: usize) -> String {
    format!("{n} message{}", if n == 1 { "" } else { "s" })
}

fn removed_line(s: &One) -> String {
    if s.is_cloud_copy() {
        return "Shared from your cloud copy; known secrets were removed when it was uploaded"
            .into();
    }
    let n: usize = s.removed.values().sum();
    let mut line = match n {
        0 => "No known secret found in it".to_string(),
        _ => {
            let rules: Vec<String> = s.removed.iter().map(|(r, n)| format!("{r} {n}")).collect();
            format!(
                "Known secrets removed in {n} place{}: {}",
                if n == 1 { "" } else { "s" },
                rules.join(", ")
            )
        }
    };
    if s.dropped > 0 {
        line.push_str(&format!(
            "; {} tool outputs, images or binaries dropped",
            s.dropped
        ));
    }
    line
}

/// What would be shared, and with whom, before anything is uploaded.
fn preview(all: &Teams, t: &Team, s: &One) -> Vec<String> {
    let mut out = vec![
        format!("To share with {}: {}", t.name, s.name),
        format!(
            "{} session {}, {}",
            s.source,
            s.session_id,
            messages(s.messages)
        ),
        members_line(all, t),
        removed_line(s),
    ];
    if s.blanked > 0 {
        out.push(format!(
            "{} lines inherited from a teammate's session left out",
            s.blanked
        ));
    }
    out.push(String::new());
    out.push(format!(
        "Everyone in {}, now or later, can read and search this whole session: what you and the agent wrote, tool output such as file contents, and what your setup adds to it, such as CLAUDE.md. Your other sessions stay private. Secrets matching known patterns are removed; anything the patterns miss is visible.",
        t.name
    ));
    let others: Vec<&str> = all
        .teams
        .iter()
        .filter(|o| o.id != t.id)
        .filter(|o| {
            o.shares
                .iter()
                .any(|sh| all.me.as_deref() == Some(sh.member.as_str()))
        })
        .map(|o| o.name.as_str())
        .collect();
    if !others.is_empty() {
        out.push(format!(
            "You share repositories or folders with {} too: if this session belongs to one of them, they can read it as well.",
            others.join(", ")
        ));
    }
    out.push(if s.is_cloud_copy() {
        "Only what your cloud account holds is shared, not what you add on this machine later."
            .into()
    } else if s.synced {
        "This machine syncs, so what you add to the session later is shared too.".into()
    } else {
        "What you add to the session later stays here until you share it again.".into()
    });
    out
}

/// Upload, share, wait until teammates can read it. The lines to print. Once
/// the share exists nothing here is an error: it must not read as "not shared".
fn send(client: &Client, t: &Team, s: &One) -> Result<Vec<String>> {
    let lock = sync::lock_wait(60)?;
    one::upload(client, s)?;
    let put = client.put_json(
        &format!(
            "/v1/teams/{}/sessions/{}/share",
            seg(&t.id),
            seg(&s.session_id)
        ),
        &json!({ "name": s.name }),
    );
    drop(lock);
    let close = format!("`wend unshare {}`", arg(s.source, &s.session_id));
    if let Err(e) = put {
        if sync::server_status(&e).is_some_and(|status| status < 500) {
            return Err(cloud::unsupported("wend share <session>")(e));
        }
        // The answer got lost, not necessarily the share.
        return Ok(vec![
            format!("This session may be shared with {} already: {e:#}", t.name),
            format!("`wend team ls` shows whether it is. Sharing it again is safe; {close} closes the link."),
        ]);
    }
    let mut out = vec![
        format!("Shared with {}: {}", t.name, s.name),
        format!(
            "{}/sessions/{}?team={}",
            client.server,
            seg(&s.session_id),
            seg(&t.id)
        ),
        String::new(),
        format!("{}. {}.", messages(s.messages), removed_line(s)),
        format!(
            "Only members of {} can open the link, signed in. {close} closes it.",
            t.name
        ),
    ];
    match one::wait_ready(client, s) {
        Ready::Yes => {}
        Ready::NotYet => {
            out.push("wend cloud is still indexing it: the link works in a moment.".into())
        }
        Ready::Failed => {
            return Ok(vec![
                format!(
                "Shared with {}, but wend cloud could not index this version, so the link does not show it.",
                t.name
            ),
                format!(
                    "If you shared or synced this session before, that version stays readable. {close} closes the link."
                ),
            ])
        }
    }
    Ok(out)
}

/// `wend share <session>`, at a terminal.
pub(super) fn share(team: Option<&str>, yes: bool, id: &str) -> Result<()> {
    let store = crate::fresh::open()?;
    let client = Client::load()?;
    // A session from another machine is known only to the cloud.
    let found = if store.find_sessions(id, 1)?.is_empty() {
        cloud::session(&client, id)?.session
    } else {
        crate::resolve_or_report(&store, id)?
    };
    let all = teams(&client)?;
    let t = all.pick(team)?;
    // Held only while wend works, not while the person reads the preview.
    let lock = sync::lock_wait(60)?;
    let s = one::find(&client, &found.source, &found.session_id, false)?;
    drop(lock);
    for l in preview(&all, t, &s) {
        say(&l);
    }
    if !yes
        && !confirm(
            "type `yes` to share it: ",
            "sharing needs your OK: run it in a terminal to read the preview, or pass --yes",
        )?
    {
        println!("nothing shared");
        return Ok(());
    }
    eprintln!("sharing...");
    for l in send(&client, t, &s)? {
        say(&l);
    }
    Ok(())
}

/// What Claude Code hands the hook when a person types `/wend:share`.
#[derive(Deserialize)]
struct Typed {
    session_id: String,
    #[serde(default)]
    transcript_path: String,
    #[serde(default)]
    command_args: String,
}

/// `/wend:share [team]` shows the preview, `/wend:share yes` shares. The
/// answer is shown to the person and the prompt never reaches the model.
pub fn hook() -> Result<()> {
    let var = |name| std::env::var(name).unwrap_or_default();
    // Only the plugin's hooks have it, not a shell an agent types into.
    if var("CLAUDE_PLUGIN_ROOT").is_empty() {
        bail!("this answers /wend:share in Claude Code; use `wend share <session id>`");
    }
    // `claude -p` or an SDK: a script, or an agent, typed the command.
    let scripted = var("CLAUDE_CODE_SESSION_ATTENDED") == "0"
        || var("CLAUDE_CODE_ENTRYPOINT").starts_with("sdk");
    let mut raw = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut raw)?;
    let typed: Typed = serde_json::from_str(&raw).context("reading the hook's input")?;
    let answer = if scripted {
        Err(anyhow::anyhow!(
            "only a person shares a session; type /wend:share in Claude Code, or run `wend share <session id>` in a terminal"
        ))
    } else {
        typed_share(&typed)
    };
    let reason = match answer {
        Ok(lines) => lines.join("\n"),
        Err(e) => format!("Nothing shared: {e:#}"),
    };
    println!(
        "{}",
        json!({ "decision": "block", "reason": safe(&reason) })
    );
    Ok(())
}

fn typed_share(typed: &Typed) -> Result<Vec<String>> {
    // The file is the session: its name is the id the index knows.
    let id = typed
        .transcript_path
        .rsplit(['/', '\\'])
        .next()
        .and_then(|n| n.strip_suffix(".jsonl"))
        .unwrap_or(&typed.session_id);
    let args = typed.command_args.trim();
    let client = Client::load()?;
    if args.eq_ignore_ascii_case("yes") {
        let Some(team) = one::take_preview(id)? else {
            return Ok(vec![
                "Nothing shared yet. Type /wend:share first to see what would go.".into(),
            ]);
        };
        let shared = teams(&client).and_then(|all| {
            let t = all.pick(Some(&team))?;
            let lock = sync::lock_wait(60)?;
            let s = one::find(&client, "claude", id, false)?;
            drop(lock);
            send(&client, t, &s)
        });
        if shared.is_err() {
            // Not shared: the same yes may try again.
            one::remember_preview(id, &team)?;
        }
        return shared;
    }
    let all = teams(&client)?;
    if args.is_empty() && all.teams.len() > 1 {
        let mut out = vec!["You are in more than one team. Type one of these:".to_string()];
        out.extend(
            all.teams
                .iter()
                .map(|t| format!("  /wend:share {}", t.name)),
        );
        return Ok(out);
    }
    let t = all.pick(Some(args.trim_matches(['"', '\''])))?;
    let s = one::find(&client, "claude", id, true)?;
    let mut out = preview(&all, t, &s);
    one::remember_preview(id, &t.id)?;
    out.push(String::new());
    out.push("Nothing has been uploaded. Type /wend:share yes to share it.".into());
    Ok(out)
}

/// The caller's session shares `n` names, by session id, by the start of one
/// or by name: one session, in every team of `scope` it is shared with.
fn named<'a>(
    all: &Teams,
    scope: &[&'a Team],
    n: &str,
) -> Result<Vec<(&'a Team, &'a SessionShare)>> {
    let found: Vec<(&Team, &SessionShare)> = scope
        .iter()
        .flat_map(|t| t.session_shares.iter().map(move |s| (*t, s)))
        .filter(|(_, s)| all.me.as_deref().is_none_or(|m| m == s.member))
        .filter(|(_, s)| {
            s.session_id == n || s.name == n || (n.len() >= SHORT && s.session_id.starts_with(n))
        })
        .collect();
    let mut ids: Vec<&str> = found.iter().map(|(_, s)| s.session_id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.len() > 1 {
        bail!(
            "'{n}' names {} shared sessions:\n  {}\nrun `wend unshare <session id>` for the one to close",
            ids.len(),
            ids.join("\n  ")
        );
    }
    Ok(found)
}

/// Close the link to one session. `false` when `n` names no session share.
pub(super) fn unshare(
    client: &Client,
    all: &Teams,
    scope: &[&Team],
    n: &str,
    yes: bool,
) -> Result<bool> {
    let targets = named(all, scope, n)?;
    if targets.is_empty() {
        return Ok(false);
    }
    for (t, s) in &targets {
        say(&format!("stop sharing {} with {}?", s.name, t.name));
    }
    if !yes
        && !confirm(
            "type `yes` to close the link: ",
            "unsharing needs your OK: run `wend unshare` in a terminal, or pass --yes",
        )?
    {
        println!("nothing removed");
        return Ok(true);
    }
    for (t, s) in &targets {
        let reply = client.delete(&format!(
            "/v1/teams/{}/sessions/{}/share",
            seg(&t.id),
            seg(&s.session_id)
        ))?;
        say(&match reply["still_shared_by"].as_str() {
            Some(by) => format!(
                "the link is closed, but your share {by} still covers {}: {} can read it until you `wend unshare {}`",
                s.name,
                t.name,
                shell_quote(by)
            ),
            None => format!(
                "unshared {} from {}; the link no longer opens there. Your own copy stays in your account.",
                s.name, t.name
            ),
        });
    }
    Ok(true)
}
