# wend cloud: getting started

wend cloud is an optional service that keeps a scrubbed copy of your sessions, lets you read them from another machine, and lets a team search what its members chose to share. It is a closed beta, and access is by invitation only. There is no open sign-up yet.

Nothing here is needed to use wend. If you never log in, every local feature works exactly as described elsewhere in these docs, and the only network calls are the ones listed on the [Privacy](#privacy) page.

## Get an account

[Ask for access](https://wend.usxperiments.com/access). You get an invite link; open it and it shows one command with your invite in it. Run it on the machine you sit at:

```bash
curl -fsSL https://wend.usxperiments.com/install.sh | WEND_ENROLL_TOKEN=YOUR_INVITE sh
```

It installs wend, offers to add it to your agents, connects this machine, and then asks about your other machines. With wend installed already, `wend setup` does the same and asks for the invite.

## Set up your other machines

Once this machine is connected, `wend setup` lists the machines in your SSH config:

```text
Your other machines, from ~/.ssh/config:
   1  web      deploy@web.example.com
   2  gpu-box  you@gpu.example.com
wend can install itself there, add itself to their agents and connect them.
Which ones? Numbers, names or all, Enter for none: 1 2
```

Nothing is contacted before you pick it. On each machine you pick, wend is installed, added to the agents there and connected to your account. Each gets a line that says whether it worked, and one that fails does not stop the others.

- It uses your own `ssh`, with your config and keys. A password or passphrase goes to `ssh`, never to wend.
- The one-time token that connects a machine is made for that machine and sent through the SSH connection. It is never in a command or a file.
- A machine that is connected already keeps its login. One on another account is left as it is.
- It needs macOS or Linux on the other machine, with `curl` or `wget`. On a Windows machine, run the install command there.
- Names with a wildcard and git hosts are not listed. A machine that is not in your SSH config can be added with `wend devices add`.

The last question is whether to upload the sessions of these machines now. Only `yes` uploads. The other machines then upload in the background, also after the SSH connection ends, and write to `sync.log` next to their credentials file.

## Log in

`wend setup` does this for you. By itself, or in a script:

```bash
wend login --enroll YOUR_TOKEN
```

- `--enroll` takes the token. Leave the value off and wend reads `WEND_ENROLL_TOKEN`, or asks for it on the terminal, which keeps the token out of your shell history.
- `--server` names another wend cloud server. It must be an https address; plain http is accepted only for localhost.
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

The first time a source is uploaded from this device, wend lists it and asks you to type `yes`. The sources it can name are `claude`, `subagents`, `codex` and `opencode`, each with a count. You confirm each source once per device; a `yes` in `wend setup` confirms all of them at once. After that, the [Claude Code plugin](#claude-code-plugin) can sync confirmed sources quietly when a session ends. A source you have not confirmed is never uploaded in the background.

In a script, `wend sync --yes` confirms for you, but only once you have run the dry run and read it.

### Transcripts you compressed

If you gzipped old Claude Code transcripts (`.jsonl.gz`, main or subagent), `wend sync` skips them and says how many. `wend sync --include-compressed` uploads them too. They are scrubbed like any other, count for the same confirmation, and show up in the dry run. Each is the same session as its plain `.jsonl`: packing a transcript you already synced adds no second copy, a session you deleted in the cloud stays deleted, an archive that holds less than the cloud's copy does not replace it, and when both files are there the plain one is uploaded. Background sync leaves compressed files alone, and `wend offload` never deletes them. `wend resume --cloud ID` brings such a session back as a plain `.jsonl`.

## Use the cloud

Once you are logged in:

- `wend search` searches the cloud by default. `--local` keeps a search on this machine, and `--cloud` forces the cloud.
- `wend show` and `wend resume` read from the cloud when the session is not on this machine.
- `wend resume --cloud --cwd PATH ID` downloads a session and resumes it in a checkout you name, when the original directory does not exist here.

To share sessions with other people, see [Teams and sharing](#teams-and-sharing). For deleting local transcripts, see [Offload](#offload).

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

`wend setup` adds the machines in your SSH config. For any other, **Settings** in the web app has **Add a machine**, which gives the install command with a token in it. In a terminal, on a machine that is already logged in:

```bash
wend devices add
```

It prints a token that works once, for 10 minutes, together with the command for the new machine:

```text
On the new machine run
  wend login --enroll
and paste this token when it asks (it works once, for 10 minutes):
```

The token follows on the next line. When you use another server than wend.usxperiments.com, the command names it with `--server`. Run the printed command on the new machine and paste the token when it asks. No invitation is needed again.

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
