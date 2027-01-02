# Why is this line here

Code review often ends in "why is it like this?" The commit message rarely says. `wend why` answers from the agent session that actually wrote the line: what you asked for, and what the agent said just before it made the edit.

Run it inside the repository, with a file path relative to where you are and a line number:

```bash
wend why retry.rs:1
```

```text
written in session d4e5f6a7-4444-4ddd-8ddd-000000000004 (you, 2026-11-01)  [claude|services] Add a retry budget
  asked: add a retry budget of seven, the payment provider rate limits us
  agent, before the edit: Seven retries with a 250 ms backoff keeps us under the provider limit.
  edited: /work/services/billing/retry.rs
  read it: wend show d4e5f6a7-4444-4ddd-8ddd-000000000004
git blame: Ada, 2026-11-01 (commit 03921f5067)
```

The directory prefix in the `edited:` line is shortened here, since it depends on where the sample repository was. The answer has four parts: the session that wrote the line, the message that asked for it, what the agent said before the edit, and the plain `git blame` author and commit as a cross-check.

When that message was only a short go-ahead, or was typed while the agent was already working, an `earlier:` line above it shows the request before it.

## How it works

`git blame` finds the commit that last touched the line. When that commit only moved or indented it, wend goes on to the commit that wrote it. wend then takes the lines that commit added around your target, at most 200, and compares them with the edits Claude Code made in your sessions (the `Edit` and `Write` tool calls). A session counts as the writer only when it wrote the same lines in this repository before the commit.

A line typed or pasted again is not the session's: when the same line already stood elsewhere in the file and nothing else in the commit points to a session, wend lists candidates and confirms none.

## Lines a shell command wrote

Agents also write files with a shell command: a heredoc into the file, a Python script that replaces text, `sed -i`. When no edit is confirmed, `wend why` looks for the line in the text of the commands your sessions and their subagents ran, and says so with care:

```text
likely written by a command in session d4e5f6a7-4444-4ddd-8ddd-000000000004 (you, 2026-11-01)  [claude|services] Add a retry budget
```

The command must write to a file, name this one, hold your line and one more line of the same commit, have ended without an error, and have run before the commit and not in another repository. wend reads the command's text, it does not see what the command did, so this is never a confirmed answer. Two cases are weaker still:

- The commit added only that one line: then the line alone has to do.
- The folder the command ran in is gone and its session did not work in this repository either, so wend cannot tell which repository it was. The answer then adds "maybe in another repository".

An edit of this file in this repository that holds the line and came before the commit is always listed first. A command that wrote the file and then failed, for example because a test after it failed, is not counted.

With `--json` such a hit has `"likely": true` (the field is absent otherwise) and `"confirmed": false`, and its `file` is the name the command used. The commands are searched on your machine only; the cloud and teams are not asked for them.

## Lines a subagent wrote

Subagents write their own transcripts, which are not in the index. `wend why` reads them when you ask, and parses only those where an edit of that file holds your line, at most 50, the nearest to the commit, and as many where a shell command does. The line's text is used for this on your machine only.

The answer names the session that started the subagent, since that is the one you can open:

```text
written by a subagent of session d4e5f6a7-4444-4ddd-8ddd-000000000004 (you, 2026-11-01)  [claude|services] Add a retry budget
```

`asked:` is then what you had last typed in that session when the subagent started, and the `before the edit` text is the subagent's own. With `--json` the hit has a `subagent` object: its `id`, transcript `file` and `task`. If the session itself is not in the index, the subagent's transcript path is shown instead of a `wend show` command.

How far back this reaches: as far as the transcripts on your disk. Claude Code deletes them after 30 days by default (its `cleanupPeriodDays` setting). Your main sessions stay in wend's index after that, subagent transcripts do not, unless you ran `wend index --include-subagents` while they were still there. Compressed (`.jsonl.gz`) subagent files are not read.

Subagent sessions that you or a teammate uploaded to wend cloud are shown under their own `agent-` id.

If no session explains the line, wend says so, and still shows blame's author and date:

```text
no session you can see in wend wrote this line
```

Edits made by Codex and opencode are not traced yet, so lines they wrote come back as no record.

## Where it looks

| Flag | What it does |
|---|---|
| (none) | Your local index, plus your wend cloud and every team you are in, when you are logged in. |
| `--local` | Only this machine's index, even when logged in. |
| `--team NAME` | Only that team's shared sessions. |
| `--json` | Machine-readable output, used by the `wend-why` skill. |

`wend why` fails with a clear error if the file does not exist or the line is outside the file, because there is nothing for blame to look at.

## What leaves your machine

With the default local lookup, nothing. When you are logged in, the question is also asked of the cloud and your teams. What is sent is a set of 64-bit hashes of the lines around the target, hashes of the file's path inside the repository and of your checkout's folder, the commit time, and the repository's fingerprint (its root commit and remotes, the same fingerprint `wend sync` uploads). Never code, never file names.

Lines that look like secrets are never hashed. When the target line is one of them, `wend why` sends nothing and tells you so.

## Use it from an agent

The `wend-why` skill runs `wend why` and `wend search` for you when you ask an agent "why did we choose X?", and cites each session it used. See [Claude Code plugin](#claude-code-plugin) and [Codex and opencode](#codex-and-opencode).
