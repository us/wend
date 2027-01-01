# FAQ

## Does wend change my sessions?

No. It reads your transcripts and writes its own index, your aliases (`wend name`), and, once you use the cloud, a few small state files next to your credentials file. The index file is created with owner-only permissions. The commands that can change files are the cloud ones: `wend offload` deletes local transcripts after the cloud holds a verified copy that is in a proven backup, and only when you ask it to. The cloud does not report such backups yet, so today it deletes nothing. Run it with `--dry-run` first. See [Offload](#offload).

## Does wend send my data anywhere?

The full list is on the [Privacy](#privacy) page. In short, without a login and without an opt-in build, the only network use is `wend update`, which asks GitHub releases for the newest version. Beyond that:

- A local semantic build downloads its embedding model once. Your text stays on your machine.
- `wend index --embed`, `wend search --semantic` and `wend recall` send text to an Azure endpoint you own, but only when you built with the `azure` feature and set all three Azure variables.
- Once you log in to wend cloud, `search`, `show`, `resume` and `why` go to the cloud by default (`--local` stays on your machine), a search sends its query to the server, and these commands start a background sync of the sources you confirmed. The cloud commands (`login`, `sync`, `share` and the rest) talk to the server you logged in to.

## Do I have to build or refresh an index?

No. Commands that read your sessions look for new and changed ones first. `wend index` does the same on its own, and is there for a full rebuild or for the extra transcripts its options add.

## Search finds nothing, but I know the session exists

- Check which tool it came from and whether wend reads that location: `wend doctor` lists the directories. If your sessions live elsewhere, set `WEND_PROJECTS`, `WEND_CODEX_SESSIONS` or `WEND_OPENCODE_DB`.
- Try fewer words. Titles need every query term, while message text needs only some.
- Try a stem: `stream` finds `streaming`.
- Use `--live` to read the raw transcripts instead of the index.

## `wend resume` printed a command but nothing happened

That is by design. `wend resume` only prints the command, so run it yourself. A running agent session cannot resume another session, which is also why the skills hand the command back to you. If the session's directory no longer exists, a Claude Code session gets the command without the `cd`, to run in any directory; for Codex and opencode, resume from another directory manually.

## What is the difference between `--recovered` and `recap`?

`wend show ID --recovered` prints the whole conversation and marks the messages from before a compaction. `wend recap ID` is the short version: it reads the summary Claude Code wrote at the compaction and shows the original request and what was left to do.

## Why does `wend recall` say there is no confident precedent?

It would rather say nothing than offer a weak match. Recall compares the situation you describe with situations in your own history, and when none is close enough it declines. It also needs a build with semantic search.

## Does wend work on Windows?

Yes. In PowerShell: `irm https://wend.usxperiments.com/install.ps1 | iex`. See [Install](#install).

## Which agents are supported?

Claude Code, Codex and opencode, in the same index. `wend why` traces edits made by Claude Code only for now. See [Codex and opencode](#codex-and-opencode).

## Why do some commands refuse to run from a script?

Commands that change what you share, such as `share`, `login` and `team` changes, only run from a terminal, so an agent cannot be talked into them. Set `WEND_ALLOW_NONINTERACTIVE=1` for a single command to script one on purpose. See [Teams and sharing](#teams-and-sharing).

## What is wend cloud, and can I try it?

It is an optional service for syncing scrubbed sessions and sharing them with a team. It is a closed beta: you ask for access on [the wend site](https://wend.usxperiments.com/access) and get an invite link with one command that sets up your machines. Without it, every local feature works as described. See [wend cloud: getting started](#cloud-getting-started).

## How do I remove wend?

See [Remove](#install) at the end of the install page.

## Something is not working

See [Troubleshooting](#troubleshooting).

## Where do I report a bug?

Open an issue at [github.com/us/wend/issues](https://github.com/us/wend/issues). Include the output of `wend --version` and `wend doctor`.
