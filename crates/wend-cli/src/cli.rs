//! Command-line surface. Subcommands are scaffolded here and filled in across
//! the build steps (index → search → show → recover → tree → …).

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};

/// Restrict a search to one side of the conversation.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum RoleFilter {
    /// Only messages you typed.
    User,
    /// Only the model's replies.
    Assistant,
}

impl RoleFilter {
    /// The `role` value as stored in the index.
    pub fn as_db_str(self) -> &'static str {
        match self {
            RoleFilter::User => "user",
            RoleFilter::Assistant => "assistant",
        }
    }
}

/// Restrict a search/dump to one agent product.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SourceFilter {
    /// Claude Code sessions.
    Claude,
    /// Codex rollout logs.
    Codex,
    /// Opencode sessions.
    Opencode,
}

impl SourceFilter {
    /// The `source_kind` value as stored in the index.
    pub fn as_db_str(self) -> &'static str {
        match self {
            SourceFilter::Claude => "claude",
            SourceFilter::Codex => "codex",
            SourceFilter::Opencode => "opencode",
        }
    }
}

/// Find and reopen your Claude Code, Codex and opencode sessions.
#[derive(Debug, Parser)]
#[command(name = "wend", version)]
pub struct Cli {
    /// Print logs to stderr (-vv for more).
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    pub verbose: u8,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The commands as `wend --help` groups them. A test checks none is missing.
const GROUPS: [(&str, &[&str]); 4] = [
    (
        "Find and reopen sessions",
        &[
            "search", "show", "resume", "recap", "why", "tree", "name", "messages", "recall",
        ],
    ),
    (
        "wend cloud (optional)",
        &["login", "sync", "web", "devices", "offload", "logout"],
    ),
    ("Teams", &["team", "share", "unshare"]),
    ("Setup", &["setup", "index", "doctor", "update"]),
];

/// `wend search webhook --team acme` would search for "webhook acme" in every
/// team: the name needs `=`. Words that all follow `--team` are the query.
pub fn check_bare_team(
    team: Option<&str>,
    words: &[String],
    mut args: impl Iterator<Item = String>,
) -> anyhow::Result<()> {
    if team != Some("") || !args.any(|a| a == "--team") {
        return Ok(());
    }
    match args.next() {
        Some(next) if words.contains(&next) && words.first() != Some(&next) => anyhow::bail!(
            "a team is named with =, as in --team={next}; to search for {next:?} too, put --team last"
        ),
        _ => Ok(()),
    }
}

/// The parser, with its commands listed in groups.
pub fn command() -> clap::Command {
    let mut cmd = Cli::command();
    let mut list = String::new();
    for (title, names) in GROUPS {
        list.push_str(&format!("{title}:\n"));
        for name in names {
            let sub = cmd.find_subcommand(name).filter(|c| !c.is_hide_set());
            if let Some(about) = sub.and_then(|c| c.get_about()) {
                list.push_str(&format!("  {name:<9} {about}\n"));
            }
        }
        list.push('\n');
    }
    cmd = cmd.help_template(format!(
        "{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\n  wend           your newest sessions\n  \
         wend search \"words you remember\"\n\n{list}Options:\n{{options}}\n\n\
         Help on one command: wend <COMMAND> --help\nGuide: https://usxperiments.com/wend/"
    ));
    cmd
}

/// `wend team ...`. A team may be left out when you are in exactly one.
#[derive(Debug, Subcommand)]
pub enum TeamAction {
    /// Create a team; you become its owner.
    Create {
        /// Team name.
        name: String,
    },
    /// Add an account by email (owner only); it joins once it accepts.
    Add {
        /// [TEAM] EMAIL
        #[arg(required = true, num_args = 1..=2, value_names = ["TEAM", "EMAIL"])]
        args: Vec<String>,
    },
    /// Accept a team you were added to.
    Accept {
        /// Team name (needed when several are waiting).
        team: Option<String>,
    },
    /// Remove a member (owner only); their shares in the team go too.
    Remove {
        /// [TEAM] EMAIL
        #[arg(required = true, num_args = 1..=2, value_names = ["TEAM", "EMAIL"])]
        args: Vec<String>,
    },
    /// Leave a team; your shares in it go too.
    Leave {
        /// Team name.
        team: Option<String>,
    },
    /// Delete a team with its memberships and shares (owner only).
    Delete {
        /// Team name.
        team: Option<String>,
        /// Skip the confirmation.
        #[arg(long)]
        yes: bool,
    },
    /// List your teams: members, pending adds, shares.
    Ls {
        /// Only this team.
        team: Option<String>,
    },
}

/// `wend devices ...`. Without one, the list.
#[derive(Debug, Subcommand)]
pub enum DevicesAction {
    /// Print a 10-minute token and the command that adds a new machine.
    Add,
    /// Revoke a machine: it is signed out, with the browser sessions it opened.
    Revoke {
        /// The device id, as `wend devices` lists it.
        id: i64,
    },
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Update the local index now.
    ///
    /// Commands that read the index update it first, so you only need this for
    /// a full rebuild or for the extra transcripts its options add.
    Index {
        /// Re-index only files whose mtime/size changed.
        #[arg(long)]
        incremental: bool,
        /// Also index subagent transcripts (larger). A search then finds their text and names the parent session.
        #[arg(long)]
        include_subagents: bool,
        /// Also index transcripts you compressed (.jsonl.gz). The index grows
        /// by about three times their compressed size.
        #[arg(long)]
        include_compressed: bool,
        /// Generate embeddings for semantic search (opt-in, slower).
        #[cfg_attr(not(any(feature = "semantic", feature = "azure")), arg(hide = true))]
        #[arg(long)]
        embed: bool,
    },
    /// Find a session by what was said in it.
    Search {
        /// Words you remember; quotes are optional.
        #[arg(required = true, num_args = 1.., value_name = "WORDS")]
        query: Vec<String>,
        #[cfg_attr(
            any(feature = "semantic", feature = "azure"),
            doc = "Search by meaning: keyword fused with embeddings (run `wend index --embed` first)."
        )]
        #[cfg_attr(
            not(any(feature = "semantic", feature = "azure")),
            doc = "Search by meaning. This build has no embeddings and searches by keyword; install with `--features semantic` (or `azure`) to enable it."
        )]
        #[cfg_attr(not(any(feature = "semantic", feature = "azure")), arg(hide = true))]
        #[arg(long)]
        semantic: bool,
        /// Emit machine-readable JSON (for the skill).
        #[arg(long)]
        json: bool,
        /// Only match messages from one side: `user` or `assistant`.
        #[arg(long, value_enum)]
        role: Option<RoleFilter>,
        /// Only match sessions from one source: `claude`, `codex`, or `opencode`.
        #[arg(long, value_enum)]
        source: Option<SourceFilter>,
        /// Skip the index and read the raw transcripts instead. Slower on a
        /// large history; newest session first.
        #[arg(long)]
        live: bool,
        /// Max results.
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Only sessions whose project path or name contains this text.
        #[arg(long)]
        project: Option<String>,
        /// Only sessions active in the last N days.
        #[arg(long)]
        since: Option<u32>,
        /// Search wend cloud (the default once logged in).
        #[arg(long, conflicts_with = "local")]
        cloud: bool,
        /// Search the local index even when logged in to wend cloud.
        #[arg(long)]
        local: bool,
        /// Search your team's shared sessions; `--team=<name>` when you are
        /// in more than one. Also matches tool output inside messages.
        #[arg(
            long,
            value_name = "TEAM",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "",
            conflicts_with_all = ["local", "live", "semantic", "cloud"]
        )]
        team: Option<String>,
    },
    /// Find how you reacted in similar past situations.
    ///
    /// Describe what an agent just did, and this returns what you actually said
    /// the last times you faced something like it, verbatim, with provenance.
    /// Evidence, not authority: it never stands in for your approval.
    // Listed only where it can run.
    #[cfg_attr(
        not(any(feature = "semantic", feature = "azure")),
        command(hide = true)
    )]
    Recall {
        /// The current situation: what the agent did or is proposing.
        situation: String,
        /// Emit machine-readable JSON (for the skill).
        #[arg(long)]
        json: bool,
        /// Max precedents.
        #[arg(long, default_value_t = 8)]
        limit: usize,
    },
    /// What a session was for, and what it left open.
    ///
    /// Reads the compaction summaries Claude Code already wrote; they record
    /// the original request and the pending tasks. Sessions that never compacted
    /// only get their opening message, because anything more would be guesswork.
    Recap {
        /// Session id or a unique prefix.
        id: String,
        /// Show every parsed section, not just intent and pending work.
        #[arg(long)]
        full: bool,
        /// Emit machine-readable JSON (for the skill).
        #[arg(long)]
        json: bool,
    },
    /// Print the messages you typed, across all sessions.
    ///
    /// Real prompts only: tool results, slash commands, and what the program
    /// writes into your turn (reminders, skill texts, summaries, hook output,
    /// messages of other agents) are left out. For self-analysis.
    Messages {
        /// Which side to dump (default: user, what you typed).
        #[arg(long, value_enum, default_value = "user")]
        role: RoleFilter,
        /// Only dump sessions from one source: `claude`, `codex`, or `opencode`.
        #[arg(long, value_enum)]
        source: Option<SourceFilter>,
        /// Emit machine-readable JSON (for the skill).
        #[arg(long)]
        json: bool,
        /// Cap the number of messages (default: no cap, dump everything).
        #[arg(long)]
        limit: Option<usize>,
        /// Dump the most recent messages instead of the oldest (needs --limit).
        #[arg(long)]
        tail: bool,
    },
    /// Read a session.
    Show {
        /// Session id (short UUID prefix accepted).
        id: String,
        /// Reconstruct and include pre-compaction history.
        #[arg(long)]
        recovered: bool,
        /// Show only the first N messages.
        #[arg(long)]
        head: Option<usize>,
        /// Show only the last N messages.
        #[arg(long)]
        tail: Option<usize>,
        /// Show a 1-based inclusive range, e.g. 10:20 (or 10-20).
        #[arg(long)]
        range: Option<String>,
        /// Print only the message count, nothing else.
        #[arg(long)]
        count: bool,
        /// Read the session from wend cloud (the default once logged in, when
        /// the session is not on this machine).
        #[arg(long, conflicts_with = "local")]
        cloud: bool,
        /// Use the local index only.
        #[arg(long)]
        local: bool,
        /// Look only in this team's shared sessions (exact id).
        #[arg(long, conflicts_with_all = ["local", "recovered"])]
        team: Option<String>,
        /// The teammate whose session it is, when two have the same id.
        #[arg(long, value_name = "EMAIL", conflicts_with = "local")]
        member: Option<String>,
        /// Include tool calls and results in a teammate's session.
        #[arg(long)]
        tools: bool,
    },
    /// List sessions by project and worktree.
    Tree {
        /// Project name or path filter (optional).
        project: Option<String>,
    },
    /// Print the command that reopens a session.
    Resume {
        /// Session id (short UUID prefix accepted).
        id: String,
        /// Take the session from wend cloud, downloading it here first if this
        /// machine does not have it (the default once logged in, when the
        /// session is not in the local index).
        #[arg(long, conflicts_with = "local")]
        cloud: bool,
        /// Use the local index only.
        #[arg(long)]
        local: bool,
        /// With --cloud: the local checkout to resume in, when the session's
        /// original directory does not exist on this machine.
        #[arg(long)]
        cwd: Option<std::path::PathBuf>,
        /// Look only in this team's shared sessions (exact id).
        #[arg(long, conflicts_with = "local")]
        team: Option<String>,
        /// The teammate whose session it is, when two have the same id.
        #[arg(long, value_name = "EMAIL", conflicts_with = "local")]
        member: Option<String>,
        /// Fork a teammate's session without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Find the session that wrote a line of code, and why.
    ///
    /// Run inside the repository. Only hashes of the commit's lines around the
    /// target leave this machine, never code or file names.
    Why {
        /// `<file>:<line>`, the file relative to the current directory.
        target: String,
        /// Only this team's shared sessions.
        #[arg(long, conflicts_with = "local")]
        team: Option<String>,
        /// Only this machine's index, even when logged in.
        #[arg(long)]
        local: bool,
        /// Emit machine-readable JSON (for the skill).
        #[arg(long)]
        json: bool,
    },
    /// Create a team, add people, list members and shares.
    Team {
        #[command(subcommand)]
        action: TeamAction,
    },
    /// Share a repository's sessions, or one session, with a team.
    ///
    /// Without a session: this repository's, past and future.
    Share {
        /// Share only this session (id or its start, as `wend search` prints
        /// it). Uploads that one session, after a preview, and prints a link
        /// for the team.
        #[arg(conflicts_with = "folder")]
        session: Option<String>,
        /// The team (needed when you are in more than one).
        #[arg(long)]
        team: Option<String>,
        /// Share every session started in this folder or below it, on this
        /// machine, instead of a git repository's.
        #[arg(long)]
        folder: bool,
        /// Skip the confirmation (read the preview first).
        #[arg(long)]
        yes: bool,
    },
    /// Stop sharing.
    ///
    /// By share name or session id, or this repository's shares when run
    /// inside it.
    Unshare {
        /// Share name or id, or a shared session's id, as `wend team ls`
        /// prints it. Without one: every share of yours that covers this
        /// folder, after a confirmation.
        name: Option<String>,
        /// Only this team.
        #[arg(long)]
        team: Option<String>,
        /// Remove the covering shares without asking.
        #[arg(long)]
        yes: bool,
    },
    /// `/wend:share` in Claude Code: the plugin's hook pipes in what the
    /// person typed.
    #[command(hide = true)]
    ShareHook,
    /// Connect this machine with a one-time token.
    Login {
        /// Enrollment token (or set WEND_ENROLL_TOKEN).
        #[arg(long, num_args = 0..=1, default_missing_value = "")]
        enroll: Option<String>,
        /// Another server (https; plain http only for localhost).
        /// Default: https://wend.usxperiments.com
        #[arg(long)]
        server: Option<String>,
        /// Name shown for this device in the device list.
        #[arg(long)]
        device_name: Option<String>,
    },
    /// Disconnect this machine and revoke its token.
    Logout,
    /// List your machines, add one, revoke one.
    Devices {
        #[command(subcommand)]
        action: Option<DevicesAction>,
    },
    /// Open the web app, signed in.
    ///
    /// Opens the browser, or prints the link over SSH or without a display.
    Web {
        /// Print the sign-in link instead of opening the browser.
        #[arg(long)]
        print: bool,
    },
    /// Remove secrets from your sessions and upload them.
    ///
    /// Asks before the first upload of each source; --dry-run uploads nothing.
    Sync {
        /// Show what would be redacted and uploaded; upload nothing.
        #[arg(long)]
        dry_run: bool,
        /// Confirm uploading sources this device has not uploaded before.
        #[arg(long)]
        yes: bool,
        /// Run silently for agent hooks: only already-confirmed sources,
        /// one at a time, output to a log file.
        #[arg(long, hide = true)]
        background: bool,
        /// Also upload transcripts you compressed (.jsonl.gz).
        #[arg(long, conflicts_with = "background")]
        include_compressed: bool,
    },
    /// Delete local transcripts that wend cloud holds a proven backup of.
    Offload {
        /// Only transcripts untouched for at least this many days.
        #[arg(long)]
        older_than: u32,
        /// Show what would be deleted and what is lost; delete nothing.
        #[arg(long)]
        dry_run: bool,
        /// Skip the confirmation.
        #[arg(long)]
        yes: bool,
    },
    /// Export a session to a file.
    // Hidden until it does something.
    #[command(hide = true)]
    Export {
        /// Session id (short UUID prefix accepted).
        id: String,
        /// Output format.
        #[arg(long, default_value = "md")]
        format: String,
    },
    /// Give a session a name you can search for.
    Name {
        /// Session id (short UUID prefix accepted).
        id: String,
        /// Alias text.
        alias: String,
    },
    /// Set up your agents, wend cloud and your SSH machines.
    ///
    /// Adds wend to Claude Code, Codex and opencode, connects this machine to
    /// wend cloud, and does the same on the machines you pick from
    /// ~/.ssh/config. It asks before each step; run it again at any time.
    Setup {
        /// Add wend to the agents without asking. The other steps still ask.
        #[arg(long)]
        yes: bool,
    },
    /// The other end of `wend setup`, on a machine it reached over SSH.
    #[command(hide = true)]
    SetupRemote,
    /// Install the newest release over this one.
    Update {
        /// Only report what the newest release is, changing nothing.
        #[arg(long)]
        check: bool,
    },
    /// Show where wend looks and what it found.
    Doctor,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grouped_help_lists_every_command_once() {
        let mut cmd = command();
        let names: Vec<String> = cmd
            .get_subcommands()
            .filter(|c| !c.is_hide_set())
            .map(|c| c.get_name().to_string())
            .collect();
        let help = cmd.render_help().to_string();
        for name in names {
            let line = format!("\n  {name:<9} ");
            assert_eq!(help.matches(&line).count(), 1, "{name}:\n{help}");
        }
        assert!(help.lines().all(|l| l.chars().count() <= 80), "{help}");
    }
}
