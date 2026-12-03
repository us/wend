# Commands

These docs follow the next release (0.3.0). Until it ships, the cloud, team, why and filter commands need a build from main.

Every wend subcommand, with the help text exactly as `wend COMMAND --help` prints it. This page is generated from the CLI, so it matches the build it was written against. Run `wend --help` to see what your installed version has, and `wend update` to get the newest release.

One global flag applies everywhere: `-v` (repeat as `-vv`) raises log verbosity. Logs go to stderr, so standard output stays clean for scripts.

## All commands

```text
wend: index, search and resume your coding-agent sessions (Claude Code, Codex, opencode)

Usage: wend [OPTIONS] <COMMAND>

Commands:
  index     Build or update the local index from Claude Code, Codex, and opencode history
  search    Search past sessions by keyword
  recall    Find how you reacted in similar past situations
  recap     What a session was for, and what it left open
  messages  Dump your own typed messages across all sessions, in flow order
  show      Show a session transcript by id
  tree      Show the worktree/subagent topology for a project
  resume    Print the command to resume a session
  why       Which session wrote a committed line, and why
  team      Create and manage teams of wend cloud accounts
  share     Share this repository's sessions, past and future, with a team
  unshare   Stop sharing: by share name, or this repository's shares when run inside it
  login     Connect this machine to wend cloud with a one-time enrollment token
  logout    Disconnect this machine from wend cloud (revokes its token)
  devices   The machines on your wend cloud account: list, add one, revoke one
  web       Sign in to the wend cloud web app from this terminal: opens the browser, or prints the link over SSH or without a display
  sync      Scrub secrets from your Claude Code and Codex transcripts and upload them to wend cloud
  offload   Delete local Claude Code and Codex transcripts that wend cloud holds
  export    Export a session to a file
  name      Give a session a custom alias (searchable)
  update    Fetch the newest release and install it over this binary
  doctor    Report index health, paths, and capabilities
  help      Print this message or the help of the given subcommand(s)

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
  -V, --version     Print version
```

## Local commands

### wend index

```text
Build or update the local index from Claude Code, Codex, and opencode history

Usage: wend index [OPTIONS]

Options:
      --incremental        Re-index only files whose mtime/size changed
  -v, --verbose...         Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
      --include-subagents  Also index subagent transcripts (larger; topology-only by default)
      --embed              Generate embeddings for semantic search (opt-in, slower)
  -h, --help               Print help
```

### wend search

