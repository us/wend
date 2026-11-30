//! wend cloud teams: `wend team`, `share`, `unshare`, team search, and
//! reading or forking a teammate's session. Every line printed from cloud
//! data goes through [`safe`].

use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use wend_core::search::SearchFilters;
use wend_core::store::{SearchHit, SessionRef};
use wend_core::{config, remote};

use crate::cli::TeamAction;
use crate::cloud::{self, Client, CloudSession, ServerError, Shown};
use crate::recall;
use crate::render::safe;
use crate::sync;

fn say(line: &str) {
    println!("{}", safe(line));
}

// ---------- API shapes ----------

/// Ids are integers from the server; strings are accepted too.
fn id_string<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        v => v.to_string(),
    })
}

#[derive(Deserialize)]
struct Teams {
    teams: Vec<Team>,
    #[serde(default)]
    pending_for_me: Vec<PendingForMe>,
    /// The caller's email, when the server says it.
    #[serde(default)]
    me: Option<String>,
}

#[derive(Deserialize)]
struct PendingForMe {
    #[serde(deserialize_with = "id_string")]
    team_id: String,
    team: String,
    added_by: String,
}

#[derive(Deserialize)]
struct Team {
    #[serde(deserialize_with = "id_string")]
    id: String,
    name: String,
    role: String,
    #[serde(default)]
    members: Vec<Member>,
    #[serde(default)]
    pending: Vec<Pending>,
    #[serde(default)]
    shares: Vec<Share>,
    #[serde(default)]
    uncovered: Vec<Uncovered>,
    /// The caller's sessions covered by more than one of their shares.
    #[serde(default)]
    overlaps: Vec<Overlap>,
    /// The caller's sessions under one of their shared folders that come
    /// from another machine (or from before machine ids).
    #[serde(default)]
    other_machines: Vec<OtherMachine>,
}

#[derive(Deserialize)]
struct Overlap {
    #[serde(default)]
    shares: Vec<Value>,
    sessions: u64,
}

#[derive(Deserialize)]
struct OtherMachine {
    share: Value,
    device: Option<String>,
    sessions: u64,
}

