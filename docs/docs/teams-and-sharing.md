# Teams and sharing

This page covers sharing with a team: what the wend client does when you share, search and manage teams. wend cloud is an optional service that keeps a scrubbed copy of your sessions, lets you read them from another machine, and lets a team search what its members chose to share. The cloud itself is a closed beta: you need an invitation, which comes with an enrollment token and a server address. Everything here is skipped entirely if you never log in, and the rest of wend works the same without it.

## Log in, sync and offload

Those steps have their own pages: [wend cloud: getting started](#cloud-getting-started) for login, the first dry run and sync, [Privacy](#privacy) for what is scrubbed and what leaves your machine, and [Offload](#offload) for deleting local transcripts that the cloud holds in a proven backup.

## Share with a team

Teams are groups of cloud accounts. You share a repository, a folder or one session, and only what you share is visible to teammates.

```bash
wend team create core
wend team add core alice@example.com
```

The invited account joins when the person who holds it runs `wend team accept`. Then, inside a repository:

```bash
wend share
```

`wend share` matches sessions by the repository's identity (its root commit and remotes), so every checkout of that repository is covered, past and future sessions alike. Before it shares anything it shows who is in the team and what would be shared, and asks you to confirm.

Many sessions start in a folder that is not a git repository. For those:

```bash
wend share --folder
```

That shares every session started in the current folder or below it, on this machine only. A folder share belongs to the machine that made it and survives logout and login. wend refuses folders too broad to mean one project: the filesystem root, your home folder or anything above it, and drive or volume roots.

Teammates never see the absolute paths of your folders, but transcripts themselves can contain file paths, so look at the preview before you confirm.

### Share one session

To show a teammate one conversation and nothing else, type this in Claude Code, in the session itself:

```text
/wend:share
```

It shows what would go: the title, how many messages, which secrets were removed and who is in the team. Nothing is uploaded yet. `/wend:share yes` uploads that one session and prints a link. In more than one team, name it: `/wend:share core`.

From a terminal the same works for a session of any tool, by the id `wend search` prints:

```bash
wend share 7242d5ee
```

- **Only members of the team can open the link**, after signing in. There is no public link.
- Your other sessions stay where they are. Sharing one session does not start syncing the rest.
- What you add to the session later stays on your machine until you share it again. On a machine that syncs this tool, it follows by itself.
- Everyone in the team, now or later, can read the whole session: what you and the agent wrote, tool output such as file contents, and what your setup adds to it, such as CLAUDE.md. Known secret patterns are removed first, but read [what scrubbing cannot catch](#privacy).

`wend unshare 7242d5ee` closes the link. The copy in your own account stays; delete it in the web app if you want it gone.

### Search what the team shared

```bash
wend search --team "why redis"
```

`--team` searches the sessions teammates shared. With several teams, name one: `--team=core` (the equals sign is required). Team search also matches tool output inside messages. Read a teammate's session with `wend show SESSION_ID --team core`, and add `--member EMAIL` when two members have the same session id, or `--tools` to include tool calls and results.

`wend resume SESSION_ID --team core` forks a teammate's session onto your machine so you can continue from it. Because that changes what lives on your machine, wend asks first, and `--yes` skips the question.

### See and undo sharing

```bash
wend team ls
wend unshare
```

`wend team ls` lists your teams with their members, pending invitations, your shares, and what is not covered by any share. `wend unshare` with no argument removes every share of yours that covers the current folder, after a confirmation. Give it a share name or a session id as `wend team ls` prints it to remove one share, and `--team NAME` to limit it to one team.

### Team membership

| Command | What it does |
|---|---|
| `wend team create NAME` | Create a team; you become its owner. |
| `wend team add TEAM EMAIL` | Invite an account by email (owner only). The team name may be left out when you are in exactly one team. |
| `wend team accept [TEAM]` | Accept a team you were invited to. |
| `wend team remove TEAM EMAIL` | Remove a member (owner only). Their shares in the team go too. |
| `wend team leave [TEAM]` | Leave a team. Your shares in it go too. |
| `wend team delete [TEAM]` | Delete a team with its memberships and shares (owner only). `--yes` skips the confirmation. |
| `wend team ls [TEAM]` | List teams, members, pending invitations and shares. |

If two of your teams have the same name, wend does not guess: it prints the id of each, and you use the id in place of the name.

## Commands that only run in a terminal

Commands that change what you share or who can reach your account (`login`, `share`, `offload`, `web`, `devices add`, `devices revoke`, `team create`, `add`, `accept`, `remove` and `delete`, forking a teammate's session with `resume`, and `sync --yes` when it would add a source never uploaded before) refuse to run unless a person is at a terminal. The one way without a terminal is `/wend:share`, typed by you in Claude Code. This protects agents that run with pre-approved permissions, such as wend's own skills, from being talked into sharing something.

```text
error: wend login changes what you share; run it yourself in a terminal
```

An agent with unrestricted shell access can still do anything you can, so treat this as a seat belt rather than a lock. To script one of these commands on purpose, set `WEND_ALLOW_NONINTERACTIVE=1` for that single command.

Commands that need the cloud say so when you are not logged in:

```text
error: not logged in to wend cloud. Run `wend setup` with your invite; no account yet: https://wend.usxperiments.com/start
```
