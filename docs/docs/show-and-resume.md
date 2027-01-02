# Show and resume

Once `wend search` has given you a session id, three commands cover the rest: `show` to read it, `resume` to continue it, and `name` to label it. A fourth, `tree`, maps your projects.

A short prefix of the id is enough everywhere, as long as it is unique. A prefix that matches more than one session lists the candidates instead of guessing. An id that matches nothing is an error that points you back to `wend search`:

```text
error: no session matching 'zzzz'; run `wend search` to find one
```

## Read a session

```bash
wend show c3d4
```

```text
# Stream the invoice export  [c3d4e5f6-3333-4ccc-8ccc-000000000003]
  source: claude
  project: /work/payments-api
  4 messages

[1] ## user
why does the invoice export time out for large accounts

[2] ## assistant
The export loads every invoice into memory. I will stream rows in pages of 500.
  → Bash({"command":"grep -rn export src/invoices"})

[3] ## user
stream it, and keep the CSV header stable

[4] ## assistant
Streaming export is in place and the header row is unchanged.
```

Messages are numbered, and tool calls appear as indented arrows under the message that made them. The header tells you the tool, the project directory and the message count.

Long sessions are easier to read in slices:

| Flag | What it does |
|---|---|
| `--head N` | Only the first N messages. |
| `--tail N` | Only the last N messages. |
| `--range 10:20` | Messages 10 to 20, inclusive. `10-20` works too. |
| `--count` | Print only the number of messages. |

```bash
wend show c3d4 --tail 1
```

```text
# Stream the invoice export  [c3d4e5f6-3333-4ccc-8ccc-000000000003]
  source: claude
  project: /work/payments-api
  4 messages
  showing last 1 of 4  (--head N / --tail N / --range A:B / --count)

[4] ## assistant
Streaming export is in place and the header row is unchanged.
```

## Recover history the UI hid

When a Claude Code session is compacted, Claude goes on from a summary, and a session you resume later does not show the earlier messages. They are still in the transcript on disk. `wend show` prints them either way; `--recovered` marks them, shows where the compaction happened and includes its summary.

```bash
wend show a1b2 --recovered
```

```text
# Idempotent Stripe webhook handler  [a1b2c3d4-1111-4aaa-8aaa-000000000001]
  source: claude
  project: /work/payments-api
  7 messages
  recovered: 4 pre-compaction message(s) across 1 boundary(ies) hidden by the live UI

[1] ## user  ⟨pre-compaction · hidden by UI⟩
make the stripe webhook idempotent, a retried delivery must never charge twice

[2] ## assistant  ⟨pre-compaction · hidden by UI⟩
I will store each processed event id and skip duplicates.
  → Bash({"command":"grep -rn webhook src/"})

[3] ## user  ⟨pre-compaction · hidden by UI⟩
good, also log a warning when we skip a duplicate event

[4] ## assistant  ⟨pre-compaction · hidden by UI⟩
Added a warn log line when an event id was already processed.

[5] ─── ⟪ compaction boundary · auto · 150000→3200 tokens ⟫ ───
```

The output continues past the boundary with the summary and everything after it. `--recovered` combines with `--range`, so on a long session you can jump straight to the boundary.

## Resume a session

```bash
wend resume b2c3
```

```text
cd /work/web-shop && claude --resume b2c3d4e5-2222-4bbb-8bbb-000000000002
```

`resume` prints the command; it does not run it. That keeps it safe to call from a script or an agent, and it lets you edit the command first. The command depends on the session's tool:

- Claude Code sessions print `claude --resume SESSION_ID`.
- Codex sessions print `codex resume SESSION_ID`.
- opencode sessions print `opencode run --session SESSION_ID`.

Each one starts with a `cd` into the directory the session ran in. If that directory no longer exists, a Claude Code session gets the command without the `cd`, because Claude Code can open it from any directory. Run it where you want to go on:

```text
/work/web-shop no longer exists; run this in the folder you want to go on in
claude --resume b2c3d4e5-2222-4bbb-8bbb-000000000002
```

This works in an interactive terminal, not with `claude -p`. For Codex and opencode, wend keeps the `cd` and prints a warning above the command.

Claude Code deletes old transcripts. Such a session cannot be reopened, but wend still has its text if it read the session before. `wend resume` then says so, prints no command and ends with exit code 1. While you are logged in to wend cloud, `wend show` and `wend resume` look for a copy there first and answer from this machine when the cloud has none; `--local` asks only this machine:

```text
error: the transcript of this session is no longer on disk, so Claude Code cannot reopen it
wend still has its text: wend show b2c3d4e5
```

A running session cannot resume another one, so when an agent asks wend for a resume command it hands the command to you rather than running it.

For sessions held in wend cloud, `resume` can download the session first and take a `--cwd` for the local checkout. See [Teams and sharing](#teams-and-sharing).

## Label a session

```bash
wend name c3d4 "invoice-export"
```

```text
named c3d4e5f6 → "invoice-export"
```

The alias is searchable and shows up as the title:

```bash
wend search invoice-export
```

```text
1. 3d ago  [claude|payments-api] invoice-export ·
    c3d4e5f6-3333-4ccc-8ccc-000000000003
    [invoice-export]
```

## See your projects

```bash
wend tree payments
```

```text
/work/payments-api  (2 session(s))
  ├─ a1b2c3d4  Idempotent Stripe webhook handler  · 6 msgs
  ├─ c3d4e5f6  invoice-export  · 4 msgs
```

`wend tree` groups sessions by project directory, with the newest session in each project first. Without an argument it lists every project; the optional argument is a project name or a part of its path. The second session shows the alias from the previous step. Worktree and subagent structure shows up here too.
