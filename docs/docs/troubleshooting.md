# Troubleshooting

Start with `wend doctor` and `wend --version`. Most problems show up there.

## Read the doctor output

```bash
wend doctor
```

It prints the version, the folders wend reads for Claude Code and Codex, whether it found an opencode database, where the index file lives, and what is in it. With sessions, it ends like this:

```text
sessions:     4 (claude 4)
messages:     17
semantic:     off, this build searches by keyword
wend cloud:   not logged in (optional)

Ready: wend search "words you remember"
```

Without any, it ends with the places it looked in.

## Installing

**`wend: command not found` right after installing.** Open a new terminal, or run the `export PATH=...` line the installer printed.

**An old version still answers.** Another `wend` comes first on your PATH. `type -a wend` lists them all; delete the ones you do not want.

**`does not match its checksum`.** The download was damaged or changed on the way, and nothing was installed. Run the installer again.

## Searching

**`No sessions on this machine yet`.** wend lists the folders it looked in. If your sessions are somewhere else, set `WEND_PROJECTS`, `WEND_CODEX_SESSIONS` or `WEND_OPENCODE_DB` (see [Install](#install)).

**A session you know exists is missing.** Check the folders in `wend doctor`, and try fewer words: titles need every word, message text only some. Claude Code deletes transcripts after 30 days unless you change its `cleanupPeriodDays` setting; wend cannot find a file that is gone and was never read. More in the [FAQ](#faq).

**`warning: newest sessions may be missing`.** wend could not update its index, for example because another wend was writing to it for long, and answered from what it already had. Run the command again.

**You compressed old transcripts.** `wend sync` leaves them out too and prints how many; `wend sync --include-compressed` uploads them (see [getting started](#cloud-getting-started)). `wend index` leaves `.jsonl.gz` files out and prints how many there are. `wend index --incremental --include-compressed` adds them; expect the index to grow by about three times their compressed size. The files are only read. To resume such a session, unpack it first with `gunzip -k`.

**`--semantic` only gives keyword results.** Your build has no semantic support. The prebuilt binaries are keyword-only; see [Search](#search) for building with `--features semantic`. `wend recall` needs the same build and stops with an error otherwise.

## Resuming

**The directory the session ran in no longer exists.** For a Claude Code session, wend prints the command without the `cd`; run it in any directory. For Codex and opencode it prints a warning above the command: create or restore the directory, or resume from another one by hand.

**`the transcript of this session is no longer on disk`.** Claude Code deleted it, or it was removed or offloaded. `wend show --local ID` still prints its text. If wend cloud holds a copy, `wend resume --cloud ID` brings it back.

**Nothing happened after `wend resume`.** It only prints the command. Run what it printed.

## Updating

```bash
wend update --check
wend update
```

`--check` reports the newest release and changes nothing. `wend update` installs it over the running binary. If it says it cannot reach GitHub Releases, check your network or proxy and try again, or download the archive from the [releases page](https://github.com/us/wend/releases). If it says that GitHub refused to answer, this address most likely used up the 60 requests an hour that GitHub allows without a token: try again in an hour, set `GITHUB_TOKEN`, or run the install command again, which does not need the API. A command from these docs that your binary does not have usually means an older version; update, then check `wend --help`.

## wend cloud

**`not logged in to wend cloud`.** Open your invite link, or **Settings** in the web app, for the command that connects this machine, or run `wend setup`. See [wend cloud: getting started](#cloud-getting-started).

**`this invite was used already, is too old or is mistyped`.** An invite connects one machine, once, and stops working after a while. Ask the person who invited you for a new one, or on a connected machine open **Settings** in the web app and add a machine there.

**`not authorized (token revoked or invalid)`.** This device's token was revoked, for example from another device or because you logged out. Log in again with a new enrollment token.

**`wend login changes what you share; run it yourself in a terminal`.** The command only runs from a terminal you are typing in. Run it there, or set `WEND_ALLOW_NONINTERACTIVE=1` for that one command if you are scripting it on purpose.

**`this needs your OK: run wend sync --dry-run to review, then wend sync --yes`.** A new source was found and wend will not upload it without confirmation. Review with the dry run, then confirm. See [Privacy](#privacy).

**The cloud is unreachable.** Local commands keep working. `wend why` prints a warning and still shows local hits. Check the server address you logged in with.

**Background sync seems to do nothing.** It only uploads sources you already confirmed, one sync at a time, and writes its output to a log file next to your credentials file instead of the terminal. Run `wend sync` once by hand to see what it says.

## wend why

**`git blame of FILE:LINE (is the line inside the file?) failed`.** Run it inside the repository, with the file path relative to the current directory, and a line that exists. The line must be committed.

**No session found.** Only edits Claude Code made, and files its shell commands wrote on this machine, are traced today, and only to lines committed from a checkout wend can match to a session. See [Why is this line here](#why).

## More detail

Add `-v` or `-vv` to any command to log more to stderr, or set `WEND_LOG` to a log filter. Standard output stays clean, so you can still pipe the result. If you open an issue at [github.com/us/wend/issues](https://github.com/us/wend/issues), include `wend --version`, `wend doctor` and the failing command with `-vv`.
