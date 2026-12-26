//! Command-line surface. Subcommands are scaffolded here and filled in across
//! the build steps (index → search → show → recover → tree → …).

use clap::{Parser, Subcommand, ValueEnum};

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

/// wend: index, search and resume your coding-agent sessions (Claude Code,
/// Codex, opencode).
#[derive(Debug, Parser)]
#[command(name = "wend", version, about)]
pub struct Cli {
    /// Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean.
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    pub verbose: u8,

    #[command(subcommand)]
    pub command: Command,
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
    /// Build or update the local index from Claude Code, Codex, and opencode history.
    Index {
        /// Re-index only files whose mtime/size changed.
        #[arg(long)]
        incremental: bool,
        /// Also index subagent transcripts (larger; topology-only by default).
        #[arg(long)]
        include_subagents: bool,
        /// Also index transcripts you compressed (.jsonl.gz). The index grows
        /// by about three times their compressed size.
        #[arg(long)]
        include_compressed: bool,
        /// Generate embeddings for semantic search (opt-in, slower).
        #[arg(long)]
        embed: bool,
    },
    /// Search past sessions by keyword.
    Search {
        /// Free-text query.
        query: String,
        #[cfg_attr(
            any(feature = "semantic", feature = "azure"),
            doc = "Search by meaning: keyword fused with embeddings (run `wend index --embed` first)."
        )]
        #[cfg_attr(
            not(any(feature = "semantic", feature = "azure")),
            doc = "Search by meaning. This build has no embeddings and searches by keyword; install with `--features semantic` (or `azure`) to enable it."
        )]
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
        /// Skip the index and grep the raw transcripts instead. Slower on a
        /// huge corpus, but needs no `wend index` first; newest session first.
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
    /// Dump your own typed messages across all sessions, in flow order.
    ///
    /// Real prompts only: tool results, system reminders, and slash commands
    /// are excluded (same filter the semantic index uses). For self-analysis.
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
    /// Show a session transcript by id.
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
    /// Show the worktree/subagent topology for a project.
    Tree {
        /// Project name or path filter (optional).
        project: Option<String>,
    },
    /// Print the command to resume a session.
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
    /// Which session wrote a committed line, and why.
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
    /// Create and manage teams of wend cloud accounts.
    Team {
        #[command(subcommand)]
        action: TeamAction,
    },
    /// Share this repository's sessions, past and future, with a team.
    Share {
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
    /// Stop sharing: by share name, or this repository's shares when run inside it.
    Unshare {
        /// Share name or id, as `wend team ls` prints it. Without one: every
        /// share of yours that covers this folder, after a confirmation.
        name: Option<String>,
        /// Only this team.
        #[arg(long)]
        team: Option<String>,
        /// Remove the covering shares without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Connect this machine to wend cloud with a one-time enrollment token.
    Login {
        /// Enrollment token (or set WEND_ENROLL_TOKEN).
        #[arg(long, num_args = 0..=1, default_missing_value = "")]
        enroll: Option<String>,
        /// Server URL you were given (https; plain http only for localhost).
        #[arg(long)]
        server: Option<String>,
        /// Name shown for this device in the device list.
        #[arg(long)]
        device_name: Option<String>,
    },
    /// Disconnect this machine from wend cloud (revokes its token).
    Logout,
    /// The machines on your wend cloud account: list, add one, revoke one.
    Devices {
        #[command(subcommand)]
        action: Option<DevicesAction>,
    },
    /// Sign in to the wend cloud web app from this terminal: opens the
    /// browser, or prints the link over SSH or without a display.
    Web {
        /// Print the sign-in link instead of opening the browser.
        #[arg(long)]
        print: bool,
    },
    /// Scrub secrets from your Claude Code and Codex transcripts and upload them to wend cloud.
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
    },
    /// Delete local Claude Code and Codex transcripts that wend cloud holds.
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
    /// Give a session a custom alias (searchable).
    Name {
        /// Session id (short UUID prefix accepted).
        id: String,
        /// Alias text.
        alias: String,
    },
    /// Fetch the newest release and install it over this binary.
    Update {
        /// Only report what the newest release is, changing nothing.
        #[arg(long)]
        check: bool,
    },
    /// Report index health, paths, and capabilities.
    Doctor,
}
