# Quick start

From nothing to an old session, open again. The outputs come from a small sample set of four sessions.

## 1. Install

```bash
curl -fsSL https://wend.usxperiments.com/install.sh | sh
```

On Windows, use the PowerShell line on the [Install](#install) page.

## 2. See your sessions

```bash
wend
```

```text
4 sessions on this machine (Claude Code 4)

a1b2c3d4  2h ago     Idempotent Stripe webhook handler · payments-api
d4e5f6a7  1d ago     Add a retry budget · services
c3d4e5f6  3d ago     Stream the invoice export · payments-api
b2c3d4e5  6d ago     Dark mode contrast fixes · web-shop

Find one by what was said  wend search "words you remember"
Read one                   wend show a1b2c3d4
Reopen one                 wend resume a1b2c3d4
Every command              wend --help
```

There is nothing to build first. The first run reads your whole history; later runs read only what changed.

## 3. Find one

```bash
wend search webhook retry
```

```text
1. 2h ago  [claude|payments-api] Idempotent Stripe webhook handler ·
    a1b2c3d4-1111-4aaa-8aaa-000000000001
    make the stripe [webhook] idempotent, a [retried] delivery must never charge
    twice
2. 1d ago  [claude|services] Add a retry budget ·
    d4e5f6a7-4444-4ddd-8ddd-000000000004
    Seven [retries] with a 250 ms backoff keeps us under the provider…
```

Each hit shows how long ago the session was, the tool and project, the title, the full session id and a snippet with your words marked. More ways to narrow a search are on the [Search](#search) page.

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

## 5. Reopen it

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
- [Troubleshooting](#troubleshooting) if `wend` shows no sessions, or something behaves differently than here.
