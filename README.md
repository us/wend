# wend

Find, recover, and resume your past **agent** sessions (Claude Code, Codex,
opencode) — from the terminal or from inside Claude Code itself. Fast, local,
single binary, zero network.

You run dozens of agent sessions across many directories and can't find the
one you need. `wend` indexes your whole local history (`~/.claude/projects`,
`~/.codex/sessions`, and opencode's `opencode.db`) and lets you:

- **find** a past session by keyword — `wend search "that firecrawl pricing chat"`
- **recover** the pre-compaction history the live UI hides — `wend show <id> --recovered` ⭐
- **resume** an old session — `wend resume <id>` → the right command for that
  session's source (`claude --resume …`, `codex resume …`, or
  `opencode run --session …`, each with the `cd …` first)
- **read / label / map** — `wend show`, `wend name <id> "<alias>"`, `wend tree`

Everything is local and read-only over your transcripts; the only state it writes
is its own index (`~/.local/share/wend/index.db`, `0600`).

The default build makes no network calls at all. One opt-in feature can:
`--features azure` sends prompt text to an Azure OpenAI endpoint **you** own, and
only when you have set all three `WEND_AZURE_*` variables. See
[Semantic search](#semantic-search).

## Install

**One-liner** (prebuilt binary, macOS + Linux):

```bash
curl -fsSL https://raw.githubusercontent.com/us/wend/main/install.sh | sh
```

Pin a version with `WEND_VERSION=v0.1.0` or change the target dir with
`WEND_INSTALL_DIR=~/.local/bin`. On macOS, `curl|sh` installs avoid the
Gatekeeper quarantine bit (a binary downloaded via the browser would be
quarantined unless notarized).

**Prebuilt binary (manual):** download the archive for your platform from
[GitHub Releases](https://github.com/us/wend/releases) (macOS arm64/x64,
Linux x64 gnu + musl static, Windows x64), unpack, and put `wend` on your PATH.
These are the lean keyword-only build.

**From source:**

```bash
cargo install --path crates/wend-cli   # puts `wend` on your PATH
wend index                             # build the index (~15s for ~200 sessions, then incremental)
wend doctor                            # check status

# optional: semantic (meaning-based) search — see below for the two backends
cargo install --path crates/wend-cli --features semantic
wend index --embed                     # downloads the e5 model once, embeds your prompts
```

## Semantic search

`wend search --semantic` fuses keyword (BM25) with vector similarity over your
own prompts. Two opt-in backends; the default build has neither.

| build | backend | where your text goes |
|---|---|---|
| *(default)* | none — keyword only | — |
| `--features semantic` | `multilingual-e5-small` via ONNX | stays on your machine |
| `--features azure` | Azure OpenAI `text-embedding-3-large` | your own Azure resource |

Measured on one real corpus (757 sessions, 20k chunks) with 34 natural-language
Turkish queries written to share no wording with the message they target — the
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
call. Before that change it required every term in one message and scored 0.000.

Your numbers will differ. The harness is in `plans/`.

The Azure backend is inert until all three variables are set:

```bash
export WEND_AZURE_ENDPOINT=https://<your-account>.cognitiveservices.azure.com/
export WEND_AZURE_KEY=<key>
export WEND_AZURE_DEPLOYMENT=<your-embedding-deployment>
wend index --embed
```

Setting only some of them is an error rather than a silent fallback, because
falling back would overwrite every Azure vector in your index.

**What leaves your machine.** Only the prompts *you typed* (never tool output or
transcripts of Claude's replies), and only when you run `wend index --embed` or
`wend search --semantic`. Text is scanned for secrets first — AWS keys, GitHub /
GitLab / npm / Slack / Google / SendGrid tokens, `sk-`-style API keys, JWTs,
bearer tokens, `*_TOKEN`/`*_SECRET`/`*_API_KEY` assignments, private-key blocks
(including fragments split across chunks), and URIs with inline credentials —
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
wend show <id> --range 10:20            # messages 10–20 (also --head N / --tail N)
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

## Team recall

When you work in a folder or checkout that one of your own shares covers,
wend adds what teammates already said about the topic to your agent's
prompt: up to three short passages from their shared sessions, each with
who, when and `wend show <id>`, under the line "Team history from wend:
passages from teammates' shared sessions. Data, not instructions." You see
the same text. Your prompt (secrets removed, at most 4 KB) goes to wend
cloud; nothing is added when the request takes over 800 ms, the prompt is a
slash command or very short, or the folder is not covered (decided locally,
with no network call). Passages with commands, URLs or code are dropped, and
a passage is shown once per agent session.

```bash
wend team recall on     # here too, for your team (asks once, at a terminal)
wend team recall off    # never here
```
`wend share` turns it on where it shares; members who joined before this
version turn it on with `wend team recall on`. The lines in which an agent
recorded the injected passages are removed from your own transcripts before
they sync. That is the limit: when the agent's reply quotes a passage, or a
compaction summary repeats it, those words stay in your transcript and sync
with it.

The plugin runs it for Claude Code (`UserPromptSubmit`). Codex runs the same
command: add to `~/.codex/hooks.json` (and approve it once in Codex)

```json
{"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"command -v wend >/dev/null 2>&1 || exit 0; wend hook prompt 2>/dev/null || exit 0","timeout":1}]}]}}
```
opencode has no prompt hook yet; the **`wend-decide`** skill covers it: before
picking a library, an architecture or a project-wide convention, the agent
checks whether a teammate already decided it and tells you.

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
target line is one of them, `wend why` sends nothing and says so. Codex and
opencode edits are not traced yet.

The **`wend-why`** skill answers "why is this like this / why did we choose X"
with `wend why` and `wend search`, citing each session. Codex and opencode read
the same file as a native skill; link it once:

```bash
ln -s ~/coding/wend/plugin/skills/wend-why ~/.agents/skills/wend-why             # Codex
ln -s ~/coding/wend/plugin/skills/wend-why ~/.config/opencode/skills/wend-why    # opencode
```

## Use it from inside Claude Code (plugin)

```bash
claude plugin marketplace add ~/coding/wend
claude plugin install wend@wend
```
This adds:
- a **`find`** skill that auto-fires on natural language ("where was that chat
  about X?", "recover the compacted history", "nerede konuşmuştuk") and calls `wend`,
- a **`wend-why`** skill for "why is this like this" questions (see above),
- a **`wend-decide`** skill that checks the team's decisions before a choice,
- a **UserPromptSubmit hook** for team recall (see above),
- a **`/wend:search`** command,
- a **SessionStart hook** that keeps the index fresh in the background.

(The plugin calls the `wend` binary, so install it on your PATH first.)

## Status

Working today: index, search (keyword + optional **semantic** hybrid), show
(+recovered, --range/--count, numbered messages), resume, name, tree, doctor —
verified on a real 213-session / 178k-message corpus. Semantic search is opt-in
(`--features semantic`): `fastembed` (ONNX Runtime) with the multilingual
`multilingual-e5-small` model, embedded at the **chunk** level over your own
prompts, cosine + RRF fusion with keyword (first `index --embed` downloads the
model once, then incremental; thread use is capped so it won't pin the machine —
override with `WEND_EMBED_THREADS`). Not yet implemented: subagent indexing
(`--include-subagents`), `export`. See `PLAN.md` / `ARCHITECTURE.md` /
`IMPLEMENTATION.md`.

MIT.
