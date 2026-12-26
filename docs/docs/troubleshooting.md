# Troubleshooting

Start with `wend doctor` and `wend --version`. Most problems show up there.

## Read the doctor output

```bash
wend doctor
```

It reports the version, the directory wend reads for Claude Code sessions, the one for Codex, whether it found an opencode database, where the index file lives, and what this build can do. Once an index exists it also reports totals. The last three lines look like this:

```text
sessions:     4 (claude: 4)
messages:     17
semantic:     not in this build (rebuild with --features semantic or --features azure) (0 chunk(s) embedded)
```

Before the first `wend index` it says the index is not built. If a directory is wrong, or an agent's sessions are not found, set `WEND_PROJECTS`, `WEND_CODEX_SESSIONS` or `WEND_OPENCODE_DB` (see [Install](#install)). If the totals are lower than you expect, run `wend index` again.

## Searching

**The index is not built.** Run `wend index`. For a quick answer without it, use `wend search "query" --live`.

**A session you know exists is missing.** Check `wend doctor` for the directories, run `wend index`, try fewer words (titles need every term, message text only some), or use `--live` to rule out a stale index. More in the [FAQ](#faq).

**You compressed old transcripts.** `wend index` leaves `.jsonl.gz` files out and prints how many there are. `wend index --incremental --include-compressed` adds them; expect the index to grow by about three times their compressed size. The files are only read. To resume such a session, unpack it first with `gunzip -k`.

**`--semantic` only gives keyword results.** Your build has no semantic support. The prebuilt binaries are keyword-only; see [Search](#search) for building with `--features semantic`. `wend recall` needs the same build and stops with an error otherwise.

## Resuming

**The `cd` in the resume command fails.** The directory the session ran in no longer exists. wend prints a warning above the command. Create or restore the directory, or resume from another one by hand.

**Nothing happened after `wend resume`.** It only prints the command. Run what it printed.

## Updating

```bash
wend update --check
wend update
```

`--check` reports the newest release and changes nothing. `wend update` installs it over the running binary. If it says it cannot reach GitHub Releases, check your network or proxy and try again, or download the archive from the [releases page](https://github.com/us/wend/releases). A command from these docs that your binary does not have usually means an older version; update, then check `wend --help`.

## wend cloud

**`not logged in to wend cloud`.** Run `wend login --enroll YOUR_TOKEN --server ADDRESS` with the values from your invitation. See [wend cloud: getting started](#cloud-getting-started).

**`not authorized (token revoked or invalid)`.** This device's token was revoked, for example from another device or because you logged out. Log in again with a new enrollment token.

**`wend login changes what you share; run it yourself in a terminal`.** The command only runs from a terminal you are typing in. Run it there, or set `WEND_ALLOW_NONINTERACTIVE=1` for that one command if you are scripting it on purpose.

**`this needs your OK: run wend sync --dry-run to review, then wend sync --yes`.** A new source was found and wend will not upload it without confirmation. Review with the dry run, then confirm. See [Privacy](#privacy).

**The cloud is unreachable.** Local commands keep working. `wend why` prints a warning and still shows local hits. Check the server address you logged in with.

**Background sync seems to do nothing.** It only uploads sources you already confirmed, one sync at a time, and writes its output to a log file next to your credentials file instead of the terminal. Run `wend sync` once by hand to see what it says.

## wend why

**`git blame of FILE:LINE (is the line inside the file?) failed`.** Run it inside the repository, with the file path relative to the current directory, and a line that exists. The line must be committed.

**No session found.** Only edits Claude Code made are traced today, and only to lines committed from a checkout wend can match to a session. See [Why is this line here](#why).

## More detail

Add `-v` or `-vv` to any command to log more to stderr, or set `WEND_LOG` to a log filter. Standard output stays clean, so you can still pipe the result. If you open an issue at [github.com/us/wend/issues](https://github.com/us/wend/issues), include `wend --version`, `wend doctor` and the failing command with `-vv`.
