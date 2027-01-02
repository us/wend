# wend

Search and resume your past coding agent sessions: Claude Code, Codex and
opencode, from the terminal or from inside Claude Code. One binary, MIT.

```bash
curl -fsSL https://wend.usxperiments.com/install.sh | sh
wend                          # your newest sessions
wend search webhook retry     # find one by what was said
```

- **Find** a session by what was said in it: `wend search "webhook retry"`
- **Read what compaction hid**: `wend show <id> --recovered`
- **Resume** it in the tool it came from: `wend resume <id>` prints the
  `claude --resume`, `codex resume` or `opencode run --session` command with
  the right `cd` first
- **Ask why a line exists**: `wend why src/retry.rs:1` names the Claude Code
  session that wrote it and the message that asked for it

wend reads `~/.claude/projects`, `~/.codex/sessions` and opencode's database and
writes its own index to `~/.local/share/wend/index.db` (`0600`). It leaves your
transcripts alone: the only command that deletes one is `wend offload`, after
wend cloud holds a copy with a proven backup, which it does not report yet, so
it deletes nothing today. Without a login, keyword search stays on your machine.
`wend update`, the optional semantic builds and the wend cloud commands use the
network; [Privacy](https://usxperiments.com/wend/privacy/) lists every case.

Documentation: [usxperiments.com/wend](https://usxperiments.com/wend/)

## Install

macOS and Linux:

```bash
curl -fsSL https://wend.usxperiments.com/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://wend.usxperiments.com/install.ps1 | iex
```

It installs the newest release for your user, checks its checksum and never asks
for sudo. There is nothing to set up after it: wend reads new sessions by itself
when you search. [Install](https://usxperiments.com/wend/install/) covers pinning
a version, another folder, manual download and removal.

From source, with a stable Rust toolchain:

```bash
cargo install --git https://github.com/us/wend wend-cli
```

## Semantic search

`wend search --semantic` fuses keyword (BM25) with vector similarity over your
own prompts. Two opt-in backends; the default build has neither.

```bash
cargo install --git https://github.com/us/wend wend-cli --features semantic
wend index --embed                     # downloads the model once, embeds your prompts
```

| build | backend | where your text goes |
|---|---|---|
| *(default)* | none, keyword only | nowhere |
| `--features semantic` | `multilingual-e5-small` via ONNX | stays on your machine |
| `--features azure` | Azure OpenAI `text-embedding-3-large` | your own Azure resource |

Measured on one real corpus (757 sessions, 20k chunks) with 34 natural-language
Turkish queries written to share no wording with the message they target: the
realistic case where you remember the topic, not the words. Two different
things were measured, and they are not interchangeable:

**Backend comparison** (rank 500 candidate messages, identical harness):

| backend | MRR@10 |
|---|---:|
| Azure `text-embedding-3-large` @1024 | 0.771 |
| local `multilingual-e5-small` @384 | 0.381 |
| keyword, every term required (old AND behaviour) | 0.000 |

**End to end** (`wend search --semantic` against the whole index, does the exact
session you meant come back): top-1 24%, top-5 50%, top-10 56%, MRR 0.350. The
end-to-end number is lower because picking one session out of 757 is much harder
than picking one message out of 500, and because many sessions are genuinely about
the same topic.

**Plain keyword search** needs no model and no network. It matches message bodies
on any query term and lets BM25 rank messages holding more, and rarer, terms
first; titles still need every term. Re-run on the same queries (31 of the 34
whose targets could be located again) against a larger 5,226-session index:
top-1 19%, top-5 26%, top-10 45%, MRR 0.246, 146 ms median per `wend search`
call (measured before a search also looked for new sessions). Before that change
it required every term in one message and scored 0.000.

Your numbers will differ. The backend comparison is described in
[`plans/azure-embeddings.md`](plans/azure-embeddings.md); its queries and
script are not in this repository.

The Azure backend is inert until all three variables are set:

```bash
export WEND_AZURE_ENDPOINT=https://<your-account>.cognitiveservices.azure.com/
export WEND_AZURE_KEY=<key>
export WEND_AZURE_DEPLOYMENT=<your-embedding-deployment>
wend index --embed
```

Setting only some of them is an error rather than a silent fallback, because
falling back would overwrite every Azure vector in your index.

**What leaves your machine.** Only when you run `wend index --embed`,
`wend search --semantic` or `wend recall`: your prompts, the situation you give
`wend recall`, and, for each of your replies, up to the last 1,000 characters of
what the agent said before it and which tools it called. Never tool output. Text is scanned for secrets first (AWS keys, GitHub /
GitLab / npm / Slack / Google / SendGrid tokens, `sk-`-style API keys, JWTs,
bearer tokens, `*_TOKEN`/`*_SECRET`/`*_API_KEY` assignments, private-key blocks
(including fragments split across chunks), and URIs with inline credentials),
and those are replaced before the request is built.

That is pattern matching, not a guarantee: it raises the floor, it cannot
promise nothing sensitive ever escapes. On the corpus it was developed against
it caught 29 of 29 detectable secrets while altering 0.3% of ordinary prompts,
but your history is not that history. Cost is roughly $0.13 per million tokens;
a 20k-chunk history is about $0.90 once and ~18 minutes, then pennies
incrementally.

## Use

```bash
wend search "rust sqlite fts"           # keyword (any term, BM25-ranked, stemmed, session-grouped)
wend search "fixing a crash" --semantic # meaning-based (hybrid keyword+vector); needs --features semantic build
wend search "auth bug" --json           # machine-readable (for scripts/skills)
wend search "auth" --source codex       # only one source: claude | codex | opencode
wend search "auth" --role user          # only what you typed (or --role assistant)
wend messages --limit 50 --tail         # your last 50 typed prompts, oldest-first
wend messages --source opencode --role assistant --limit 5 --json
wend show <id>                          # read a transcript (numbered messages, total shown)
wend show <id> --count                  # just how many messages
wend show <id> --range 10:20            # messages 10 to 20 (also --head N / --tail N)
wend show <id> --recovered              # surface pre-compaction history the UI hid
wend resume <id>                        # prints the cd + resume command for that source
wend name <id> "payment-spike"          # alias a session so you can find it later
wend tree [project]                     # worktree/session topology
```
Commands that change what you share (`share`, `team create|add|accept|remove|delete`,
`offload`, `login`, forking a teammate's session with `resume`, and `sync --yes`
when it would add a source never uploaded before) only run from a terminal, so an
agent cannot be talked into them. This protects agents that run with
pre-approved permissions, like wend's own skills; an agent given unrestricted
shell access can do anything you can. To script them, set
`WEND_ALLOW_NONINTERACTIVE=1` for that one command.

Short session-id prefixes work everywhere (`wend show f8bd399d`); ambiguous
prefixes list the candidates. Results are tagged by source
(`[claude|…]`, `[codex|…]`, `[opencode|…]`).

## Share sessions with a team (wend cloud)

```bash
wend team create core && wend team add core alice@acme.io   # alice runs `wend team accept`
wend share                      # inside a repository: its sessions, past and future
wend share --folder             # in a project folder: every session started in it or below
wend share 7242d5ee             # one session and nothing else; prints a link for the team
wend search --team "why redis"  # search what teammates shared
wend team ls                    # members, shares, and what is not covered
wend unshare                    # every share of yours covering this folder, after a confirmation
```
`wend share` matches sessions by the repository (root commit and remotes), so
every checkout of it is covered. Many sessions start in a project folder that
is not a git repository; `wend share --folder` covers those: every session
started in the current folder or below it, on this machine only (a folder
share is bound to the machine that made it, and survives logout and login).
It refuses folders too broad to mean one project: `/`, your home folder or
anything above it, and volume or drive roots. Both show who is in the team
and what would be shared before asking. Sessions synced before this version
get their folder on the next `wend sync`; teammates never see your folders'
absolute paths, though transcripts themselves carry file paths.

## Why is this line here?

```bash
wend why src/store/mod.rs:212           # the session that wrote that committed line
wend why src/store/mod.rs:212 --json    # the same, machine-readable (for the skill)
wend why src/store/mod.rs:212 --local   # only this machine's index
wend why src/store/mod.rs:212 --team core   # only that team's shared sessions
```
Run it inside the repository. `git blame` finds the commit, and wend hashes
the lines that commit added around the target (at most 200). Sent are those
64-bit hashes, hashes of the file's path inside the repository and of the
checkout's folder, the commit time, and the repository's fingerprint as sync
already uploads it (root commit and every remote, local mirror paths
included), so a teammate's session of the same repository counts; never code
or file names. A session whose folder was reached through a symlink (macOS
`/tmp` is `/private/tmp`) is matched by the fingerprint only. They are matched against the edits Claude Code made
(`Edit` and `Write` calls): in the local index, in your wend cloud and in
every team you are in, when you are logged in. The answer is the session that
wrote the line, the message that asked for it and what the agent said just
before, or "no session you can see in wend wrote this line" with blame's
author and date. Lines that look like secrets are never hashed; when the
target line is one of them, `wend why` sends nothing and says so. When no edit
is confirmed, a shell command in a local session that holds the line is shown as
"likely written by a command", never as confirmed. Codex and
opencode edits are not traced yet.

The **`wend-why`** skill answers "why is this like this / why did we choose X"
with `wend why` and `wend search`, citing each session. Codex and opencode read
the same file as a native skill; `wend setup` puts it in `~/.agents/skills`.

## Use it from inside Claude Code (plugin)

The installer offers it, and `wend setup` adds or updates it, here and on the
machines you pick from your SSH config. By hand:

```bash
claude plugin marketplace add us/wend
claude plugin install wend@wend
```
This adds:
- a **`find`** skill that auto-fires on natural language ("where was that chat
  about X?", "recover the compacted history") and calls `wend`,
- a **`wend-why`** skill for "why is this like this" questions (see above),
- a **`/wend:search`** command,
- a **`/wend:share`** command that shares the session you are in with your team:
  a preview first, then `/wend:share yes` prints a link only the team can open,
- a **SessionStart hook** that reads new sessions in the background,
- a **SessionEnd hook** that syncs to wend cloud, only when you are logged in.

(The plugin calls the `wend` binary, so install it on your PATH first.)

## Not there yet

- `wend export` is not implemented; read a session with `wend show <id>`.
- `wend why` traces edits made by Claude Code; Codex and opencode edits are not
  traced.
- Prebuilt binaries search by keyword. Semantic search and `wend recall` need a
  source build with `--features semantic` or `--features azure`.

## License

MIT
