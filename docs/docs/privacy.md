# Privacy: what leaves your machine

wend is local first. This page lists every case where data leaves your machine, what exactly is sent, and what protection exists. If a case is not on this page, it does not happen.

## Local by default

With no login and no opt-in feature, wend reads your transcripts and writes its own index file (readable only by you) and your aliases. Search, show, resume, recap, tree, name, messages and the local `wend why` all run on your machine.

That is not the same as never touching the network. The default build includes `wend update` and the cloud commands, and the cases below are the complete list.

## The cases that use the network

| Case | What is sent | When |
|---|---|---|
| `wend update` | A request to GitHub releases for the newest version. | Only when you run it. |
| Local semantic build | Nothing of yours. The first time, it downloads the embedding model files once and caches them. | The first `wend index --embed`, `wend search --semantic` or `wend recall` with that build. |
| Azure semantic build | Your prompts and queries, and the end of what the agent said before each of your replies, after secret scanning. Details below. | Only when you run `wend index --embed`, `wend search --semantic` or `wend recall`, and only with all three Azure variables set. |
| `wend search` while logged in | The query and the filters you gave, to the cloud server. | By default when logged in. `--local`, `--live` and `--semantic` keep it on this machine. |
| `wend show` and `wend resume` while logged in | The session id and the request, to the cloud server. `resume` may download a transcript. | When the session is not on this machine, or with `--cloud` or `--team`. `--local` keeps it on this machine. |
| `wend why` while logged in | Hashes of lines, not code. Details below. | Unless you pass `--local`. |
| `wend login`, `logout`, `sync`, `offload`, `share` and `team` commands | Your login, scrubbed transcripts, and sharing choices, to the cloud server. `logout` asks it to end this machine's login. | Only when you use them. Each source is uploaded only after you confirm it, in `wend sync` or, all at once, in `wend setup`. |
| `wend setup` | To GitHub, a request for the Claude Code plugin. When you connect: your invite and this machine's name, to the cloud server. On machines you pick: the installer and a one-time token, through your own `ssh`. When you type `yes` to the upload: scrubbed transcripts of every agent, from this machine and the ones you picked. | Each part only after you say yes. Reading your SSH config contacts nothing. |
| `wend web` and `wend devices` | A request for a sign-in link, a device list, a new-machine token or a revocation, to the cloud server. No transcript text. | Only when you run them, while logged in. |

## A cloud search sends your query

When you are logged in, `wend search` sends the query text and any filters (`--role`, `--source`, `--project`, `--since`, `--limit`) to the server, and the server answers with the matching hits. The query is run through the same secret scrubbing as transcripts before it leaves your machine, because people paste text from conversations into queries. Scrubbing is pattern matching, so see the remaining risk below.

`wend search --team` sends the query to the server too, to search what your teammates shared. To keep a search on this machine, add `--local`.

## A cloud command can start a background sync

While you are logged in, `wend search`, `wend show`, `wend resume` and `wend why` start `wend sync --background` when they go to the cloud or a team. This is a catch-up, so what you search for is not stale. It follows the same rules as every sync:

- it uploads only sources you have already confirmed on this device;
- it runs one sync at a time, and at most once every five minutes;
- it prints nothing and writes its output to a log file next to your credentials file;
- it does nothing if you are not logged in.

The SessionEnd hook of the [Claude Code plugin](#claude-code-plugin) runs the same background sync when a session ends. Log out with `wend logout` if you want none of this.

## Scrubbing before sync

`wend sync` scrubs each transcript on your machine before uploading it. There are two layers.

- **Text.** Every string is checked against a large set of secret patterns, such as cloud and API keys, access tokens, JWTs, bearer tokens, private keys and URLs with credentials, plus checks for base64-encoded secrets and for high-entropy strings. A match is replaced by a marker such as `[REDACTED:rule-name]`.
- **Tool calls.** The content of a tool call is dropped when it read or wrote a secrets file (an environment file, a key, a credentials file), printed the environment, or ran wend itself. For opencode, the input of a call that was still being written is dropped too. Images and binaries are replaced.

Scrubbing never drops a transcript line, so a scrubbed session still resumes. It changes the contents of lines, not their number. A line that was cut in the middle of a character, after a crash or on a full disk, is uploaded empty; if a tool call is in it, wend does not upload the session. Fields that are signed or encrypted are kept byte for byte, since changing them would break the session.

## Check it first: dry run

```bash
wend sync --dry-run
```

A dry run does everything except the upload, and reports what it would redact per rule and how many tool outputs, images or binaries it would drop. Run it before your first sync and whenever your habits change, for example after starting to work with a new kind of credential.

## You decide per source

The first upload of each source from a device (Claude Code, subagent transcripts, Codex or opencode) needs your explicit `yes`. Background sync never adds a new source. `wend sync --yes` exists for scripts, and like the other commands that change what you share, it refuses to confirm a new source from a non-interactive shell unless you set `WEND_ALLOW_NONINTERACTIVE=1` for that command.

## What a why lookup sends

Nothing with `--local` or when you are not logged in. Otherwise the question is also asked of the cloud and your teams. What is sent is:

- 64-bit hashes of the lines around the target, at most 200,
- hashes of the file's path inside the repository and of your checkout's folder,
- the commit time, and
- the repository's fingerprint (its root commit and remotes), the same one `wend sync` uploads.

Never code and never file names. Lines that look like secrets are never hashed; when the target line is one, `wend why` sends nothing and says so.

## What the Azure build sends

To the Azure resource you own: your prompts, the situation you give `wend recall`, and, for each of your replies, up to the last 1,000 characters of what the agent said before it and which tools it called (recall looks those up). Never tool output. Everything is scanned for secrets first, and matches are replaced before the request is built.

## Sharing with a team

A share exposes the matching sessions to the members of that team. Before it shares anything, `wend share` shows who is in the team and what would be shared, and asks you to confirm. Teammates never see the absolute paths of your folders. Transcripts themselves can contain file paths, though, and Claude Code also records your CLAUDE.md files and hook output in them, so read the preview.

Sharing one session, with `wend share SESSION_ID` or `/wend:share` in Claude Code, uploads that session even when this device never confirmed its source, because you asked for exactly that one. It goes through the same scrubbing, the preview lists what was removed, and no other session is uploaded or added to sync.

## The remaining risk

Scrubbing is pattern matching. It raises the floor, but it cannot promise that no secret ever leaves.

- A secret in an unusual format, or one typed into a prompt in prose, may not match any rule.
- A transcript can hold sensitive material that is not a credential at all: customer data, internal names, proprietary code. Scrubbing does not try to remove that.
- Redaction is one way. The cloud holds the scrubbed copy, so what was redacted is not recoverable from it.

So treat the dry run as a check you read, not a guarantee you rely on. If a session should never leave your machine, do not sync it: keep it out of a source you confirm, or do not log in on that machine.

## Commands that cannot be driven by an agent

`login`, `share`, `offload`, `web`, `devices add` and `devices revoke`, the `team` commands that change membership, forking a teammate's session, a first `sync --yes`, and every step of `wend setup` past your agents only run from a terminal, so an agent that runs with pre-approved permissions cannot be talked into them. `/wend:share` in Claude Code is answered only when you type it yourself, not in `claude -p`. An agent with unrestricted shell access can still do anything you can, so this is a seat belt, not a lock.