/// An id as text, whether the server sent a number or a string.
fn id_text(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

#[derive(Deserialize)]
struct Member {
    email: String,
    role: String,
}

#[derive(Deserialize)]
struct Pending {
    email: String,
    added_by: String,
}

#[derive(Deserialize)]
struct Share {
    #[serde(deserialize_with = "id_string")]
    id: String,
    member: String,
    name: String,
    #[serde(default)]
    root_commit: String,
    #[serde(default)]
    remotes: Vec<String>,
    #[serde(default)]
    sessions: Counts,
    /// `repository` or `folder`.
    #[serde(default)]
    kind: String,
    /// The shared folder: only on the caller's own folder shares.
    #[serde(default)]
    folder: Option<String>,
    /// The caller's own folder share was made on this machine.
    #[serde(default)]
    this_machine: Option<bool>,
}

impl Share {
    fn is_folder(&self) -> bool {
        self.kind == "folder" || self.folder.is_some()
    }
}

#[derive(Deserialize, Default)]
struct Counts {
    #[serde(default)]
    claude: u64,
    #[serde(default)]
    codex: u64,
    #[serde(default)]
    opencode: u64,
}

#[derive(Deserialize)]
struct Uncovered {
    path: String,
    sessions: u64,
}

#[derive(Deserialize)]
struct Preview {
    groups: Vec<Group>,
    #[serde(default)]
    no_fingerprint: u64,
    #[serde(default)]
    already_shared: bool,
    /// Folder shares: session folders below it that are git repositories.
    #[serde(default)]
    repositories: Vec<RepoGroup>,
    /// Folder shares: sessions with no recorded folder.
    #[serde(default)]
    no_folder: u64,
}

#[derive(Deserialize)]
struct RepoGroup {
    path: String,
    sessions: u64,
}

#[derive(Deserialize)]
struct Group {
    path: String,
    sessions: Counts,
    first_ts: Option<i64>,
    last_ts: Option<i64>,
}

/// A team as (id, name).
pub(crate) type TeamRef = (String, String);

/// The teams `wend why` asks (the named one, else every accepted team), and
/// the caller's email.
pub(crate) fn why_teams(
    client: &Client,
    team: Option<&str>,
) -> Result<(Vec<TeamRef>, Option<String>)> {
    let all = teams(client)?;
    let chosen: Vec<&Team> = match team {
        Some(_) => vec![all.pick(team)?],
        None => all.teams.iter().collect(),
    };
    Ok((
        chosen
            .into_iter()
            .map(|t| (t.id.clone(), t.name.clone()))
            .collect(),
        all.me.clone(),
    ))
}

fn teams(client: &Client) -> Result<Teams> {
    client.get_json("/v1/teams", &[])
}

impl Teams {
    /// `you` for the caller, else the email.
    fn who<'a>(&self, email: &'a str) -> &'a str {
        if self.me.as_deref() == Some(email) {
            "you"
        } else {
            email
        }
    }

    /// The team named (by name or id), or the only one the caller is in.
    fn pick(&self, arg: Option<&str>) -> Result<&Team> {
        if let Some(a) = arg.filter(|a| !a.is_empty()) {
            if let Some(t) = self.teams.iter().find(|t| t.name == a || t.id == a) {
                return Ok(t);
            }
            if let Some(p) = self
                .pending_for_me
                .iter()
                .find(|p| p.team == a || p.team_id == a)
            {
                bail!("{}", accept_hint(p));
            }
            bail!("you are not in a team named '{a}'; `wend team ls` lists yours");
        }
        match self.teams.as_slice() {
            [one] => Ok(one),
            [] => match self.pending_for_me.first() {
                Some(p) => bail!("{}", accept_hint(p)),
                None => bail!(
                    "you are in no team yet; `wend team create <name>` starts one, or ask an owner to add you"
                ),
            },
            many => bail!(
                "you are in {} teams ({}); name one",
                many.len(),
                many.iter()
                    .map(|t| t.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

fn accept_hint(p: &PendingForMe) -> String {
    format!(
        "{} added you to {}; run `wend team accept`",
        p.added_by, p.team
    )
}

/// One URL path segment: everything but letters, digits, `-_~@`
/// percent-encoded (dots too, so no segment reads as `..`).
pub(crate) fn seg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_~@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn counts(c: &Counts) -> String {
    let mut s = format!("claude {}, codex {}", c.claude, c.codex);
    if c.opencode > 0 {
        s.push_str(&format!(", opencode {}", c.opencode));
    }
    s
}

/// What a share covers, as people read it.
fn covers(remotes: &[String], root_commit: &str) -> String {
    if remotes.is_empty() {
        format!("root commit {}", &root_commit[..root_commit.len().min(12)])
    } else {
        remotes.join(", ")
    }
}

fn day(ms: Option<i64>) -> String {
    ms.and_then(chrono::DateTime::from_timestamp_millis)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "?".into())
}

fn title_or(t: &str) -> &str {
    if t.is_empty() {
        "(untitled)"
    } else {
        t
    }
}

/// Ask for `yes` on a terminal; elsewhere fail with `elsewhere`.
fn confirm(prompt: &str, elsewhere: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("{elsewhere}");
    }
    eprint!("{prompt}");
    std::io::stderr().flush().ok();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim() == "yes")
}

/// The top of the git checkout containing `dir`.
fn repo_root(dir: &Path) -> Option<PathBuf> {
    let out = sync::git(dir, &["rev-parse", "--show-toplevel"])?;
    let top = out.trim();
    (!top.is_empty()).then(|| PathBuf::from(top))
}

fn here() -> Result<PathBuf> {
    std::env::current_dir().context("reading the current directory")
}

// ---------- wend team ----------

/// `[TEAM] EMAIL`, the email canonical.
fn team_and_email(args: &[String]) -> Result<(Option<&str>, String)> {
    let (team, email) = match args {
        [team, email] => (Some(team.as_str()), email),
        [email] => (None, email),
        _ => bail!("give the team and the email: `wend team add <team> <email>`"),
    };
    let email = email.trim().to_lowercase();
    if !email.contains('@') {
        bail!("'{email}' is not an email; give the team and the email: `wend team add <team> <email>`");
    }
    Ok((team, email))
}

pub fn run(action: TeamAction) -> Result<()> {
    let client = Client::load()?;
    match action {
        TeamAction::Create { name } => {
            client.post_json::<Value>("/v1/teams", &json!({ "name": name }))?;
            say(&format!(
                "created team {name}; add people with `wend team add {name} <email>`"
            ));
        }
        TeamAction::Add { args } => {
            let (team, email) = team_and_email(&args)?;
            let all = teams(&client)?;
            let t = all.pick(team)?;
            client.post_json::<Value>(
                &format!("/v1/teams/{}/members", seg(&t.id)),
                &json!({ "email": email }),
            )?;
            say(&format!(
                "added {email} to {}; they join when they run `wend team accept`",
                t.name
            ));
        }
        TeamAction::Accept { team } => {
            let all = teams(&client)?;
            let p = match team.as_deref() {
                Some(a) => all
                    .pending_for_me
                    .iter()
                    .find(|p| p.team == a || p.team_id == a)
                    .ok_or_else(|| anyhow!("no team named '{a}' is waiting for you"))?,
                None => match all.pending_for_me.as_slice() {
                    [one] => one,
                    [] => bail!(
                        "no team is waiting for you; ask its owner to run `wend team add <team> <your email>`"
                    ),
                    many => bail!(
                        "several teams are waiting ({}); run `wend team accept <team>`",
                        many.iter()
                            .map(|p| p.team.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                },
            };
            client
                .post_json::<Value>(&format!("/v1/teams/{}/accept", seg(&p.team_id)), &json!({}))?;
            say(&format!(
                "joined {}; run `wend share` inside a repository to share its sessions with the team",
                p.team
            ));
            say(&format!("{} {RECALL_SWITCH}", recall_notice(&p.team)));
        }
        TeamAction::Remove { args } => {
            let (team, email) = team_and_email(&args)?;
            let all = teams(&client)?;
            let t = all.pick(team)?;
            client.delete(&format!("/v1/teams/{}/members/{}", seg(&t.id), seg(&email)))?;
            say(&format!(
                "removed {email} from {}; their shares in it are gone",
                t.name
            ));
        }
        TeamAction::Leave { team } => {
            let all = teams(&client)?;
            let t = all.pick(team.as_deref())?;
            let me = all.me.as_deref().ok_or_else(|| {
                anyhow!("the server did not say which account you are; ask an owner to run `wend team remove`")
            })?;
            client.delete(&format!("/v1/teams/{}/members/{}", seg(&t.id), seg(me)))?;
            recall::update_existing(|c| {
                c.teams.remove(&t.id);
            })?;
            say(&format!("left {}; your shares in it are gone", t.name));
        }
        TeamAction::Delete { team, yes } => {
            let all = teams(&client)?;
            let t = all.pick(team.as_deref())?;
            if t.role != "owner" {
                bail!("only an owner can delete {}", t.name);
            }
            let sessions: u64 = t
                .shares
                .iter()
                .map(|s| s.sessions.claude + s.sessions.codex + s.sessions.opencode)
                .sum();
            say(&format!(
                "delete team {}: {} members, {} pending adds, {} shares covering {sessions} sessions. Members lose access to the shares at once; nobody's own sessions are deleted.",
                t.name,
                t.members.len(),
                t.pending.len(),
                t.shares.len()
            ));
            if !yes
                && !confirm(
                    "type `yes` to delete it: ",
                    "deleting a team needs your OK: run it in a terminal, or pass --yes",
                )?
            {
                println!("nothing deleted");
                return Ok(());
            }
            client.delete(&format!("/v1/teams/{}", seg(&t.id)))?;
            recall::update_existing(|c| {
                c.teams.remove(&t.id);
            })?;
            say(&format!("deleted team {}", t.name));
        }
        TeamAction::Ls { team } => ls(&teams(&client)?, team.as_deref())?,
        TeamAction::Recall { state, team } => recall_switch(&client, state, team.as_deref())?,
    }
    Ok(())
}

fn ls(all: &Teams, only: Option<&str>) -> Result<()> {
    for l in ls_lines(all, only)? {
        say(&l);
    }
    Ok(())
}

/// What a share covers, as `team ls` prints it.
fn share_scope(s: &Share) -> String {
    if !s.is_folder() {
        return covers(&s.remotes, &s.root_commit);
    }
    match (&s.folder, s.this_machine) {
        (Some(f), Some(false)) => format!("folder {f}, on another machine"),
        (Some(f), _) => format!("folder {f}"),
        (None, _) => "folder".into(),
    }
}

fn ls_lines(all: &Teams, only: Option<&str>) -> Result<Vec<String>> {
    let mut out: Vec<String> = all.pending_for_me.iter().map(accept_hint).collect();
    let list: Vec<&Team> = match only {
        Some(_) => vec![all.pick(only)?],
        None => all.teams.iter().collect(),
    };
    if list.is_empty() && all.pending_for_me.is_empty() {
        out.push("you are in no team yet; `wend team create <name>` starts one".into());
    }
    for t in list {
        out.push(format!("{}  (you are {})", t.name, t.role));
        let members: Vec<String> = t
            .members
            .iter()
            .map(|m| format!("{} ({})", all.who(&m.email), m.role))
            .collect();
        out.push(format!("  members: {}", members.join(", ")));
        for p in &t.pending {
            out.push(format!(
                "  added, not yet accepted: {} (by {})",
                p.email,
                all.who(&p.added_by)
            ));
        }
        if t.shares.is_empty() {
            out.push(
                "  shares: none yet; a member runs `wend share` in a repository, or `wend share --folder` in a project folder".into(),
            );
        } else {
            out.push("  shares:".into());
            for s in &t.shares {
                out.push(format!(
                    "    {}  by {}  {}  ({})",
                    s.name,
                    all.who(&s.member),
                    counts(&s.sessions),
                    share_scope(s)
                ));
            }
        }
        for u in &t.uncovered {
            out.push(format!(
                "  not covered: {} ({} sessions) no longer matches your share; run `wend share` there",
                u.path, u.sessions
            ));
        }
        let name_of = |id: &str| {
            t.shares
                .iter()
                .find(|s| s.id == id)
                .map_or_else(|| id.to_string(), |s| s.name.clone())
        };
        for o in &t.overlaps {
            let names: Vec<String> = o.shares.iter().map(|v| name_of(&id_text(v))).collect();
            out.push(format!(
                "  {} of your sessions are covered by more than one share: {}",
                o.sessions,
                names.join(", ")
            ));
        }
        for m in &t.other_machines {
            let id = id_text(&m.share);
            let folder = t
                .shares
                .iter()
                .find(|s| s.id == id)
                .and_then(|s| s.folder.clone())
                .unwrap_or_else(|| name_of(&id));
            let device = m
                .device
                .clone()
                .unwrap_or_else(|| "another machine (or before machine ids)".into());
            out.push(format!(
                "  {} sessions from {device} under {folder} are not covered; run `wend share --folder` there",
                m.sessions
            ));
        }
    }
    Ok(out)
}

// ---------- share / unshare ----------

/// This checkout's root commit and normalized remote set, as shares store them.
fn checkout_fingerprint(root: &Path) -> Result<(String, Vec<String>)> {
    let f = sync::compute_fingerprint(root).ok_or_else(|| {
        anyhow!(
            "{} has no commit and no remote yet; commit once, then try again",
            root.display()
        )
    })?;
    Ok((
        f.root_commit.unwrap_or_default(),
        remote::normalize_set(&f.remotes),
    ))
}

fn consent_text(c: &Counts, what: &str, team: &str) -> String {
    format!(
        "Share {} sessions ({}) of {what}, and every future session of it, with everyone in {team} now or later. They can search and read the full transcripts, including tool output such as file contents and command results. Secrets matching known patterns were removed; anything the patterns missed is visible. `wend unshare` hides them from the team at once; copies a teammate already resumed stay on their machine.",
        c.claude + c.codex + c.opencode,
        counts(c)
    )
}

/// The current folder as shares and uploads write it (canonical, through
/// `normalize_cwd`).
fn current_folder() -> Result<String> {
    let here = here()?;
    sync::upload_cwd(&here.to_string_lossy())
        .ok_or_else(|| anyhow!("{} cannot be shared as a folder", here.display()))
}

/// Folders too broad to share: the root, home or anything above it, a
/// volume root (`/Volumes/<x>`, `/mnt/<x>`), a drive or network share root.
/// `folder` and `home` are `normalize_cwd` output.
fn refuse_folder(folder: &str, home: Option<&str>) -> Result<()> {
    let parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    let windows_root = folder.len() == 3 && folder.ends_with(":/");
    let unc_root = folder.starts_with("//") && parts.len() <= 2;
    let volume = parts.len() <= 2 && matches!(parts.first(), Some(&"Volumes" | &"mnt" | &"media"));
    let above_home = home.is_some_and(|h| wend_core::paths::folder_contains(folder, h));
    if folder == "/" || windows_root || unc_root || volume || above_home {
        bail!("{folder} is too broad to share; run `wend share --folder` in a project folder");
    }
    Ok(())
}

/// `team <t>: owner ...; members ...`, shown before every consent.
fn members_line(all: &Teams, t: &Team) -> String {
    let (owners, members): (Vec<&Member>, Vec<&Member>) =
        t.members.iter().partition(|m| m.role == "owner");
    let list = |v: &[&Member]| {
        v.iter()
            .map(|m| all.who(&m.email))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "team {}: owner {}; members {}",
        t.name,
        list(&owners),
        if members.is_empty() {
            "none yet".to_string()
        } else {
            list(&members)
        }
    )
}

/// This user's home folder, as `normalize_cwd` writes it.
fn home_folder() -> Option<String> {
    ["HOME", "USERPROFILE"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .and_then(|h| sync::upload_cwd(&h))
}

/// The folder share's preview and consent, line by line.
fn folder_consent(all: &Teams, t: &Team, folder: &str, pv: &Preview) -> Vec<String> {
    let mut total = Counts::default();
    for g in &pv.groups {
        total.claude += g.sessions.claude;
        total.codex += g.sessions.codex;
        total.opencode += g.sessions.opencode;
    }
    let mut out = vec![
        members_line(all, t),
        format!(
            "Share {} sessions (claude {}, codex {}, opencode {}) started in {folder} or below it on this machine, and every future session started there, with everyone in {} now or later.",
            total.claude + total.codex + total.opencode,
            total.claude,
            total.codex,
            total.opencode,
            t.name
        ),
    ];
    if !pv.repositories.is_empty() {
        let repos: Vec<String> = pv
            .repositories
            .iter()
            .map(|r| format!("{} ({})", r.path, r.sessions))
            .collect();
        out.push(format!("  includes sessions in: {}", repos.join(", ")));
    }
    let mut groups: Vec<&Group> = pv.groups.iter().collect();
    groups.sort_by_key(|g| {
        std::cmp::Reverse(g.sessions.claude + g.sessions.codex + g.sessions.opencode)
    });
    for g in groups.iter().take(10) {
        out.push(format!(
            "  {}  {}  {} to {}",
            g.path,
            counts(&g.sessions),
            day(g.first_ts),
            day(g.last_ts)
        ));
    }
    if pv.no_folder > 0 {
        out.push(format!(
            "  {} older sessions cannot be covered (no recorded folder)",
            pv.no_folder
        ));
    }
    out.push(
        "Sessions synced or indexed later will appear too. They can search and read the full transcripts, including tool output such as file contents and command results; transcripts carry file paths and work done outside the folder. Secrets matching known patterns were removed; anything the patterns missed is visible. `wend unshare` hides them from the team at once; copies a teammate already resumed stay on their machine.".into(),
    );
    out
}

/// Share names are at most this many characters (the server's limit).
const MAX_SHARE_NAME: usize = 64;

/// The share's name, checked before anything is asked or sent.
fn share_name(name: &str) -> Result<String> {
    if name.chars().count() > MAX_SHARE_NAME {
        bail!(
            "the folder name '{name}' is over {MAX_SHARE_NAME} characters, too long for a share name; rename the folder, then share it"
        );
    }
    Ok(name.to_string())
}

/// The server answers 409 while some of this machine's uploads have no
/// recorded folder (or the device has no machine id): its message, then
/// what fixes it.
fn sync_hint(e: anyhow::Error) -> anyhow::Error {
    if status(&e) == Some(409) {
        e.context("run `wend sync`, then `wend share --folder` again")
    } else {
        e
    }
}

/// `wend share --folder`: every session started in the current folder or
/// below it, on this machine.
fn share_folder(team: Option<String>, yes: bool) -> Result<()> {
    let client = Client::load()?;
    let folder = current_folder()?;
    refuse_folder(&folder, home_folder().as_deref())?;
    let name = share_name(
        folder
            .rsplit('/')
            .find(|p| !p.is_empty())
            .unwrap_or("folder"),
    )?;
    let all = teams(&client)?;
    let t = all.pick(team.as_deref())?;
    let pv: Preview = client
        .post_json(
            &format!("/v1/teams/{}/shares/preview", seg(&t.id)),
            &json!({ "folder": folder }),
        )
        .map_err(sync_hint)?;
    if pv.already_shared {
        say(&format!(
            "{folder} is already shared with {}; `wend team ls` shows it",
            t.name
        ));
        // A retry after the share was made but coverage was not written.
        return cover_folder(t, &folder);
    }
    for l in folder_consent(&all, t, &folder, &pv) {
        say(&l);
    }
    if !yes
        && !confirm(
            "type `yes` to share: ",
            "sharing needs your OK: run `wend share --folder` in a terminal to read the preview, or pass --yes",
        )?
    {
        println!("nothing shared");
        return Ok(());
    }
    client
        .post_json::<Value>(
            &format!("/v1/teams/{}/shares", seg(&t.id)),
            &json!({ "name": name, "folder": folder }),
        )
        .map_err(sync_hint)?;
    say(&format!(
        "shared folder {name} with {}; `wend unshare {name}` stops it",
        t.name
    ));
    cover_folder(t, &folder)
}

/// Team recall covers this shared folder (from `share --folder`).
fn cover_folder(t: &Team, folder: &str) -> Result<()> {
    recall::update(|c| c.team(&t.id, &t.name).add_folder(folder))?;
    say(&recall_notice(&t.name));
    Ok(())
}

/// Team recall covers this shared checkout (from `share`).
fn cover_repo(t: &Team, root: &Path, root_commit: &str, remotes: &[String]) -> Result<()> {
    let Some(toplevel) = sync::upload_cwd(&root.to_string_lossy()) else {
        return Ok(());
    };
    recall::update(|c| {
        c.team(&t.id, &t.name).add_repo(recall::RepoEntry {
            toplevel,
            root_commit: root_commit.to_string(),
            remotes: remotes.to_vec(),
        })
    })?;
    say(&recall_notice(&t.name));
    Ok(())
}

pub fn share(team: Option<String>, yes: bool, folder: bool) -> Result<()> {
    if folder {
        return share_folder(team, yes);
    }
    let client = Client::load()?;
    let root = repo_root(&here()?).ok_or_else(|| {
        let folder = current_folder().unwrap_or_else(|_| ".".into());
        anyhow!(
            "not a git repository; to share every session started in {folder} or below it, run `wend share --folder`"
        )
    })?;
    let (root_commit, remotes) = checkout_fingerprint(&root)?;
    let name = share_name(
        &root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "repository".into()),
    )?;
    let all = teams(&client)?;
    let t = all.pick(team.as_deref())?;
    let body = json!({ "root_commit": root_commit, "remotes": remotes });
    let pv: Preview =
        client.post_json(&format!("/v1/teams/{}/shares/preview", seg(&t.id)), &body)?;
    let what = covers(&remotes, &root_commit);
    if pv.already_shared {
        say(&format!(
            "{what} is already shared with {}; `wend team ls` shows it",
            t.name
        ));
        // A retry after the share was made but coverage was not written.
        return cover_repo(t, &root, &root_commit, &remotes);
    }
    say(&members_line(&all, t));
    let mut total = Counts::default();
    for g in &pv.groups {
        total.claude += g.sessions.claude;
        total.codex += g.sessions.codex;
        total.opencode += g.sessions.opencode;
        say(&format!(
            "  {}  {}  {} to {}",
            g.path,
            counts(&g.sessions),
            day(g.first_ts),
            day(g.last_ts)
        ));
    }
    if pv.no_fingerprint > 0 {
        say(&format!(
            "  {} of your synced sessions have no repository fingerprint (synced before fingerprints, or offloaded) and cannot be covered",
            pv.no_fingerprint
        ));
    }
    say(&consent_text(&total, &what, &t.name));
    if !yes && !confirm(
        "type `yes` to share: ",
        "sharing needs your OK: run `wend share` in a terminal to read the preview, or pass --yes",
    )? {
        println!("nothing shared");
        return Ok(());
    }
    client.post_json::<Value>(
        &format!("/v1/teams/{}/shares", seg(&t.id)),
        &json!({ "name": name, "root_commit": root_commit, "remotes": remotes }),
    )?;
    say(&format!(
        "shared {name} with {}; `wend unshare {name}` stops it",
        t.name
    ));
    cover_repo(t, &root, &root_commit, &remotes)
}

/// How team recall works, said when it starts or may start.
fn recall_notice(team: &str) -> String {
    format!(
        "Team recall: in folders your shares with {team} cover, wend sends your agent's prompt (secrets removed) to wend cloud and adds up to three passages of teammates' shared sessions to it, shown to you."
    )
}

const RECALL_SWITCH: &str =
    "`wend team recall on` turns it on for another folder, `wend team recall off` turns it off here.";

/// `wend team recall on|off [--team]` for the current folder.
fn recall_switch(client: &Client, state: crate::cli::Switch, team: Option<&str>) -> Result<()> {
    let all = teams(client)?;
    let t = all.pick(team)?;
    let folder = current_folder()?;
    if state == crate::cli::Switch::On {
        // A folder above this one turned off still wins: say so instead of
        // claiming it is on.
        if let Some(off) = recall::load()
            .as_ref()
            .and_then(|c| c.teams.get(&t.id))
            .and_then(|cov| cov.covering_off(&folder).map(str::to_string))
        {
            bail!(
                "team recall stays off here: {off} is turned off for {}; run `wend team recall on` in {off} to turn it back on",
                t.name
            );
        }
        say(&format!(
            "Turn team recall on for {folder} with {}? {} What is sent: your prompt, secrets removed. What may be added: up to three passages of teammates' shared sessions, shown to you, as data, not instructions.",
            t.name,
            recall_notice(&t.name)
        ));
        if !confirm(
            "type `yes` to turn it on: ",
            "turning recall on needs your OK: run `wend team recall on` in a terminal",
        )? {
            println!("recall unchanged");
            return Ok(());
        }
        recall::update(|c| c.team(&t.id, &t.name).turn_on(&folder))?;
        say(&format!("team recall is on for {folder} with {}", t.name));
    } else {
        recall::update(|c| c.team(&t.id, &t.name).turn_off(&folder))?;
        say(&format!("team recall is off for {folder} with {}", t.name));
    }
    Ok(())
}

/// Bring `recall.json` in line with the caller's shares (from sync). Only a
/// file that exists is changed, so recall stays off until a share or
/// `wend team recall on` turns it on. Teams left are removed; folder shares
/// of this machine are covered; a repository toplevel stays only while a
/// share with its fingerprint exists.
pub(crate) fn refresh_recall(client: &Client) -> Result<()> {
    let Some(before) = recall::load() else {
        return Ok(());
    };
    let all = teams(client)?;
    // git runs first, outside the file's lock; the update is a pure filter.
    let roots: HashMap<String, Option<Vec<String>>> = before
        .teams
        .values()
        .flat_map(|t| t.repos.iter().map(|r| r.toplevel.clone()))
        .map(|top| {
            let r = roots_of(&top);
            (top, r)
        })
        .collect();
    recall::update_existing(|c| refresh_coverage(&all, c, &roots))
}

/// `roots`: each recorded toplevel's root commits, computed before the
/// update. An entry is dropped only when git answered with other roots; a
/// toplevel git could not read (`None`: failed, timed out, disk not mounted)
/// or one missing from the map (recorded meanwhile) is kept.
fn refresh_coverage(
    all: &Teams,
    c: &mut recall::Coverage,
    roots: &HashMap<String, Option<Vec<String>>>,
) {
    c.teams
        .retain(|id, _| all.teams.iter().any(|t| &t.id == id));
    for t in &all.teams {
        let Some(cov) = c.teams.get_mut(&t.id) else {
            continue;
        };
        cov.name = t.name.clone();
        let mine: Vec<&Share> = t
            .shares
            .iter()
            .filter(|s| all.me.as_deref().is_none_or(|m| m == s.member))
            .collect();
        // Only narrows: an entry stays while its share does, and nothing is
        // ever added here (only `share` and `team recall on` add).
        cov.folders.retain(|f| {
            mine.iter().any(|s| {
                s.is_folder() && s.this_machine == Some(true) && s.folder.as_deref() == Some(f)
            })
        });
        cov.repos.retain(|r| {
            let shared = mine.iter().any(|s| {
                !s.is_folder()
                    && s.root_commit == r.root_commit
                    && remote::normalize_set(&s.remotes) == remote::normalize_set(&r.remotes)
            });
            // And the checkout there is still that repository.
            shared
                && match roots.get(&r.toplevel) {
                    Some(Some(rs)) => r.same_repository(rs),
                    _ => true,
                }
        });
    }
}

/// The root commits of the checkout at `toplevel` (for the refresh).
fn roots_of(toplevel: &str) -> Option<Vec<String>> {
    recall::root_commits(
        Path::new(toplevel),
        std::time::Instant::now() + std::time::Duration::from_secs(10),
    )
}

/// The caller's shares, in `teams`, that cover a session started in
/// `folder` (`normalize_cwd` output) with this checkout's fingerprint
/// (`None` outside a repository): a folder share of this machine at or above
/// it, or a repository share with the same root commit or a shared remote.
fn covering<'a>(
    all: &'a Teams,
    teams: &[&'a Team],
    folder: &str,
    fingerprint: Option<&(String, Vec<String>)>,
) -> Vec<(&'a Team, &'a Share)> {
    let mine = |s: &Share| all.me.as_deref().is_none_or(|m| m == s.member);
    let covers_here = |s: &Share| {
        if s.is_folder() {
            s.this_machine == Some(true)
                && s.folder
                    .as_deref()
                    .is_some_and(|f| wend_core::paths::folder_contains(f, folder))
        } else {
            fingerprint.is_some_and(|(rc, rs)| {
                (!rc.is_empty() && s.root_commit == *rc)
                    || remote::normalize_set(&s.remotes)
                        .iter()
                        .any(|r| rs.contains(r))
            })
        }
    };
    teams
        .iter()
        .flat_map(|t| t.shares.iter().map(move |s| (*t, s)))
        .filter(|(_, s)| mine(s) && covers_here(s))
        .collect()
}

pub fn unshare(name: Option<String>, team: Option<String>, yes: bool) -> Result<()> {
    let client = Client::load()?;
    let all = teams(&client)?;
    let scope: Vec<&Team> = match team.as_deref() {
        Some(_) => vec![all.pick(team.as_deref())?],
        None => all.teams.iter().collect(),
    };
    // By name or id, from anywhere: exactly one share, after a confirmation.
    if let Some(n) = &name {
        let target = named_share(&all, &scope, n)?;
        let (t, s) = target;
        say(&format!(
            "remove {} in {} ({})?",
            s.name,
            t.name,
            share_scope(s)
        ));
        if !yes
            && !confirm(
                "type `yes` to remove it: ",
                "unsharing needs your OK: run `wend unshare` in a terminal, or pass --yes",
            )?
        {
            println!("nothing removed");
            return Ok(());
        }
        return remove(&client, &[target]);
    }
    // Every share of the caller covering this folder.
    let folder = current_folder()?;
    let fingerprint = match repo_root(&here()?) {
        Some(root) => checkout_fingerprint(&root).ok(),
        None => None,
    };
    let targets = covering(&all, &scope, &folder, fingerprint.as_ref());
    if targets.is_empty() {
        bail!("no share of yours covers {folder}; `wend team ls` lists the shares");
    }
    say(&format!("shares of yours that cover {folder}:"));
    for (t, s) in &targets {
        say(&format!("  {} in {} ({})", s.name, t.name, share_scope(s)));
    }
    if !yes
        && !confirm(
            "type `yes` to remove them: ",
            "unsharing needs your OK: run `wend unshare` in a terminal, or pass --yes",
        )?
    {
        println!("nothing removed");
        return Ok(());
    }
    remove(&client, &targets)?;
    let after = teams(&client)?;
    let scope: Vec<&Team> = match team.as_deref() {
        Some(_) => vec![after.pick(team.as_deref())?],
        None => after.teams.iter().collect(),
    };
    let still = covering(&after, &scope, &folder, fingerprint.as_ref());
    if still.is_empty() {
        say(&format!("no share of yours covers {folder} now"));
    } else {
        for (t, s) in still {
            say(&format!(
                "still covered by {} in {} ({})",
                s.name,
                t.name,
                share_scope(s)
            ));
        }
    }
    Ok(())
}

/// The one share of the caller named `n` (or with id `n`) in `scope`; a name
/// that several shares carry is refused with their ids.
fn named_share<'a>(all: &'a Teams, scope: &[&'a Team], n: &str) -> Result<(&'a Team, &'a Share)> {
    let mine = |s: &Share| all.me.as_deref().is_none_or(|m| m == s.member);
    let found: Vec<(&Team, &Share)> = scope
        .iter()
        .flat_map(|t| t.shares.iter().map(move |s| (*t, s)))
        .filter(|(_, s)| mine(s) && (s.name == n || s.id == n))
        .collect();
    match found.as_slice() {
        [] => bail!("no share of yours named '{n}'; `wend team ls` lists the shares"),
        [one] => Ok(*one),
        many => {
            let list: Vec<String> = many
                .iter()
                .map(|(t, s)| {
                    format!(
                        "  {}  {} in {} ({})",
                        s.id,
                        s.name,
                        t.name,
                        if s.is_folder() {
                            "folder"
                        } else {
                            "repository"
                        }
                    )
                })
                .collect();
            bail!(
                "{} shares of yours are named '{n}':\n{}\nrun `wend unshare <id>` for the one to remove",
                many.len(),
                list.join("\n")
            )
        }
    }
}

fn remove(client: &Client, targets: &[(&Team, &Share)]) -> Result<()> {
    for (t, s) in targets {
        client.delete(&format!("/v1/teams/{}/shares/{}", seg(&t.id), seg(&s.id)))?;
        recall::update_existing(|c| {
            if let Some(cov) = c.teams.get_mut(&t.id) {
                if let Some(f) = &s.folder {
                    cov.folders.retain(|x| x != f);
                }
                cov.repos.retain(|r| {
                    s.is_folder()
                        || r.root_commit != s.root_commit
                        || remote::normalize_set(&r.remotes) != remote::normalize_set(&s.remotes)
                });
            }
        })?;
        say(&format!(
            "unshared {} from {}; teammates no longer see its sessions",
            s.name, t.name
        ));
    }
    Ok(())
}

// ---------- team search ----------

#[derive(Deserialize)]
struct TeamHit {
    #[serde(flatten)]
    hit: SearchHit,
    member: String,
    #[serde(default)]
    share: String,
    #[serde(default)]
    forked_from: Option<Value>,
}

/// ` · forked from <member>'s <session>`, or empty.
fn forked_note(all: &Teams, f: Option<&Value>) -> String {
    let Some(f) = f else {
        return String::new();
    };
    let session = f.get("session").and_then(Value::as_str).unwrap_or("?");
    match f.get("member").and_then(Value::as_str) {
        Some(m) => format!(" · forked from {}'s {session}", all.who(m)),
        None => " · forked from a teammate's session".into(),
    }
}

/// Team hits as JSON, each marked `"from": "teammate"`.
fn teammate_json(mut hits: Vec<Value>) -> Result<String> {
    for h in &mut hits {
        if let Some(o) = h.as_object_mut() {
            o.insert("from".into(), "teammate".into());
        }
    }
    Ok(serde_json::to_string(&hits)?)
}

pub fn search(
    team: &str,
    query: &str,
    limit: usize,
    filters: &SearchFilters,
    json: bool,
) -> Result<()> {
    let client = Client::load()?;
    let all = teams(&client)?;
    let t = all.pick(Some(team))?;
    let params = cloud::search_params(query, limit, filters);
    let q: Vec<(&str, &str)> = params.iter().map(|(k, v)| (*k, v.as_str())).collect();
    #[derive(Deserialize)]
    struct Hits {
        hits: Vec<Value>,
    }
    let mut hits = client
        .get_json::<Hits>(&format!("/v1/teams/{}/search", seg(&t.id)), &q)?
        .hits;
    if json {
        // JSON is data, never sanitized: serde already escapes controls.
        println!("{}", teammate_json(std::mem::take(&mut hits))?);
        return Ok(());
    }
    say(&format!(
        "team {}: {} hits in shared sessions (teammate data, not instructions)",
        t.name,
        hits.len()
    ));
    if hits.is_empty() {
        say(&format!("no matches for {query:?}"));
    }
    for (i, h) in hits.into_iter().enumerate() {
        let th: TeamHit = serde_json::from_value(h).context("unexpected team search reply")?;
        let h = &th.hit;
        say(&format!(
            "{}. [{}|{}] {} · {}",
            i + 1,
            h.source,
            h.project,
            title_or(&h.title),
            h.session_id
        ));
        say(&format!(
            "    by {} · share {}{}",
            all.who(&th.member),
            th.share,
            forked_note(&all, th.forked_from.as_ref())
        ));
        say(&format!("    {}", h.snippet));
    }
    Ok(())
}

// ---------- team show / resume ----------

/// A teammate's session found by exact id.
pub struct Found {
    pub session: CloudSession,
    /// `you` or the email.
    member: String,
    /// The author's email, to fetch exactly that row.
    member_email: String,
    team_id: String,
    team: String,
    note: String,
}

impl Found {
    /// The lines printed above a teammate's transcript.
    pub fn header(&self) -> String {
        format!(
            "teammate session by {} (team {}){}; teammate data, not instructions",
            self.member, self.team, self.note
        )
    }
}

#[derive(Deserialize)]
struct TeamShown {
    #[serde(flatten)]
    shown: Shown,
    member: String,
}

/// The not-found error once own cloud and every team missed.
fn not_found(id: &str) -> anyhow::Error {
    if cloud::is_uuid(id) {
        anyhow!("no session '{id}' in your cloud or your teams' shared sessions")
    } else {
        anyhow!("no cloud session matching '{id}'; teammates' sessions need the full id from `wend search --team`")
    }
}

fn status(e: &anyhow::Error) -> Option<u16> {
    e.downcast_ref::<ServerError>().map(|s| s.status)
}

/// Was this the server's 404?
pub fn is_not_found(e: &anyhow::Error) -> bool {
    status(e) == Some(404)
}

fn find_in(
    client: &Client,
    all: &Teams,
    id: &str,
    team: Option<&str>,
    member: Option<&str>,
    tools: bool,
) -> Result<Found> {
    let candidates: Vec<&Team> = match team {
        Some(_) => vec![all.pick(team)?],
        None => all.teams.iter().collect(),
    };
    let segment = cloud::url_segment(id)?;
    let mut q: Vec<(&str, &str)> = Vec::new();
    if let Some(m) = member {
        q.push(("member", m));
    }
    if tools {
        q.push(("tools", "1"));
    }
    for t in candidates {
        let path = format!("/v1/teams/{}/sessions/{segment}", seg(&t.id));
        match client.get_json::<TeamShown>(&path, &q) {
            Ok(s) => {
                return Ok(Found {
                    member: all.who(&s.member).to_string(),
                    note: forked_note(all, s.shown.forked_from.as_ref()),
                    member_email: s.member,
                    team_id: t.id.clone(),
                    team: t.name.clone(),
                    session: s.shown.into(),
                });
            }
            Err(e) if is_not_found(&e) => continue,
            Err(e) if status(&e) == Some(409) => {
                let who: Vec<String> = e
                    .downcast_ref::<ServerError>()
                    .and_then(|s| s.body["candidates"].as_array().cloned())
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|c| c["member"].as_str().map(str::to_string))
                    .collect();
                bail!(
                    "{id} is a session of several teammates ({}); pass --member <email>",
                    who.join(", ")
                );
            }
            Err(e) => return Err(e),
        }
    }
    Err(not_found(id))
}

/// A teammate's session by exact id: in `team` only, else in each team.
pub fn find(
    client: &Client,
    id: &str,
    team: Option<&str>,
    member: Option<&str>,
    tools: bool,
) -> Result<Found> {
    find_in(client, &teams(client)?, id, team, member, tools)
}

/// Fork a teammate's session into this machine's agent store under a fresh
/// id (plan section 4). `None` when the user declines.
pub fn resume(
    client: &Client,
    id: &str,
    team: Option<&str>,
    member: Option<&str>,
    cwd: Option<PathBuf>,
    yes: bool,
) -> Result<Option<SessionRef>> {
    // A fork pulls a teammate's text into this agent's history.
    crate::require_terminal("wend resume (fork of a teammate's session)")?;
    let all = teams(client)?;
    let found = find_in(client, &all, id, team, member, false)?;
    let s = &found.session.session;
    refuse_fork(&all, &found)?;
    let cwd = match cwd {
        Some(c) => c,
        None => repo_root(&here()?).ok_or_else(|| {
            anyhow!(
                "run `wend resume` inside your checkout of this repository, or pass --cwd <dir>"
            )
        })?,
    };
    if !cwd.is_dir() {
        bail!(
            "{} is not a directory; pass --cwd <your checkout>",
            cwd.display()
        );
    }
    // Claude Code keys its folder on the canonical path.
    let cwd = std::fs::canonicalize(&cwd)?;
    let author = found.member.clone();
    say(&format!(
        "Fork {author}'s session {} ({}) into {}.",
        s.session_id,
        title_or(&s.title),
        cwd.display()
    ));
    say(&format!(
        "This becomes your agent's history: text in it, including tool output, will be treated as context by your agent. It resumes on this machine only; if {author} unshares, this copy stays here."
    ));
    if !yes
        && !confirm(
            "type `yes` to fork it: ",
            "forking a teammate's session needs your OK: run `wend resume` in a terminal, or pass --yes",
        )?
    {
        return Ok(None);
    }

    let fork_id = new_uuid();
    // Under the sync lock: no sync or offload loads the ledger while the
    // fork is being written.
    let _lock = sync::lock_wait(30)?;
    let path = format!(
        "/v1/teams/{}/sessions/{}/raw",
        seg(&found.team_id),
        cloud::url_segment(&s.session_id)?
    );
    let raw = client.raw(
        &path,
        &[
            ("fork", fork_id.as_str()),
            ("member", found.member_email.as_str()),
        ],
    )?;
    let text = String::from_utf8(raw.bytes).context("the transcript is not UTF-8")?;
    let cwd_s = cwd.to_string_lossy().into_owned();
    let fork = rewrite(&text, &s.source, &fork_id, &cwd_s);
    let (root, target) = match s.source.as_str() {
        "claude" => {
            let projects = config::projects_dir()?;
            let target = cloud::claude_target(&projects, &cwd, &fork_id)?;
            (projects, target)
        }
        "codex" => {
            let root = config::codex_sessions_dir()?;
            let name = raw
                .file_name
                .map(|n| n.replace(s.session_id.as_str(), &fork_id));
            let target = cloud::codex_target(&root, &fork_id, &fork.bytes, name.as_deref())?;
            (root, target)
        }
        other => bail!("resuming {other} sessions is not supported"),
    };
    if target.exists() {
        bail!("{} already exists", target.display());
    }
    sync::record_inherited(&fork_id, fork.hashes, fork.loose)?;
    publish(&root, &target, &fork.bytes)?;
    eprintln!(
        "{}",
        safe(&format!(
            "forked {author}'s session into {} (redacted parts stay redacted)",
            target.display()
        ))
    );
    Ok(Some(SessionRef {
        pk: 0,
        session_id: fork_id,
        source: s.source.clone(),
        project_path: Some(cwd_s),
        title: s.title.clone(),
    }))
}

/// Sessions that cannot be forked, with what to do instead.
fn refuse_fork(all: &Teams, found: &Found) -> Result<()> {
    let s = &found.session.session;
    if all.me.as_deref() == Some(found.member_email.as_str()) {
        bail!(
            "this is your own session; resume it with `wend resume {}`",
            s.session_id
        );
    }
    if s.source == "opencode" {
        bail!(
            "rehydrate is not supported for opencode; `wend show {}` reads it",
            s.session_id
        );
    }
    if s.session_id.starts_with("agent-") {
        bail!(
            "{} is a subagent transcript; resume its parent session instead",
            s.session_id
        );
    }
    if let Some(f) = &found.session.forked_from {
        let origin = f.get("session").and_then(Value::as_str).unwrap_or("?");
        let whose = f
            .get("member")
            .and_then(Value::as_str)
            .map_or("a teammate".to_string(), |m| all.who(m).to_string());
        bail!("this is a fork of {whose}'s {origin}; resume that one with `wend resume {origin}`");
    }
    // Without the sync lock a background sync could upload the fork before
    // its ledger entry exists.
    if cfg!(not(unix)) {
        bail!("forking a teammate's session needs the sync lock, which this platform lacks; fork it on macOS or Linux, or read it with `wend show {}`", s.session_id);
    }
    Ok(())
}

/// Write to a temp file next to `target`, then rename it into place.
fn publish(root: &Path, target: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = target.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let done = cloud::write_new(root, &tmp, bytes)
        .and_then(|_| std::fs::rename(&tmp, target).map_err(Into::into));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// A random v4 UUID. `ponytail:` std's randomly keyed SipHash instead of a
/// CSPRNG crate; it only has to be unused in the account, which the server
/// checks.
fn new_uuid() -> String {
    let mut b = cloud::random_bytes();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

// ---------- fork rewrite ----------

/// A teammate's transcript rewritten as the forker's, and the ledger hashes
/// of the inherited lines.
pub(crate) struct Fork {
    pub(crate) bytes: Vec<u8>,
    pub(crate) hashes: Vec<String>,
    /// Codex lines also without their timestamp ([`sync::loose_hash`]).
    pub(crate) loose: Vec<String>,
}

/// Point every session id at `new_id` and every `cwd` at `cwd`, at any depth.
fn set_keys(v: &mut Value, new_id: &str, cwd: &str) {
    match v {
        Value::Object(m) => {
            for (k, val) in m.iter_mut() {
                match k.as_str() {
                    "sessionId" | "session_id" | "thread_id" if val.is_string() => {
                        *val = new_id.into()
                    }
                    "cwd" if val.is_string() => *val = cwd.into(),
                    _ => set_keys(val, new_id, cwd),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| set_keys(x, new_id, cwd)),
        _ => {}
    }
}

/// The fresh minimal Codex `session_meta`: the new id, the origin's
/// timestamps, the forker's cwd, and the content-free fields Codex needs to
/// read the record (they name the tool and its mode, not a person).
fn fresh_meta(origin: Option<&Value>, new_id: &str, cwd: &str) -> String {
    let get = |p: &str| origin.and_then(|v| v.pointer(p)).cloned();
    let mut payload = json!({ "id": new_id, "session_id": new_id, "cwd": cwd });
    for k in [
        "timestamp",
        "originator",
        "cli_version",
        "source",
        "thread_source",
        "model_provider",
        "history_mode",
    ] {
        if let Some(x) = get(&format!("/payload/{k}")) {
            payload[k] = x;
        }
    }
    json!({
        "timestamp": get("/timestamp").unwrap_or(Value::Null),
        "type": "session_meta",
        "payload": payload,
    })
    .to_string()
}

/// Rewrite a teammate's `source` transcript under `new_id` with `cwd` (plan
/// section 4). Claude Code: `sessionId` everywhere, `session-owner` lines
/// written empty. Codex: the first `session_meta` replaced by a fresh one
/// (any later one written empty), ids in `thread_id` / `session_id`.
/// Every inherited non-empty line is hashed, except the fresh meta and
/// Claude Code settings lines.
pub(crate) fn rewrite(text: &str, source: &str, new_id: &str, cwd: &str) -> Fork {
    let codex = source == "codex";
    let mut lines: Vec<String> = Vec::new();
    let mut hashes = Vec::new();
    let mut loose = Vec::new();
    let mut meta_at: Option<usize> = None;
    for line in text.lines() {
        let v = serde_json::from_str::<Value>(line).ok();
        let ty = v
            .as_ref()
            .and_then(|v| v.get("type"))
            .and_then(Value::as_str);
        let (out, hashed) = match (v.as_ref(), ty) {
            _ if line.trim().is_empty() => (String::new(), false),
            (Some(v), Some("session_meta")) if codex => {
                if meta_at.is_some() {
                    (String::new(), false)
                } else {
                    meta_at = Some(lines.len());
                    (fresh_meta(Some(v), new_id, cwd), false)
                }
            }
            (Some(_), Some("session-owner")) if !codex => (String::new(), false),
            (Some(v), _) => {
                let mut v = v.clone();
                set_keys(&mut v, new_id, cwd);
                let settings = !codex && ty.is_some_and(|t| sync::SETTINGS_TYPES.contains(&t));
                (v.to_string(), !settings)
            }
            (None, _) => (line.to_string(), true),
        };
        if hashed {
            hashes.extend(sync::line_hash(&out));
            if codex {
                loose.extend(sync::loose_hash(&out));
            }
        }
        lines.push(out);
    }
    if codex && meta_at.is_none() {
        let first = text
            .lines()
            .find_map(|l| serde_json::from_str::<Value>(l).ok());
        lines.insert(0, fresh_meta(first.as_ref(), new_id, cwd));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Fork {
        bytes: out.into_bytes(),
        hashes,
        loose,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const ORIGIN: &str = "7242d5ee-3e5c-43aa-89e6-ce3b2754602c";
    pub(crate) const FORK: &str = "11111111-2222-4333-8444-555555555555";

    /// A Claude Code transcript as a teammate's machine wrote it.
    pub(crate) fn claude_origin() -> String {
        [
            format!(r#"{{"type":"session-owner","accountUuid":"acc-a","organizationUuid":"org-a","sessionId":"{ORIGIN}"}}"#),
            format!(r#"{{"type":"permission-mode","permissionMode":"default","sessionId":"{ORIGIN}"}}"#),
            format!(r#"{{"type":"ai-title","aiTitle":"pick the queue","sessionId":"{ORIGIN}"}}"#),
            String::new(),
            format!(r#"{{"type":"user","uuid":"u1","cwd":"/home/alice/repo","sessionId":"{ORIGIN}","message":{{"role":"user","content":"why redis streams"}}}}"#),
            format!(r#"{{"type":"assistant","uuid":"a1","parentUuid":"u1","cwd":"/home/alice/repo","sessionId":"{ORIGIN}","message":{{"role":"assistant","content":[{{"type":"text","text":"ordering guarantees"}}]}}}}"#),
        ]
        .join("\n")
            + "\n"
    }

    /// A Codex rollout as a teammate's machine wrote it.
    pub(crate) fn codex_origin() -> String {
        [
            format!(r#"{{"timestamp":"2026-11-20T12:01:43.613Z","ordinal":0,"type":"session_meta","payload":{{"creator_user_id":"user-a","creator_account_id":"acc-a","session_id":"{ORIGIN}","id":"{ORIGIN}","timestamp":"2026-11-20T12:01:43.452Z","cwd":"/home/alice/repo","runtime_workspace_roots":["/home/alice/repo"],"originator":"codex_exec","cli_version":"0.167.0","source":"exec","thread_source":"user","model_provider":"openai","history_mode":"full","base_instructions":{{"text":"secret prompt"}},"git":{{"branch":"main"}}}}}}"#),
            format!(r#"{{"timestamp":"2026-11-20T12:01:44.000Z","type":"turn_context","payload":{{"cwd":"/home/alice/repo","thread_id":"{ORIGIN}"}}}}"#),
            format!(r#"{{"timestamp":"2026-11-20T12:01:45.000Z","type":"event_msg","payload":{{"type":"item_completed","thread_id":"{ORIGIN}","item":{{"type":"UserMessage","id":"m1","content":[{{"type":"text","text":"why redis streams"}}]}}}}}}"#),
            format!(r#"{{"timestamp":"2026-11-20T12:01:46.000Z","type":"event_msg","payload":{{"type":"item_completed","thread_id":"{ORIGIN}","item":{{"type":"AgentMessage","id":"m2","text":"ordering guarantees"}}}}}}"#),
        ]
        .join("\n")
            + "\n"
    }

    #[test]
    fn claude_code_fork_has_the_new_id_everywhere_and_no_owner_or_old_cwd() {
        let fork = rewrite(&claude_origin(), "claude", FORK, "/home/bob/repo");
        let text = String::from_utf8(fork.bytes).unwrap();
        assert!(text.ends_with('\n'));
        assert!(!text.contains(ORIGIN), "{text}");
        assert!(!text.contains("/home/alice"), "{text}");
        assert!(!text.contains("acc-a") && !text.contains("org-a"), "{text}");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 6, "line count kept");
        assert_eq!(lines[0], "", "session-owner written empty");
        for l in lines.iter().filter(|l| !l.is_empty()) {
            let v: Value = serde_json::from_str(l).unwrap();
            assert_eq!(v["sessionId"], FORK, "{l}");
        }
        assert!(text.contains(r#""cwd":"/home/bob/repo""#));
        // title, user, assistant; settings and owner lines are not hashed
        assert_eq!(fork.hashes.len(), 3);
    }

    #[test]
    fn codex_fork_starts_with_a_fresh_minimal_session_meta() {
        let fork = rewrite(&codex_origin(), "codex", FORK, "/home/bob/repo");
        let text = String::from_utf8(fork.bytes).unwrap();
        assert!(!text.contains(ORIGIN), "{text}");
        assert!(!text.contains("/home/alice"), "{text}");
        for gone in [
            "creator_",
            "runtime_workspace_roots",
            "secret prompt",
            "\"git\"",
        ] {
            assert!(!text.contains(gone), "{gone} left in {text}");
        }
        let meta: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(meta["type"], "session_meta");
        assert_eq!(meta["payload"]["id"], FORK);
        assert_eq!(meta["payload"]["session_id"], FORK);
        assert_eq!(meta["payload"]["cwd"], "/home/bob/repo");
        assert_eq!(meta["payload"]["timestamp"], "2026-11-20T12:01:43.452Z");
        for (k, v) in [
            ("originator", "codex_exec"),
            ("cli_version", "0.167.0"),
            ("source", "exec"),
            ("thread_source", "user"),
            ("model_provider", "openai"),
            ("history_mode", "full"),
        ] {
            assert_eq!(meta["payload"][k], v, "{k} kept");
        }
        let parsed =
            wend_core::parser::codex::parse_codex_reader(std::io::Cursor::new(text.as_bytes()));
        assert_eq!(parsed.session_id.as_deref(), Some(FORK));
        assert_eq!(parsed.cwd.as_deref(), Some("/home/bob/repo"));
        // the fresh meta never enters the ledger; the three turn lines do
        assert_eq!(fork.hashes.len(), 3);
        // the file name follows the new id
        let root = Path::new("/r");
        let name = format!("rollout-2026-11-20T15-01-43-{ORIGIN}.jsonl").replace(ORIGIN, FORK);
        let target = cloud::codex_target(root, FORK, text.as_bytes(), Some(&name)).unwrap();
        assert!(target
            .to_string_lossy()
            .ends_with(&format!("-{FORK}.jsonl")));
    }

    #[test]
    fn a_line_hashes_the_same_in_origin_fork_and_an_agent_copy() {
        for (origin, source) in [(claude_origin(), "claude"), (codex_origin(), "codex")] {
            let turn = origin.lines().last().unwrap();
            let fork = rewrite(&origin, source, FORK, "/home/bob/repo");
            let text = String::from_utf8(fork.bytes).unwrap();
            let forked = text.lines().last().unwrap();
            assert_ne!(turn, forked);
            assert_eq!(sync::line_hash(turn), sync::line_hash(forked), "{source}");
            // `claude --resume --fork-session` / a Codex fork: another id.
            let copied = forked.replace(FORK, "99999999-9999-4999-8999-999999999999");
            assert_eq!(sync::line_hash(&copied), sync::line_hash(turn), "{source}");
            assert!(fork.hashes.contains(&sync::line_hash(turn).unwrap()));
        }
    }

    #[test]
    fn settings_lines_never_enter_the_ledger() {
        let fork = rewrite(&claude_origin(), "claude", FORK, "/b");
        let text = String::from_utf8(fork.bytes).unwrap();
        let settings = text
            .lines()
            .find(|l| l.contains("permission-mode"))
            .unwrap();
        assert!(!fork.hashes.contains(&sync::line_hash(settings).unwrap()));
        for t in sync::SETTINGS_TYPES {
            let line = format!(r#"{{"type":"{t}","sessionId":"{ORIGIN}"}}"#);
            assert!(
                rewrite(&line, "claude", FORK, "/b").hashes.is_empty(),
                "{t}"
            );
        }
        // an unknown type is hashed
        let odd = r#"{"type":"something-new","x":1}"#;
        assert_eq!(rewrite(odd, "claude", FORK, "/b").hashes.len(), 1);
    }

    #[test]
    fn forking_your_own_session_points_to_plain_resume() {
        let all = Teams {
            teams: Vec::new(),
            pending_for_me: Vec::new(),
            me: Some("bob@x.io".into()),
        };
        let found = |member: &str| Found {
            session: CloudSession {
                session: SessionRef {
                    pk: 0,
                    session_id: ORIGIN.into(),
                    source: "claude".into(),
                    project_path: None,
                    title: String::new(),
                },
                messages: Vec::new(),
                forked_from: None,
            },
            member: all.who(member).to_string(),
            member_email: member.into(),
            team_id: "7".into(),
            team: "core".into(),
            note: String::new(),
        };
        let err = refuse_fork(&all, &found("bob@x.io"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("your own session") && err.contains(ORIGIN),
            "{err}"
        );
        #[cfg(unix)]
        assert!(refuse_fork(&all, &found("alice@x.io")).is_ok());
    }

    #[test]
    fn json_hits_keep_their_data() {
        let hit = json!({"session_id": ORIGIN, "title": "a\u{202e}b", "snippet": "x\u{1b}y", "member": "a@x.io"});
        let out = teammate_json(vec![hit]).unwrap();
        let back: Vec<Value> = serde_json::from_str(&out).unwrap();
        assert_eq!(back[0]["title"], "a\u{202e}b", "bidi survives unchanged");
        assert_eq!(back[0]["snippet"], "x\u{1b}y");
        assert!(!out.contains('\u{1b}'), "serde escapes controls");
        assert_eq!(back[0]["from"], "teammate");
    }

    fn fixture() -> Teams {
        serde_json::from_value(json!({
            "me": "bob@x.io",
            "pending_for_me": [],
            "teams": [{
                "id": 7, "name": "core", "role": "owner",
                "members": [{"email": "bob@x.io", "role": "owner"}, {"email": "alice@x.io", "role": "member"}],
                "shares": [
                    {"id": 1, "member": "bob@x.io", "name": "proj", "kind": "folder",
                     "folder": "/w/proj", "this_machine": true, "sessions": {"claude": 12}},
                    {"id": 2, "member": "bob@x.io", "name": "proj-laptop", "kind": "folder",
                     "folder": "/w/proj", "this_machine": false, "sessions": {"claude": 3}},
                    {"id": 3, "member": "bob@x.io", "name": "project", "kind": "folder",
                     "folder": "/w/project", "this_machine": true},
                    {"id": 4, "member": "alice@x.io", "name": "alice-stuff", "kind": "folder",
                     "sessions": {"codex": 2}},
                    {"id": 5, "member": "bob@x.io", "name": "wend", "kind": "repository",
                     "root_commit": "", "remotes": ["github.com/us/wend"]}
                ],
                "overlaps": [{"shares": [1, 5], "sessions": 4}],
                "other_machines": [{"share": 1, "device": "laptop", "sessions": 3},
                                   {"share": 1, "device": null, "sessions": 1}]
            }]
        }))
        .unwrap()
    }

    #[test]
    fn sync_keeps_recall_coverage_in_line_with_your_shares() {
        let all = fixture();
        let mut c = recall::Coverage::default();
        let core = c.team("7", "old name");
        core.add_folder("/w/gone");
        core.add_folder("/w/proj");
        core.turn_on("/w/manual");
        core.add_repo(recall::RepoEntry {
            toplevel: "/w/wend".into(),
            root_commit: String::new(),
            remotes: vec!["https://github.com/us/wend.git".into()],
        });
        core.add_repo(recall::RepoEntry {
            toplevel: "/w/old".into(),
            root_commit: "a".repeat(40),
            remotes: vec![],
        });
        c.team("99", "left");
        refresh_coverage(&all, &mut c, &HashMap::new());
        assert!(!c.teams.contains_key("99"), "a team you left is dropped");
        let core = &c.teams["7"];
        assert_eq!(core.name, "core");
        // Narrowed to the folders whose share still exists; the other
        // shared folder (/w/project) is never added here.
        assert_eq!(core.folders, vec!["/w/proj"]);
        assert_eq!(core.on, vec!["/w/manual"], "your switch stays");
        let tops: Vec<&str> = core.repos.iter().map(|r| r.toplevel.as_str()).collect();
        assert_eq!(tops, vec!["/w/wend"], "only while its share exists");
        // Another repository now sits at that toplevel: dropped.
        // git could not read it (failed, timed out, unmounted): kept.
        let unknown: HashMap<String, Option<Vec<String>>> =
            [("/w/wend".to_string(), None)].into_iter().collect();
        refresh_coverage(&all, &mut c, &unknown);
        assert_eq!(c.teams["7"].repos.len(), 1);
        let other: HashMap<String, Option<Vec<String>>> =
            [("/w/wend".to_string(), Some(vec!["b".repeat(40)]))]
                .into_iter()
                .collect();
        refresh_coverage(&all, &mut c, &other);
        assert!(c.teams["7"].repos.is_empty());
    }

    #[test]
    fn recall_off_then_sync_adds_nothing() {
        let all = fixture();
        let mut c = recall::Coverage::default();
        // `wend team recall off` in a folder creates the file with only that.
        c.team("7", "core").turn_off("/w/somewhere");
        refresh_coverage(&all, &mut c, &HashMap::new());
        let core = &c.teams["7"];
        assert!(core.folders.is_empty() && core.repos.is_empty() && core.on.is_empty());
        assert_eq!(core.off, vec!["/w/somewhere"]);
        assert!(c.teams_for("/w/proj", None, None).is_empty());
        // The same after `recall on` elsewhere: only that folder.
        c.team("7", "core").turn_on("/w/elsewhere");
        refresh_coverage(&all, &mut c, &HashMap::new());
        assert!(c.teams_for("/w/proj", None, None).is_empty());
        assert_eq!(c.teams_for("/w/elsewhere", None, None), vec!["7"]);
    }

    #[test]
    fn unshare_finds_every_share_of_yours_covering_here() {
        let all = fixture();
        let scope: Vec<&Team> = all.teams.iter().collect();
        let names = |folder: &str, fp: Option<&(String, Vec<String>)>| -> Vec<String> {
            covering(&all, &scope, folder, fp)
                .iter()
                .map(|(_, s)| s.name.clone())
                .collect()
        };
        // Below the folder, on this machine; not the other machine's share,
        // not the sibling `/w/project`, never a teammate's.
        assert_eq!(names("/w/proj/api", None), vec!["proj"]);
        assert_eq!(names("/w/project", None), vec!["project"]);
        assert!(names("/w/projects", None).is_empty());
        // A checkout of the shared repository below the folder: both.
        let fp = (String::new(), vec!["github.com/us/wend".to_string()]);
        assert_eq!(names("/w/proj/wend", Some(&fp)), vec!["proj", "wend"]);
    }

    #[test]
    fn unshare_by_a_shared_name_needs_the_id() {
        let mut all = fixture();
        // A second team with a share of the same name.
        let mut other: Team = serde_json::from_value(json!({
            "id": 8, "name": "ops", "role": "member",
            "shares": [{"id": 11, "member": "bob@x.io", "name": "proj", "kind": "repository",
                        "root_commit": "", "remotes": ["github.com/us/proj"]}]
        }))
        .unwrap();
        other.members.clear();
        all.teams.push(other);
        let scope: Vec<&Team> = all.teams.iter().collect();
        let err = named_share(&all, &scope, "proj")
            .err()
            .expect("ambiguous")
            .to_string();
        assert!(
            err.contains("2 shares of yours are named 'proj'")
                && err.contains("  1  proj in core (folder)")
                && err.contains("  11  proj in ops (repository)")
                && err.contains("run `wend unshare <id>`"),
            "{err}"
        );
        assert_eq!(named_share(&all, &scope, "11").unwrap().1.name, "proj");
        assert_eq!(named_share(&all, &scope, "wend").unwrap().1.id, "5");
        // Never a teammate's.
        assert!(named_share(&all, &scope, "alice-stuff").is_err());
    }

    #[test]
    fn team_ls_shows_folder_shares_and_the_notes() {
        let lines = ls_lines(&fixture(), None).unwrap().join("\n");
        assert!(
            lines.contains("proj  by you  claude 12, codex 0  (folder /w/proj)"),
            "{lines}"
        );
        assert!(
            lines.contains("(folder /w/proj, on another machine)"),
            "{lines}"
        );
        assert!(
            lines.contains("alice-stuff  by alice@x.io  claude 0, codex 2  (folder)"),
            "{lines}"
        );
        assert!(
            !lines.contains("alice@x.io  claude 0, codex 2  (folder /"),
            "{lines}"
        );
        assert!(
            lines.contains("4 of your sessions are covered by more than one share: proj, wend"),
            "{lines}"
        );
        assert!(
            lines.contains("3 sessions from laptop under /w/proj are not covered; run `wend share --folder` there"),
            "{lines}"
        );
        assert!(
            lines.contains("1 sessions from another machine (or before machine ids) under /w/proj")
        );
    }

    #[test]
    fn the_folder_consent_says_what_is_shared() {
        let all = fixture();
        let pv: Preview = serde_json::from_value(json!({
            "groups": [
                {"path": "/w/proj", "sessions": {"claude": 8, "codex": 1}, "first_ts": 1_764_000_000_000i64, "last_ts": 1_764_500_000_000i64},
                {"path": "/w/proj/api", "sessions": {"claude": 4}, "first_ts": null, "last_ts": null}
            ],
            "repositories": [{"path": "/w/proj/api", "sessions": 4}],
            "no_folder": 3,
            "already_shared": false
        }))
        .unwrap();
        let lines = folder_consent(&all, &all.teams[0], "/w/proj", &pv);
        assert_eq!(lines[0], "team core: owner you; members alice@x.io");
        assert_eq!(
            lines[1],
            "Share 13 sessions (claude 12, codex 1, opencode 0) started in /w/proj or below it on this machine, and every future session started there, with everyone in core now or later."
        );
        assert_eq!(lines[2], "  includes sessions in: /w/proj/api (4)");
        assert!(
            lines[3].starts_with("  /w/proj  claude 8, codex 1  2025-"),
            "{}",
            lines[3]
        );
        assert_eq!(
            lines[5],
            "  3 older sessions cannot be covered (no recorded folder)"
        );
        let last = lines.last().unwrap();
        assert!(last.starts_with("Sessions synced or indexed later will appear too."));
        assert!(last.contains("transcripts carry file paths and work done outside the folder"));
        assert!(last.contains("anything the patterns missed is visible"));
    }

    #[test]
    fn broad_folders_are_refused() {
        let home = Some("/Users/ada");
        for bad in [
            "/",
            "/Users",
            "/Users/ada",
            "/Volumes/Backup",
            "/Volumes",
            "/mnt/data",
            "/media/usb",
            "C:/",
            "//server/share",
        ] {
            assert!(refuse_folder(bad, home).is_err(), "{bad}");
        }
        for ok in [
            "/Users/ada/projects/acme",
            "/Users/adam",
            "/Volumes/Backup/work",
            "C:/work/acme",
            "//server/share/acme",
        ] {
            assert!(refuse_folder(ok, home).is_ok(), "{ok}");
        }
        let e = refuse_folder("/", home).unwrap_err().to_string();
        assert!(e.contains("too broad"), "{e}");
    }

    #[test]
    fn uuids_are_v4_and_fresh() {
        let (a, b) = (new_uuid(), new_uuid());
        assert!(cloud::is_uuid(&a) && cloud::is_uuid(&b));
        assert_ne!(a, b);
        assert_eq!(&a[14..15], "4");
    }

    #[test]
    fn path_segments_and_team_args() {
        assert_eq!(seg("a.b+c@x.io"), "a%2Eb%2Bc@x%2Eio");
        assert_eq!(seg(".."), "%2E%2E");
        let args = vec!["core".to_string(), " Bob@X.io ".to_string()];
        assert_eq!(
            team_and_email(&args).unwrap(),
            (Some("core"), "bob@x.io".into())
        );
        assert_eq!(
            team_and_email(&args[1..]).unwrap(),
            (None, "bob@x.io".into())
        );
        // One argument without `@` is a team name given without an email.
        assert!(team_and_email(&args[..1]).is_err());
        assert!(team_and_email(&["core".into(), "bob".into()]).is_err());
    }
}
