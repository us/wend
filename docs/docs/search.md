# Search

`wend search` finds past sessions. It looks at session titles, aliases and message text, ranks the results, and groups them by session so one long conversation shows up once.

```bash
wend search "webhook"
```

```text
1. 2h ago  [claude|payments-api] Idempotent Stripe webhook handler ·
    a1b2c3d4-1111-4aaa-8aaa-000000000001
    Idempotent Stripe [webhook] handler
```

Each result is one session: how long ago its last message was (with `--live`, the message that matched), the tool and project in brackets, the title, the full session id and a snippet with the matching words in square brackets. If nothing matches, wend says how many sessions it searched and what to try, or which of your filters to leave out:

```text
no matches for "nothingmatcheshere" in 4 sessions
Try another word for it; one word is enough.
```

## Keyword search

The default local search needs no model and no network. It uses BM25 ranking with stemming, so `streaming` finds a session titled "Stream the invoice export".

How the words of a query are combined depends on where they match:

- In message bodies, a message matching any of your terms counts, and messages holding more and rarer terms rank first.
- In titles, every term must be present.

So a longer query widens the net in message text instead of narrowing it. Quote the query so your shell passes it as one argument.

```bash
wend search "retry budget"
```

```text
1. 1d ago  [claude|services] Add a retry budget ·
    d4e5f6a7-4444-4ddd-8ddd-000000000004
    Add a [retry] [budget]
2. 2h ago  [claude|payments-api] Idempotent Stripe webhook handler ·
    a1b2c3d4-1111-4aaa-8aaa-000000000001
    make the stripe webhook idempotent, a [retried] delivery must never charge
    twice
```

## Filters

Filters combine with each other and with a query. Every filter works on the index and with `--live`; `--semantic` ignores `--role`.

| Flag | What it does |
|---|---|
| `--role user` | Only messages you typed. Use it for "where did I say X". |
| `--role assistant` | Only the model's replies. |
| `--source claude` | Only one tool: `claude`, `codex` or `opencode`. |
| `--project TEXT` | Only sessions whose project path or name contains the text. |
| `--since N` | Only sessions active in the last N days. |
| `--limit N` | Show at most N results. The default is 20. |
| `--json` | Print machine-readable JSON, for scripts and skills. |

Examples, run against the sample sessions:

```bash
wend search "retry" --role user
```

```text
1. 2h ago  [claude|payments-api] Idempotent Stripe webhook handler ·
    a1b2c3d4-1111-4aaa-8aaa-000000000001
    make the stripe webhook idempotent, a [retried] delivery must never charge
    twice
2. 1d ago  [claude|services] Add a retry budget ·
    d4e5f6a7-4444-4ddd-8ddd-000000000004
    add a [retry] budget of seven, the payment provider rate limits us
```

```bash
wend search "export" --project payments --since 30
```

```text
1. 3d ago  [claude|payments-api] Stream the invoice export ·
    c3d4e5f6-3333-4ccc-8ccc-000000000003
    Stream the invoice [export]
```

`--role user` leaves out tool results and what the program writes into your turn (reminders, skill texts, summaries, hook output, messages of other agents), with and without `--live`. Tool output is not a role of its own: without the filter, command output and file contents are searched as well.

## JSON output

With `--json` every hit becomes an object. In the example below the directory prefix of `file_path` is shortened. Fields include: `session_id`, `source`, `title`, `project`, `snippet`, `last_ts` (milliseconds since the epoch) and `file_path` (the transcript on disk).

```bash
wend search "contrast" --json
```

```text
[{"session_id":"b2c3d4e5-2222-4bbb-8bbb-000000000002","source":"claude","title":"Dark mode contrast fixes","project":"web-shop","line_no":0,"snippet":"Dark mode [contrast] fixes","rank":-0.8472978603872037,"last_ts":1794319569000,"tier":"title","score":-0.8472978603872037,"file_path":"/work/projects/-work-web-shop/b2c3d4e5-2222-4bbb-8bbb-000000000002.jsonl"}]
```

