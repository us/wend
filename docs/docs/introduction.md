# Introduction

wend is a command-line tool that finds, reads and resumes your past coding-agent sessions. It indexes the sessions already sitting on your machine from Claude Code, Codex and opencode, so you can answer questions like "where did I work out that retry logic?" without scrolling through terminal tabs.

You run many agent sessions across many directories. After a few weeks the one you need is gone from view, the live UI hides everything before a compaction, and the resume command depends on which tool and which folder the session ran in. wend fixes those three problems.

## A first minute

```bash
curl -fsSL https://wend.usxperiments.com/install.sh | sh
wend
```

`wend` alone lists your newest sessions. The outputs on these pages come from a small sample set of four sessions.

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

Then find one by what was said in it. Quotes are optional.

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

Each hit shows how long ago the session was, the tool and project in brackets, the session title, the full session id, and a snippet with the matching words marked. A short id prefix such as `a1b2` is enough in every other command.

## What it does

- **Find** a past session by keyword: `wend search stripe webhook`.
- **Read** it with numbered messages, or only a slice: `wend show a1b2 --range 2:3`.
- **Recover** the history a compaction hid: `wend show a1b2 --recovered`.
- **Resume** it: `wend resume a1b2` prints the exact command for that session's tool, with the `cd` first when that directory still exists.
- **Label** a session so you can find it again: `wend name a1b2 "payment-webhook"`.
- **Map** your projects and their sessions: `wend tree`.
- **Trace** a committed line back to the session that wrote it: `wend why src/retry.rs:12`.

## What stays on your machine

wend only reads your transcripts. What it writes is its own index file, created with owner-only permissions, and your aliases. Without a login, the only network use is `wend update`, plus the model download and Azure calls of the opt-in semantic builds.

Two things are opt-in and described on their own pages: meaning-based search, which needs a different build ([Search](#search)), and wend cloud, a closed beta for syncing and sharing sessions with a team ([getting started](#cloud-getting-started)). Every case where data leaves your machine is listed in [Privacy](#privacy).

## Where to go next

- [Install](#install) for Windows, a manual download or a build from source.
- [Quick start](#quick-start) to find, read and reopen a session.
- [Search](#search) for the filters that narrow a result list.
- [Claude Code plugin](#claude-code-plugin) to use all of this from inside a Claude Code session.
- [Commands](#commands) for every subcommand and flag.
