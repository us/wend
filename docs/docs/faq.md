# FAQ

## Does wend change my sessions?

No. It reads your transcripts and writes its own index, your aliases (`wend name`), and, once you use the cloud, a few small state files next to your credentials file. The index file is created with owner-only permissions. The commands that can change files are the cloud ones: `wend offload` deletes local transcripts after the cloud holds a verified copy, and only when you ask it to. Run it with `--dry-run` first. See [Offload](#offload).

## Does wend send my data anywhere?

The full list is on the [Privacy](#privacy) page. In short, without a login and without an opt-in build, the only network use is `wend update`, which asks GitHub releases for the newest version. Beyond that:

- A local semantic build downloads its embedding model once. Your text stays on your machine.
- `wend index --embed` and `wend search --semantic` send text to an Azure endpoint you own, and only when you built with the `azure` feature and set all three Azure variables.
- Once you log in to wend cloud, `search`, `show`, `resume` and `why` go to the cloud by default (`--local` stays on your machine), a search sends its query to the server, and these commands start a background sync of the sources you confirmed. The cloud commands (`login`, `sync`, `share` and the rest) talk to the server you logged in to.

## wend says the index is not built

Run `wend index` once. If you only want a quick answer, `wend search "query" --live` works without an index.

## Search finds nothing, but I know the session exists

- Check which tool it came from and whether wend reads that location: `wend doctor` lists the directories. If your sessions live elsewhere, set `WEND_PROJECTS`, `WEND_CODEX_SESSIONS` or `WEND_OPENCODE_DB`.
- Run `wend index` again, since new sessions are only found after indexing. The SessionStart hook of the [Claude Code plugin](#claude-code-plugin) does this for you.
- Try fewer words. Titles need every query term, while message text needs only some.
- Try a stem: `stream` finds `streaming`.
- Use `--live` to rule out a stale index.

## `wend resume` printed a command but nothing happened

That is by design. `wend resume` only prints the command, so run it yourself. A running agent session cannot resume another session, which is also why the skills hand the command back to you. If the directory in the `cd` no longer exists, resume from another directory manually.

## What is the difference between `--recovered` and `recap`?

`wend show ID --recovered` rebuilds the messages that a compaction hid, so you can read the original conversation. `wend recap ID` is the short version: it reads the summary Claude Code wrote at the compaction and shows the original request and what was left to do.

## Why does `wend recall` say there is no confident precedent?

It would rather say nothing than offer a weak match. Recall compares the situation you describe with situations in your own history, and when none is close enough it declines. It also needs a build with semantic search.

## Does wend work on Windows?

There is a prebuilt Windows binary on the releases page. The one-line installer is for macOS and Linux; on Windows, download the archive and put `wend.exe` on your PATH.

## Which agents are supported?

Claude Code, Codex and opencode, in the same index. `wend why` traces edits made by Claude Code only for now. See [Codex and opencode](#codex-and-opencode).

## Why do some commands refuse to run from a script?

Commands that change what you share, such as `share`, `login` and `team` changes, only run from a terminal, so an agent cannot be talked into them. Set `WEND_ALLOW_NONINTERACTIVE=1` for a single command to script one on purpose. See [Teams and sharing](#teams-and-sharing).

## What is wend cloud, and can I try it?

It is an optional service for syncing scrubbed sessions and sharing them with a team. It is a closed beta, by invitation only; an invitation comes with an enrollment token and a server address. Without it, every local feature works as described. See [wend cloud: getting started](#cloud-getting-started).

## How do I remove wend?

Delete the `wend` binary and the index file. `wend doctor` prints the index location. If you installed the plugin, remove it with `claude plugin uninstall wend@wend`.

## Something is not working

See [Troubleshooting](#troubleshooting).

## Where do I report a bug?

Open an issue at [github.com/us/wend/issues](https://github.com/us/wend/issues). Include the output of `wend --version` and `wend doctor`.
