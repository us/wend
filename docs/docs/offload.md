# Offload

`wend offload` is for freeing disk space. It deletes local transcripts whose copy in wend cloud is in a proven backup, and the cloud keeps that scrubbed copy. It needs a wend cloud login; see [wend cloud: getting started](#cloud-getting-started).

**Only what is in a backup.** Once a local transcript is gone, the cloud copy is the only one, so wend deletes a file only when the cloud says that this copy is in a backup. wend cloud is copied once a day to another machine. Each copy is opened there and checked: every database is sound, and every transcript is in it and can be read. Only then are the uploads in it marked as backed up. So a transcript you synced today can be offloaded from tomorrow on, and if no copy passes for 7 days, `wend offload` keeps everything and says how many it kept for this reason. Versions up to 0.7.6 do not ask for a backup: run `wend update` before you use the command.

Because it deletes files, read this page before running it, and always start with a dry run.

## Dry run first

```bash
wend offload --older-than 90 --dry-run
```

`--older-than N` is required: only transcripts untouched for at least N days are considered, and the minimum is one day. The dry run deletes nothing. It prints a summary of how many transcripts and how many megabytes could be deleted, and lists every file where redacted or dropped items would stay lost.

## What it deletes, and what it never touches

wend deletes a file only when all of these hold:

- it is a Claude Code or Codex top-level transcript. Subagent transcripts and opencode sessions are never offloaded, because they cannot be written back. Neither is a transcript you compressed (`.jsonl.gz`);
- it is a regular file with a single link, not a symlink;
- it has not been modified for at least the number of days you gave;
- the cloud has parsed its copy, and the cloud's record of the file matches what is on disk;
- the cloud says that its copy is in a backup that passed its check. `--yes` does not get around this;
- a freshly scrubbed version of the file hashes to exactly what the cloud holds;
- it does not contain lines inherited from a teammate's session. Those are kept, because the cloud copy has blanks where the teammate's turns were.

If a transcript was uploaded with older scrub rules, wend first uploads it again with the current rules. It becomes eligible for offload on a later run.

## What you lose

The cloud copy is the scrubbed one. Anything the scrubbing redacted or dropped stays lost once the local file is gone. The dry run flags such files with how many items are affected, so you can decide to keep them.

You also lose the session in your agent's own resume list: the file the tool looks for is gone. A session comes back with:

```bash
wend resume --cloud ID
```

That downloads the session and prints the resume command. If the session's original directory is gone, add `--cwd PATH` to name a checkout to resume in.

## Run it for real

```bash
wend offload --older-than 90
```

wend prints the same summary and asks you to type `yes`. In a script, pass `--yes`, and set `WEND_ALLOW_NONINTERACTIVE=1` for that command, since offload only runs from a terminal by default. Right before deleting, wend checks the cloud's record again, the backup included, in case another device replaced or deleted a session in the meantime. Each deletion is written to a local log first, so a file that reappears at the same path later is recognized as a fragment and is never uploaded over the complete cloud copy.

When it finishes it reports how many transcripts it offloaded and how many megabytes it freed.
