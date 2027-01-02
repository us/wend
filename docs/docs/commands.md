# Commands

Every wend subcommand, with the help text exactly as `wend COMMAND --help` prints it. This page is generated from the CLI, so it matches the build it was written against. Run `wend --help` to see what your installed version has, and `wend update` to get the newest release.

One global flag applies everywhere: `-v` (repeat as `-vv`) raises log verbosity. Logs go to stderr, so standard output stays clean for scripts.

## All commands

```text
Find and reopen your Claude Code, Codex and opencode sessions

Usage: wend [OPTIONS] [COMMAND]

  wend           your newest sessions
  wend search "words you remember"

Find and reopen sessions:
  search    Find a session by what was said in it
  show      Read a session
  resume    Print the command that reopens a session
  recap     What a session was for, and what it left open
  why       Find the session that wrote a line of code, and why
  tree      List sessions by project and worktree
  name      Give a session a name you can search for
  messages  Print the messages you typed, across all sessions

wend cloud (optional):
  login     Connect this machine with a one-time token
  sync      Remove secrets from your sessions and upload them
  web       Open the web app, signed in
  devices   List your machines, add one, revoke one
  offload   Delete local transcripts that wend cloud holds a proven backup of
  logout    Disconnect this machine and revoke its token

Teams:
  team      Create a team, add people, list members and shares
  share     Share a repository's sessions, or one session, with a team
  unshare   Stop sharing

Setup:
  setup     Set up your agents, wend cloud and your SSH machines
  index     Update the local index now
  doctor    Show where wend looks and what it found
  update    Install the newest release over this one

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
  -V, --version     Print version

Help on one command: wend <COMMAND> --help
Guide: https://usxperiments.com/wend/
```

## Local commands

### wend setup

