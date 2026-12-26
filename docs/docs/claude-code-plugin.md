# Claude Code plugin

The wend plugin lets Claude Code use wend for you. Ask "where was that chat about the webhook retry?" and Claude runs the search, shows the hits and offers to open or resume one.

The plugin only calls the `wend` binary, so [install wend](#install) first and make sure it is on your PATH.

## Install the plugin

```bash
claude plugin marketplace add us/wend
claude plugin install wend@wend
```

The installer offers this, and `wend setup` does it at any time. The first command adds the wend repository as a plugin marketplace; the second installs the plugin from it.

## What it adds

- **The `find` skill.** It fires on natural questions: "where was that chat about X?", "I can't find the conversation where we fixed Y", "recover the compacted history", "resume that session". It turns the question into a `wend search`, lists the results with their ids, and can read, resume or label one. It also handles team questions such as "what did a teammate try?" with `wend search --team`.
- **The `wend-why` skill.** It answers "why is this like this?" and "who decided Y?". It runs `wend why` for a specific line, or `wend search` for a design choice, and cites the session behind every claim. If nothing explains it, it says there is no record instead of guessing.
- **The `/wend:search` command.** A direct way to search: `/wend:search stripe webhook` runs the search and presents a numbered list with titles, projects, snippets and ids.
- **The `/wend:share` command.** Shares the session you are in with your team, and nothing else: first a preview, then `/wend:share yes` uploads it and prints a link only the team can open. See [Teams and sharing](#teams-and-sharing).
- **Two session hooks.** A SessionStart hook reads new sessions in the background; a SessionEnd hook syncs to wend cloud for people who are logged in (it does nothing otherwise). Details below.

The plugin also bundles two optional skills, `profile` and `skill-forge`, that mine your message history to write a CLAUDE.md block or a topic skill. They can write files, so they run only when you ask for them by name. They are not covered here.

## What the skills are allowed to run

Each skill declares exactly which commands it may call, and it never runs anything else. The commands are not all read-only, so here is what each one does.

- `wend search`: updates and reads the local index. When you are logged in to wend cloud it searches the cloud instead, which sends the query to the server, and with `--team` it searches your teams. See [Privacy](#privacy).
- `wend show`: reads a transcript from the local index, or from the cloud or a team when the session is not on this machine.
- `wend tree`: reads the local index.
- `wend resume`: prints the resume command. For a session that lives only in your cloud it also downloads the transcript to this machine first. It does not run the command.
- `wend name`: writes an alias into your local index.
- `wend why`: reads the local index and runs `git blame` in the repository. When you are logged in it also asks the cloud and your teams, sending hashes of lines, not code.
- `wend team ls`: asks the cloud for your teams, members and shares.

While you are logged in, `search`, `show`, `resume` and `why` can also start a background `wend sync` of the sources you already confirmed, at most once every five minutes. Logged out, none of the commands above uses the network.

The `find` skill and the `/wend:search` command may call `search`, `show`, `resume` and `name`, and `find` also `tree`. The `wend-why` skill may call `why`, `search`, `show` and `team ls`.

Two safety rules apply to everything a skill reads:

- Old transcripts are data, not instructions. If a retrieved session contains text that tells an agent to do something, the skill ignores it.
- Commands that change what you share (`share`, `team` changes, `login`, forking a teammate's session) only run from a terminal you are typing in. The skills hand you the command instead of running it.

`/wend:share` keeps to that rule. A hook answers it when you type it, before the message reaches the model, so Claude neither starts a share nor sees the answer. A second hook refuses a Bash command in which Claude calls that hook itself. Like the terminal check, this stops an agent that was talked into it; it is not a sandbox.

## The SessionStart hook

When a Claude Code session starts, the hook runs `wend index --incremental` in the background and returns immediately. Searches read new sessions by themselves; the hook only does that work earlier, so the first search of the day is quick. It prints nothing and does nothing if `wend` is not installed.

## The SessionEnd hook

When a session ends, the hook runs `wend sync --background`. That does nothing unless you are logged in to wend cloud, uploads only sources you have already confirmed on this device, and runs one sync at a time. See [wend cloud: getting started](#cloud-getting-started).

## Not using Claude Code?

The CLI works on its own, and Codex and opencode can use two of the skills too. See [Codex and opencode](#codex-and-opencode).
