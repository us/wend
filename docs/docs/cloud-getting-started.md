# wend cloud: getting started

wend cloud is an optional service that keeps a scrubbed copy of your sessions, lets you read them from another machine, and lets a team search what its members chose to share. It is a closed beta, and access is by invitation only. There is no open sign-up yet.

Nothing here is needed to use wend. If you never log in, every local feature works exactly as described elsewhere in these docs, and the only network calls are the ones listed on the [Privacy](#privacy) page.

## What you need from the invitation

The person running the beta sends you two things:

- a one-time **enrollment token**, and
- the **server address** for the cloud.

You also need a wend build that has the cloud commands. Check with `wend login --help`; if the command is missing, run `wend update`.

## Log in

```bash
wend login --enroll YOUR_TOKEN --server https://the-address-you-were-given.example
```

Replace both values with the ones from your invitation.

- `--enroll` takes the token. Leave the value off and wend reads `WEND_ENROLL_TOKEN`, or asks for it on the terminal, which keeps the token out of your shell history.
- `--server` must be an https address. Plain http is accepted only for localhost.
- `--device-name` sets the name this machine has in your device list. It defaults to the machine's hostname.

At a terminal wend first asks you to confirm the account (see below). On success it stores a per-device token in a credentials file in your config directory, readable only by you, and tells you what to do next:

```text
next: `wend sync --dry-run` to see what would be uploaded
```

`wend login` changes what you share, so it only runs from a terminal you are typing in. See [Privacy](#privacy) for how that protection works.

## See what would be uploaded

Before anything leaves your machine:

```bash
wend sync --dry-run
```

A dry run scrubs your transcripts exactly as a real sync would, then reports instead of uploading. It prints a summary line (transcripts scanned, how many would be uploaded, how many are unchanged or too large, and the megabytes before and after scrubbing), then a line starting `would redact:` with a count per rule, and finally `dry run: nothing uploaded`. What exactly is scrubbed and what the dry run cannot tell you is on the [Privacy](#privacy) page.

## Sync

```bash
wend sync
```

The first time a source is uploaded from this device, wend lists it and asks you to type `yes`. The sources it can name are `claude`, `subagents`, `codex` and `opencode`, each with a count. You confirm each source once per device. After that, the [Claude Code plugin](#claude-code-plugin) can sync confirmed sources quietly when a session ends. A source you have not confirmed is never uploaded in the background.

In a script, `wend sync --yes` confirms for you, but only once you have run the dry run and read it.

## Use the cloud

Once you are logged in:

- `wend search` searches the cloud by default. `--local` keeps a search on this machine, and `--cloud` forces the cloud.
- `wend show` and `wend resume` read from the cloud when the session is not on this machine.
- `wend resume --cloud --cwd PATH ID` downloads a session and resumes it in a checkout you name, when the original directory does not exist here.

To share sessions with other people, see [Teams and sharing](#teams-and-sharing). To free disk space, see [Offload](#offload).

## Log out

```bash
wend logout
```

This disconnects the machine and revokes its token.

## Open the web app

```bash
wend web
```

This asks the server for a single-use sign-in link and opens it in your browser, signed in as the account this machine is logged in to. The link works once, for 5 minutes, and travels in the part of the address after `#`, so it never appears in a server log. Over SSH, or on a machine with no display, wend prints the link instead of opening it. `wend web --print` does the same on any machine. It uses the stored login only, never the `WEND_TOKEN` or `WEND_SERVER` variables, and like the other commands that change who can reach your account it only runs from a terminal.

## Add another machine

On a machine that is already logged in:

```bash
wend devices add
```

It prints a token that works once, for 10 minutes, together with the command for the new machine:

```text
On the new machine run
  wend login --server https://wend.example.com --enroll
and paste this token when it asks (it works once, for 10 minutes):
```

The token follows on the next line. Run the printed command on the new machine and paste the token when it asks. No invitation is needed again.

## List and revoke machines

```bash
wend devices
wend devices revoke ID
```

`wend devices` lists the machines on your account, one per line: id, name, when it was added, when it was last used, and `(this machine)` on the one you are on. `wend devices revoke ID` asks `Revoke NAME? It signs that machine out and ends the browser sessions it opened. [y/N]` and then signs that machine out. It refuses to revoke the machine you are on; use `wend logout` for that.

## Check the account on login

When the server names the account, `wend login` asks before it stores anything:

```text
This machine will sync to you@example.com. Continue? [y/N]
```

Answer `n` and the new device is removed again, with your existing login left as it was. Without a terminal there is no question; wend prints `logged in as you@example.com on SERVER` instead. An older server that does not name the account gives the older one-line output.

## Server version

`wend web` and `wend devices` need a wend cloud server from the same release. Against an older server they stop with `this wend cloud server does not support` the command.