The installer runs this too. See [Install](#install).

```text
Set up your agents, wend cloud and your SSH machines.

Adds wend to Claude Code, Codex and opencode, connects this machine to wend cloud, and does the same on the machines you pick from ~/.ssh/config. It asks before each step; run it again at any time.

Usage: wend setup [OPTIONS]

Options:
  -v, --verbose...
          Print logs to stderr (-vv for more)

      --yes
          Add wend to the agents without asking. The other steps still ask

  -h, --help
          Print help (see a summary with '-h')
```

### wend index

```text
Update the local index now.

Commands that read the index update it first, so you only need this for a full rebuild or for the extra transcripts its options add.

Usage: wend index [OPTIONS]

Options:
      --incremental
          Re-index only files whose mtime/size changed

  -v, --verbose...
          Print logs to stderr (-vv for more)

      --include-subagents
          Also index subagent transcripts (larger). A search then finds their text and names the parent session

      --include-compressed
          Also index transcripts you compressed (.jsonl.gz). The index grows by about three times their compressed size

  -h, --help
          Print help (see a summary with '-h')
```

### wend search

See [Search](#search).

```text
Find a session by what was said in it

Usage: wend search [OPTIONS] <WORDS>...

Arguments:
  <WORDS>...
          Words you remember; quotes are optional

Options:
  -v, --verbose...
          Print logs to stderr (-vv for more)

      --json
          Emit machine-readable JSON (for the skill)

      --role <ROLE>
          Only match messages from one side: `user` or `assistant`

          Possible values:
          - user:      Only messages you typed
          - assistant: Only the model's replies

      --source <SOURCE>
          Only match sessions from one source: `claude`, `codex`, or `opencode`

          Possible values:
          - claude:   Claude Code sessions
          - codex:    Codex rollout logs
          - opencode: Opencode sessions

      --live
          Skip the index and read the raw transcripts instead. Slower on a large history; newest session first

      --limit <LIMIT>
          Max results

          [default: 20]

      --project <PROJECT>
          Only sessions whose project path or name contains this text

      --since <SINCE>
          Only sessions active in the last N days

      --cloud
          Search wend cloud (the default once logged in)

      --local
          Search the local index even when logged in to wend cloud

      --team[=<TEAM>]
          Search your team's shared sessions; `--team=<name>` when you are in more than one. Also matches tool output inside messages

  -h, --help
          Print help (see a summary with '-h')
```

`--cloud` and `--local` exclude each other. `--team` cannot be combined with `--local`, `--live`, `--semantic` or `--cloud`.

### wend show

See [Show and resume](#show-and-resume).

```text
Read a session

Usage: wend show [OPTIONS] <ID>

Arguments:
  <ID>  Session id (short UUID prefix accepted)

Options:
      --recovered       Reconstruct and include pre-compaction history
  -v, --verbose...      Print logs to stderr (-vv for more)
      --head <HEAD>     Show only the first N messages
      --tail <TAIL>     Show only the last N messages
      --range <RANGE>   Show a 1-based inclusive range, e.g. 10:20 (or 10-20)
      --count           Print only the message count, nothing else
      --cloud           Read the session from wend cloud (the default once logged in, when the session is not on this machine)
      --local           Use the local index only
      --team <TEAM>     Look only in this team's shared sessions (exact id)
      --member <EMAIL>  The teammate whose session it is, when two have the same id
      --tools           Include tool calls and results in a teammate's session
  -h, --help            Print help
```

`--cloud` and `--local` exclude each other. `--team` cannot be combined with `--local` or `--recovered`.

### wend resume

See [Show and resume](#show-and-resume).

```text
Print the command that reopens a session

Usage: wend resume [OPTIONS] <ID>

Arguments:
  <ID>  Session id (short UUID prefix accepted)

Options:
      --cloud           Take the session from wend cloud, downloading it here first if this machine does not have it (the default once logged in, when the session is not in the local index)
  -v, --verbose...      Print logs to stderr (-vv for more)
      --local           Use the local index only
      --cwd <CWD>       With --cloud: the local checkout to resume in, when the session's original directory does not exist on this machine
      --team <TEAM>     Look only in this team's shared sessions (exact id)
      --member <EMAIL>  The teammate whose session it is, when two have the same id
      --yes             Fork a teammate's session without asking
  -h, --help            Print help
```

`--cloud` and `--local` exclude each other, and so do `--team` and `--local`.

### wend name

```text
Give a session a name you can search for

Usage: wend name [OPTIONS] <ID> <ALIAS>

Arguments:
  <ID>     Session id (short UUID prefix accepted)
  <ALIAS>  Alias text

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend tree

```text
List sessions by project and worktree

Usage: wend tree [OPTIONS] [PROJECT]

Arguments:
  [PROJECT]  Project name or path filter (optional)

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend recap

See [Recall and recap](#recall-and-recap).

```text
What a session was for, and what it left open.

Reads the compaction summaries Claude Code already wrote; they record the original request and the pending tasks. Sessions that never compacted only get their opening message, because anything more would be guesswork.

Usage: wend recap [OPTIONS] <ID>

Arguments:
  <ID>
          Session id or a unique prefix

Options:
      --full
          Show every parsed section, not just intent and pending work

  -v, --verbose...
          Print logs to stderr (-vv for more)

      --json
          Emit machine-readable JSON (for the skill)

  -h, --help
          Print help (see a summary with '-h')
```

### wend recall

Needs a build with semantic search; `wend --help` lists it only there. See [Recall and recap](#recall-and-recap).

```text
Find how you reacted in similar past situations.

Describe what an agent just did, and this returns what you actually said the last times you faced something like it, verbatim, with provenance. Evidence, not authority: it never stands in for your approval.

Usage: wend recall [OPTIONS] <SITUATION>

Arguments:
  <SITUATION>
          The current situation: what the agent did or is proposing

Options:
      --json
          Emit machine-readable JSON (for the skill)

  -v, --verbose...
          Print logs to stderr (-vv for more)

      --limit <LIMIT>
          Max precedents

          [default: 8]

  -h, --help
          Print help (see a summary with '-h')
```

### wend messages

```text
Print the messages you typed, across all sessions.

Real prompts only: tool results, slash commands, and what the program writes into your turn (reminders, skill texts, summaries, hook output, messages of other agents) are left out. For self-analysis.

Usage: wend messages [OPTIONS]

Options:
      --role <ROLE>
          Which side to dump (default: user, what you typed)

          Possible values:
          - user:      Only messages you typed
          - assistant: Only the model's replies

          [default: user]

  -v, --verbose...
          Print logs to stderr (-vv for more)

      --source <SOURCE>
          Only dump sessions from one source: `claude`, `codex`, or `opencode`

          Possible values:
          - claude:   Claude Code sessions
          - codex:    Codex rollout logs
          - opencode: Opencode sessions

      --json
          Emit machine-readable JSON (for the skill)

      --limit <LIMIT>
          Cap the number of messages (default: no cap, dump everything)

      --tail
          Dump the most recent messages instead of the oldest (needs --limit)

  -h, --help
          Print help (see a summary with '-h')
```

### wend why

See [Why is this line here](#why).

```text
Find the session that wrote a line of code, and why.

Run inside the repository. Only hashes of the commit's lines around the target leave this machine, never code or file names.

Usage: wend why [OPTIONS] <TARGET>

Arguments:
  <TARGET>
          `<file>:<line>`, the file relative to the current directory

Options:
      --team <TEAM>
          Only this team's shared sessions

  -v, --verbose...
          Print logs to stderr (-vv for more)

      --local
          Only this machine's index, even when logged in

      --json
          Emit machine-readable JSON (for the skill)

  -h, --help
          Print help (see a summary with '-h')
```

`--team` and `--local` exclude each other.

### wend export

Not implemented yet: the command exists but says so and exits with an error. Use `wend show` to read a transcript for now.

```text
Export a session to a file

Usage: wend export [OPTIONS] <ID>

Arguments:
  <ID>  Session id (short UUID prefix accepted)

Options:
      --format <FORMAT>  Output format [default: md]
  -v, --verbose...       Print logs to stderr (-vv for more)
  -h, --help             Print help
```

### wend doctor

```text
Show where wend looks and what it found

Usage: wend doctor [OPTIONS]

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend update

```text
Install the newest release over this one

Usage: wend update [OPTIONS]

Options:
      --check       Only report what the newest release is, changing nothing
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

## Cloud and team commands

These need a wend cloud account. See [Teams and sharing](#teams-and-sharing).

### wend login

See [Cloud getting started](#cloud-getting-started).

```text
Connect this machine with a one-time token

Usage: wend login [OPTIONS]

Options:
      --enroll [<ENROLL>]          Enrollment token (or set WEND_ENROLL_TOKEN)
  -v, --verbose...                 Print logs to stderr (-vv for more)
      --server <SERVER>            Another server (https; plain http only for localhost). Default: https://wend.usxperiments.com
      --device-name <DEVICE_NAME>  Name shown for this device in the device list
  -h, --help                       Print help
```

### wend logout

```text
Disconnect this machine and revoke its token

Usage: wend logout [OPTIONS]

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend devices

See [wend cloud: getting started](#cloud-getting-started).

```text
List your machines, add one, revoke one

Usage: wend devices [OPTIONS] [COMMAND]

Commands:
  add     Print a 10-minute token and the command that adds a new machine
  revoke  Revoke a machine: it is signed out, with the browser sessions it opened
  help    Print this message or the help of the given subcommand(s)

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

`wend devices` without a subcommand lists the machines on your account.

### wend web

See [wend cloud: getting started](#cloud-getting-started).

```text
Open the web app, signed in.

Opens the browser, or prints the link over SSH or without a display.

Usage: wend web [OPTIONS]

Options:
      --print
          Print the sign-in link instead of opening the browser

  -v, --verbose...
          Print logs to stderr (-vv for more)

  -h, --help
          Print help (see a summary with '-h')
```

### wend sync

See [Privacy](#privacy).

```text
Remove secrets from your sessions and upload them.

Asks before the first upload of each source; --dry-run uploads nothing.

Usage: wend sync [OPTIONS]

Options:
      --dry-run
          Show what would be redacted and uploaded; upload nothing

  -v, --verbose...
          Print logs to stderr (-vv for more)

      --yes
          Confirm uploading sources this device has not uploaded before

      --include-compressed
          Also upload transcripts you compressed (.jsonl.gz)

  -h, --help
          Print help (see a summary with '-h')
```

### wend offload

See [Offload](#offload).

```text
Delete local transcripts that wend cloud holds a proven backup of

Usage: wend offload [OPTIONS] --older-than <OLDER_THAN>

Options:
      --older-than <OLDER_THAN>  Only transcripts untouched for at least this many days
  -v, --verbose...               Print logs to stderr (-vv for more)
      --dry-run                  Show what would be deleted and what is lost; delete nothing
      --yes                      Skip the confirmation
  -h, --help                     Print help
```

### wend share

See [Teams and sharing](#teams-and-sharing).

```text
Share a repository's sessions, or one session, with a team.

Without a session: this repository's, past and future.

Usage: wend share [OPTIONS] [SESSION]

Arguments:
  [SESSION]
          Share only this session (id or its start, as `wend search` prints it). Uploads that one session, after a preview, and prints a link for the team

Options:
      --team <TEAM>
          The team (needed when you are in more than one)

  -v, --verbose...
          Print logs to stderr (-vv for more)

      --folder
          Share every session started in this folder or below it, on this machine, instead of a git repository's

      --yes
          Skip the confirmation (read the preview first)

  -h, --help
          Print help (see a summary with '-h')
```

### wend unshare

```text
Stop sharing.

By share name or session id, or this repository's shares when run inside it.

Usage: wend unshare [OPTIONS] [NAME]

Arguments:
  [NAME]
          Share name or id, or a shared session's id, as `wend team ls` prints it. Without one: every share of yours that covers this folder, after a confirmation

Options:
      --team <TEAM>
          Only this team

  -v, --verbose...
          Print logs to stderr (-vv for more)

      --yes
          Remove the covering shares without asking

  -h, --help
          Print help (see a summary with '-h')
```

### wend devices add

```text
Print a 10-minute token and the command that adds a new machine

Usage: wend devices add [OPTIONS]

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend devices revoke

```text
Revoke a machine: it is signed out, with the browser sessions it opened

Usage: wend devices revoke [OPTIONS] <ID>

Arguments:
  <ID>  The device id, as `wend devices` lists it

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend team

```text
Create a team, add people, list members and shares

Usage: wend team [OPTIONS] <COMMAND>

Commands:
  create  Create a team; you become its owner
  add     Add an account by email (owner only); it joins once it accepts
  accept  Accept a team you were added to
  remove  Remove a member (owner only); their shares in the team go too
  leave   Leave a team; your shares in it go too
  delete  Delete a team with its memberships and shares (owner only)
  ls      List your teams: members, pending adds, shares
  help    Print this message or the help of the given subcommand(s)

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend team create

```text
Create a team; you become its owner

Usage: wend team create [OPTIONS] <NAME>

Arguments:
  <NAME>  Team name

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend team add

```text
Add an account by email (owner only); it joins once it accepts

Usage: wend team add [OPTIONS] <TEAM> <EMAIL>...

Arguments:
  <TEAM> <EMAIL>...  [TEAM] EMAIL

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend team accept

```text
Accept a team you were added to

Usage: wend team accept [OPTIONS] [TEAM]

Arguments:
  [TEAM]  Team name (needed when several are waiting)

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend team remove

```text
Remove a member (owner only); their shares in the team go too

Usage: wend team remove [OPTIONS] <TEAM> <EMAIL>...

Arguments:
  <TEAM> <EMAIL>...  [TEAM] EMAIL

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend team leave

```text
Leave a team; your shares in it go too

Usage: wend team leave [OPTIONS] [TEAM]

Arguments:
  [TEAM]  Team name

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

### wend team delete

```text
Delete a team with its memberships and shares (owner only)

Usage: wend team delete [OPTIONS] [TEAM]

Arguments:
  [TEAM]  Team name

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
      --yes         Skip the confirmation
  -h, --help        Print help
```

### wend team ls

```text
List your teams: members, pending adds, shares

Usage: wend team ls [OPTIONS] [TEAM]

Arguments:
  [TEAM]  Only this team

Options:
  -v, --verbose...  Print logs to stderr (-vv for more)
  -h, --help        Print help
```

## Environment variables

- `WEND_PROJECTS`: Claude Code sessions directory. Default `projects` in `CLAUDE_CONFIG_DIR`, else `~/.claude/projects`.
- `WEND_CODEX_SESSIONS`: Codex sessions directory. Default `sessions` in `CODEX_HOME`, else `~/.codex/sessions`.
- `WEND_OPENCODE_DB`: opencode database file.
- `WEND_DB`: Where wend keeps its index.
- `WEND_CREDENTIALS`: Where the cloud login is stored.
- `WEND_ENROLL_TOKEN`: Enrollment token for `wend login` and `wend setup`.
- `WEND_ENROLL_SERVER`: The wend cloud server `wend setup` connects to, when it is not wend.usxperiments.com.
- `WEND_ALLOW_NONINTERACTIVE`: Set to `1` to run a terminal-only command from a script, for that one command.
- `WEND_EMBED_THREADS`: Cap on threads used while embedding.
- `WEND_MODEL_CACHE`: Where the local embedding model is cached.
- `WEND_AZURE_ENDPOINT`: Azure embedding endpoint. Set together with the next two, or none.
- `WEND_AZURE_KEY`: Azure embedding key.
- `WEND_AZURE_DEPLOYMENT`: Azure embedding deployment name.
- `WEND_LOG`: Log filter, as an alternative to `-v`.