See [Search](#search).

```text
Search past sessions by keyword

Usage: wend search [OPTIONS] <QUERY>

Arguments:
  <QUERY>
          Free-text query

Options:
      --semantic
          Search by meaning. This build has no embeddings and searches by keyword; install with `--features semantic` (or `azure`) to enable it

  -v, --verbose...
          Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean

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
          Skip the index and grep the raw transcripts instead. Slower on a huge corpus, but needs no `wend index` first; newest session first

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
Show a session transcript by id

Usage: wend show [OPTIONS] <ID>

Arguments:
  <ID>  Session id (short UUID prefix accepted)

Options:
      --recovered       Reconstruct and include pre-compaction history
  -v, --verbose...      Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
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
Print the command to resume a session

Usage: wend resume [OPTIONS] <ID>

Arguments:
  <ID>  Session id (short UUID prefix accepted)

Options:
      --cloud           Take the session from wend cloud, downloading it here first if this machine does not have it (the default once logged in, when the session is not in the local index)
  -v, --verbose...      Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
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
Give a session a custom alias (searchable)

Usage: wend name [OPTIONS] <ID> <ALIAS>

Arguments:
  <ID>     Session id (short UUID prefix accepted)
  <ALIAS>  Alias text

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend tree

```text
Show the worktree/subagent topology for a project

Usage: wend tree [OPTIONS] [PROJECT]

Arguments:
  [PROJECT]  Project name or path filter (optional)

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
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
          Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean

      --json
          Emit machine-readable JSON (for the skill)

  -h, --help
          Print help (see a summary with '-h')
```

### wend recall

Needs a build with semantic search. See [Recall and recap](#recall-and-recap).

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
          Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean

      --limit <LIMIT>
          Max precedents

          [default: 8]

  -h, --help
          Print help (see a summary with '-h')
```

### wend messages

```text
Dump your own typed messages across all sessions, in flow order.

Real prompts only: tool results, system reminders, and slash commands are excluded (same filter the semantic index uses). For self-analysis.

Usage: wend messages [OPTIONS]

Options:
      --role <ROLE>
          Which side to dump (default: user, what you typed)

          Possible values:
          - user:      Only messages you typed
          - assistant: Only the model's replies

          [default: user]

  -v, --verbose...
          Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean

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
Which session wrote a committed line, and why.

Run inside the repository. Only hashes of the commit's lines around the target leave this machine, never code or file names.

Usage: wend why [OPTIONS] <TARGET>

Arguments:
  <TARGET>
          `<file>:<line>`, the file relative to the current directory

Options:
      --team <TEAM>
          Only this team's shared sessions

  -v, --verbose...
          Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean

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
  -v, --verbose...       Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help             Print help
```

### wend doctor

```text
Report index health, paths, and capabilities

Usage: wend doctor [OPTIONS]

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend update

```text
Fetch the newest release and install it over this binary

Usage: wend update [OPTIONS]

Options:
      --check       Only report what the newest release is, changing nothing
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

## Cloud and team commands

These need a wend cloud account. See [Teams and sharing](#teams-and-sharing).

### wend login

See [Cloud getting started](#cloud-getting-started).

```text
Connect this machine to wend cloud with a one-time enrollment token

Usage: wend login [OPTIONS]

Options:
      --enroll [<ENROLL>]          Enrollment token (or set WEND_ENROLL_TOKEN)
  -v, --verbose...                 Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
      --server <SERVER>            Server URL you were given (https; plain http only for localhost)
      --device-name <DEVICE_NAME>  Name shown for this device in the device list
  -h, --help                       Print help
```

### wend logout

```text
Disconnect this machine from wend cloud (revokes its token)

Usage: wend logout [OPTIONS]

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend devices

See [wend cloud: getting started](#cloud-getting-started).

```text
The machines on your wend cloud account: list, add one, revoke one

Usage: wend devices [OPTIONS] [COMMAND]

Commands:
  add     Print a 10-minute token and the command that adds a new machine
  revoke  Revoke a machine: it is signed out, with the browser sessions it opened
  help    Print this message or the help of the given subcommand(s)

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

`wend devices` without a subcommand lists the machines on your account.

### wend web

See [wend cloud: getting started](#cloud-getting-started).

```text
Sign in to the wend cloud web app from this terminal: opens the browser, or prints the link over SSH or without a display

Usage: wend web [OPTIONS]

Options:
      --print       Print the sign-in link instead of opening the browser
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend sync

See [Privacy](#privacy).

```text
Scrub secrets from your Claude Code and Codex transcripts and upload them to wend cloud

Usage: wend sync [OPTIONS]

Options:
      --dry-run     Show what would be redacted and uploaded; upload nothing
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
      --yes         Confirm uploading sources this device has not uploaded before
  -h, --help        Print help
```

### wend offload

See [Offload](#offload).

```text
Delete local Claude Code and Codex transcripts that wend cloud holds

Usage: wend offload [OPTIONS] --older-than <OLDER_THAN>

Options:
      --older-than <OLDER_THAN>  Only transcripts untouched for at least this many days
  -v, --verbose...               Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
      --dry-run                  Show what would be deleted and what is lost; delete nothing
      --yes                      Skip the confirmation
  -h, --help                     Print help
```

### wend share

See [Teams and sharing](#teams-and-sharing).

```text
Share this repository's sessions, past and future, with a team

Usage: wend share [OPTIONS]

Options:
      --team <TEAM>  The team (needed when you are in more than one)
  -v, --verbose...   Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
      --folder       Share every session started in this folder or below it, on this machine, instead of a git repository's
      --yes          Skip the confirmation (read the preview first)
  -h, --help         Print help
```

### wend unshare

```text
Stop sharing: by share name, or this repository's shares when run inside it

Usage: wend unshare [OPTIONS] [NAME]

Arguments:
  [NAME]  Share name or id, as `wend team ls` prints it. Without one: every share of yours that covers this folder, after a confirmation

Options:
      --team <TEAM>  Only this team
  -v, --verbose...   Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
      --yes          Remove the covering shares without asking
  -h, --help         Print help
```

### wend devices add

```text
Print a 10-minute token and the command that adds a new machine

Usage: wend devices add [OPTIONS]

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend devices revoke

```text
Revoke a machine: it is signed out, with the browser sessions it opened

Usage: wend devices revoke [OPTIONS] <ID>

Arguments:
  <ID>  The device id, as `wend devices` lists it

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend team

```text
Create and manage teams of wend cloud accounts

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
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend team create

```text
Create a team; you become its owner

Usage: wend team create [OPTIONS] <NAME>

Arguments:
  <NAME>  Team name

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend team add

```text
Add an account by email (owner only); it joins once it accepts

Usage: wend team add [OPTIONS] <TEAM> <EMAIL>...

Arguments:
  <TEAM> <EMAIL>...  [TEAM] EMAIL

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend team accept

```text
Accept a team you were added to

Usage: wend team accept [OPTIONS] [TEAM]

Arguments:
  [TEAM]  Team name (needed when several are waiting)

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend team remove

```text
Remove a member (owner only); their shares in the team go too

Usage: wend team remove [OPTIONS] <TEAM> <EMAIL>...

Arguments:
  <TEAM> <EMAIL>...  [TEAM] EMAIL

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend team leave

```text
Leave a team; your shares in it go too

Usage: wend team leave [OPTIONS] [TEAM]

Arguments:
  [TEAM]  Team name

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

### wend team delete

```text
Delete a team with its memberships and shares (owner only)

Usage: wend team delete [OPTIONS] [TEAM]

Arguments:
  [TEAM]  Team name

Options:
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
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
  -v, --verbose...  Increase log verbosity (-v, -vv). Logs go to stderr; stdout stays clean
  -h, --help        Print help
```

## Environment variables

- `WEND_PROJECTS`: Claude Code sessions directory. Default `~/.claude/projects`.
- `WEND_CODEX_SESSIONS`: Codex sessions directory. Default `~/.codex/sessions`.
- `WEND_OPENCODE_DB`: opencode database file.
- `WEND_DB`: Where wend keeps its index.
- `WEND_CREDENTIALS`: Where the cloud login is stored.
- `WEND_ENROLL_TOKEN`: Enrollment token for `wend login`.
- `WEND_ALLOW_NONINTERACTIVE`: Set to `1` to run a terminal-only command from a script, for that one command.
- `WEND_EMBED_THREADS`: Cap on threads used while embedding.
- `WEND_MODEL_CACHE`: Where the local embedding model is cached.
- `WEND_AZURE_ENDPOINT`: Azure embedding endpoint. Set together with the next two, or none.
- `WEND_AZURE_KEY`: Azure embedding key.
- `WEND_AZURE_DEPLOYMENT`: Azure embedding deployment name.
- `WEND_LOG`: Log filter, as an alternative to `-v`.
