# Recall and recap

Two commands answer "what was this about?" without you re-reading a transcript.

## Recap: what a session was for

```bash
wend recap a1b2
```

```text
opened with:
  make the stripe webhook idempotent, a retried delivery must never charge twice

── Primary Request and Intent ──
Make the Stripe webhook handler idempotent so a retried delivery never charges twice.

── Pending Tasks ──
- Add a cleanup job for old processed_events rows
   - Document the retry window in the README

── Current Work ──
Writing the migration for processed_events.

(from 1 compaction summary(ies) Claude Code already wrote)
```

`recap` does not summarize anything itself. When Claude Code compacts a session it writes a summary that records the original request and the tasks still open; `recap` reads that summary and shows the useful parts. By default you get the original request, the pending work and the current work.

A session that was never compacted has no such summary, and wend will not make one up. You get the opening message and a plain statement of that:

```text
opened with:
  the invoice export runs out of memory

this session was never compacted, so there is no summary of it; read it with: wend show c3d4e5f6
```

| Flag | What it does |
|---|---|
| `--full` | Show every section of the summary: key concepts, files, errors and fixes, all user messages, and the next step. |
| `--json` | Machine-readable output, with a `sections` list of heading and body pairs. |

## Recall: what did I say last time?

```bash
wend recall "the agent wants to skip the failing tests and ship"
```

`recall` takes a description of what an agent just did or proposed and returns what you actually said the last times you faced something similar. The answers are your own words, verbatim, each with its project and session id so you can open the source.

Each precedent prints as three lines: a relevance score and a score for how distinctive the reaction was, followed by the project and session, what the agent had just done (`then:`), and your reaction (`said:`). The strongest precedent is printed last.

Two things to know:

- It shows evidence, not authority. Precedents are the standards you applied before; they never stand in for your approval and they do not predict what you would say now.
- It can decline. When nothing in your history is close enough, it says there is no confident precedent instead of padding the list with weak matches. `--json` reports this as `"abstained": true`.

`recall` needs a build with semantic search, because it matches situations by meaning. In the prebuilt binary it stops with:

```text
error: recall needs a build with --features semantic (or azure)
```

See [Search](#search) for the build options. Use `--limit N` to change how many precedents come back (the default is 8) and `--json` for scripts.