## Search without an index

```bash
wend search "invoice" --live
```

```text
1. 3d ago  [claude|payments-api] Stream the invoice export ·
    c3d4e5f6-3333-4ccc-8ccc-000000000003
    The export loads every invoice into memory. I will stream rows in pages of
    500. Bash grep -rn export src/invoices
```

`--live` skips the index and greps the raw transcripts, newest session first. It is there for a one-off look; on a large history it is slower than the index.

Every filter works in live mode too. A live search is local and keyword-only, so it cannot be combined with `--semantic`, `--cloud` or `--team`.

```bash
wend search "export" --live --project payments --since 30
```

```text
1. 3d ago  [claude|payments-api] Stream the invoice export ·
    c3d4e5f6-3333-4ccc-8ccc-000000000003
    Streaming export is in place and the header row is unchanged.
```

## Semantic search

Keyword search matches words. Semantic search also matches meaning, so "fixing a crash" can find a session where you only wrote "the app keeps dying on startup".

```bash
wend search "fixing a crash" --semantic
```

The prebuilt binaries are keyword-only. In one of those builds `--semantic` prints a warning, searches by keyword instead, and still applies every filter you gave. To get it, use a source build with one of two backends:

| Build | Backend | Where your text goes |
|---|---|---|
| default | none, keyword only | nowhere |
| `--features semantic` | a multilingual embedding model run locally | stays on your machine |
| `--features azure` | an embedding deployment in your own Azure account | your own Azure resource |

Build the vectors once, then search:

```bash
wend index --embed
wend search "fixing a crash" --semantic
```

The first `--embed` run with the local model downloads the model once. Embedding runs on a capped number of threads so it does not pin your machine, and `WEND_EMBED_THREADS` changes the cap.

### The Azure backend

It stays inert until all three variables are set:

```bash
export WEND_AZURE_ENDPOINT=https://your-resource.cognitiveservices.azure.com/
export WEND_AZURE_KEY=your-key
export WEND_AZURE_DEPLOYMENT=your-embedding-deployment
wend index --embed
```

Setting only some of them is an error, not a silent fallback, because falling back would overwrite the vectors already in your index.

### What leaves your machine with Azure

Only when you run `wend index --embed`, `wend search --semantic` or `wend recall`: your prompts, the situation you give `wend recall`, and, for each of your replies, up to the last 1,000 characters of what the agent said before it and which tools it called (recall looks those up). Never tool output. Text is scanned for secrets first (cloud keys, access tokens, API keys, JWTs, bearer tokens, private keys and URLs with credentials) and matches are replaced before the request is built.

That is pattern matching, not a guarantee. It raises the floor, but it cannot promise that nothing sensitive escapes.

## Search the cloud or a team

When you are logged in to wend cloud, `wend search` searches the cloud by default, and `--local` forces the local index. The query text and your filters are sent to the cloud server for that (after secret scrubbing; see [Privacy](#privacy)). `--team` searches what your teammates shared. See [Teams and sharing](#teams-and-sharing).

## Dump your own messages

`wend messages` prints the prompts you typed across all sessions, oldest first. Tool results, slash commands and what the program writes into your turn (reminders, skill texts, summaries, hook output, messages of other agents) are left out, and `--limit` counts only what is left. It is meant for analysing your own habits.

```bash
wend messages --source claude --limit 3
```

```text
── [claude] Dark mode contrast fixes · web-shop · b2c3d4e5-2222-4bbb-8bbb-000000000002 ──
the muted text is unreadable in dark mode
ship it

── [claude] Stream the invoice export · payments-api · c3d4e5f6-3333-4ccc-8ccc-000000000003 ──
the invoice export runs out of memory
```

Add `--tail` with `--limit` to get the most recent messages instead of the oldest, `--role assistant` for the model's side, and `--json` for scripts.
