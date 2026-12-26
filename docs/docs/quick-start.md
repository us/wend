# Quick start

Five minutes from a fresh install to resuming an old session. It assumes `wend` is already on your PATH; if not, start at [Install](#install). The outputs below come from running wend on a small sample set of four sessions.

## 1. Check what wend can see

```bash
wend doctor
```

The first lines list the directories wend reads and where its own index will live. Once the index exists, the last three lines give the totals:

```text
sessions:     4 (claude: 4)
messages:     17
semantic:     not in this build (rebuild with --features semantic or --features azure) (0 chunk(s) embedded)
```

If your sessions are not in the default places, set `WEND_PROJECTS`, `WEND_CODEX_SESSIONS` or `WEND_OPENCODE_DB` first. See [Install](#install).

## 2. Build the index

```bash
wend index
```

This reads every session once. Later runs only re-read what changed, and the [Claude Code plugin](#claude-code-plugin) can do it for you at the start of each session.

## 3. Find a session

```bash
wend search "webhook"
```

```text
1. [claude|payments-api] Idempotent Stripe webhook handler · a1b2c3d4-1111-4aaa-8aaa-000000000001
    Idempotent Stripe [webhook] handler
```

Each hit shows the tool and project, the title, the full session id and a snippet with your words marked. More ways to narrow a search are on the [Search](#search) page.

## 4. Read it

A short prefix of the id is enough:

```bash
wend show a1b2 --head 2
```

```text
# Idempotent Stripe webhook handler  [a1b2c3d4-1111-4aaa-8aaa-000000000001]
  source: claude
  project: /work/payments-api
  6 messages
  showing first 2 of 6  (--head N / --tail N / --range A:B / --count)

[1] ## user
make the stripe webhook idempotent, a retried delivery must never charge twice

[2] ## assistant
I will store each processed event id and skip duplicates.
  → Bash({"command":"grep -rn webhook src/"})
```

This session was compacted, so resuming it does not show its first messages. `wend show a1b2 --recovered` marks them and shows where the compaction happened, and `wend recap a1b2` shows what it was for and what it left open. See [Show and resume](#show-and-resume) and [Recall and recap](#recall-and-recap).

## 5. Resume it

```bash
wend resume a1b2
```

```text
cd /work/payments-api && claude --resume a1b2c3d4-1111-4aaa-8aaa-000000000001
```

wend prints the command and leaves running it to you. For a Codex or opencode session it prints that tool's own resume command instead.

## 6. Label it for next time

```bash
wend name a1b2 "payment-webhook"
```

The alias is searchable, so `wend search payment-webhook` finds it from now on.

## Where next

- [Claude Code plugin](#claude-code-plugin): ask for sessions in plain language from inside Claude Code.
- [Why is this line here](#why): trace a committed line back to the session that wrote it.
- [wend cloud: getting started](#cloud-getting-started): sync and share sessions, if you have an invitation.
- [Troubleshooting](#troubleshooting) if something does not behave as described here.
