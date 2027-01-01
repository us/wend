# Install

macOS and Linux:

```bash
curl -fsSL https://wend.usxperiments.com/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://wend.usxperiments.com/install.ps1 | iex
```

Then run it:

```bash
wend
```

That is the whole setup. `wend` lists your newest Claude Code, Codex and opencode sessions, and every command that reads your local sessions picks up new ones first. The first run reads your whole history and shows its progress; after that only changed files are read.

## What the installer does

It downloads the newest release for your platform, compares it with the published checksum and puts one file, `wend`, on your machine. It never asks for sudo or administrator rights.

- **macOS and Linux:** over the `wend` you already have when that folder is yours, else into `/usr/local/bin` when it is on your PATH and you can write there, else into `~/.local/bin`. If that last folder is not on your PATH yet, the installer adds one line to your shell profile and says so.
- **Windows:** into `%LOCALAPPDATA%\Programs\wend`, which it adds to your user PATH.

Then it runs `wend setup`, which asks before each step:

1. **Your agents.** It looks for Claude Code, Codex and opencode and shows what it would add; Enter is yes. Claude Code gets [the plugin](#claude-code-plugin), Codex and opencode get [two skills](#codex-and-opencode).
2. **wend cloud.** Paste your invite to connect this machine. Enter skips it, and wend works on this machine alone. See [wend cloud: getting started](#cloud-getting-started).
3. **Your other machines.** Once connected, it lists the machines in your SSH config, and sets up the ones you pick. See [Set up your other machines](#cloud-getting-started).
4. **The first upload.** Only when you type `yes`.

Run `wend setup` again at any time, for example to add another machine. Without a terminal, in a script or CI, it does not ask and adds nothing.

Two environment variables change where it goes:

| Variable | Effect |
|---|---|
| `WEND_VERSION` | Installs that release, for example `0.4.0`, instead of the newest. |
| `WEND_INSTALL_DIR` | Installs into that folder. You put it on your PATH yourself. |

They go in front of `sh`, not in front of `curl`:

```bash
curl -fsSL https://wend.usxperiments.com/install.sh | WEND_INSTALL_DIR="$HOME/bin" sh
```

## Download it yourself

Take the archive for your platform from the [GitHub releases page](https://github.com/us/wend/releases), unpack it and put `wend` on your PATH. There are archives for macOS (Apple silicon and Intel), Linux (x86-64 and arm64) and Windows (x86-64). The Linux archives with `musl` in their name run on every distribution.

## Build from source

You need a recent stable Rust toolchain.

```bash
cargo install --git https://github.com/us/wend wend-cli
```

Prebuilt binaries search by keyword. For meaning-based search and `wend recall`, build with the `semantic` feature; [Search](#search) explains it.

```bash
cargo install --git https://github.com/us/wend wend-cli --features semantic
```

## Where wend looks

By default wend reads Claude Code sessions from `~/.claude/projects`, Codex sessions from `~/.codex/sessions` and opencode sessions from its `opencode.db` database under `~/.local/share/opencode`. Its own index lives in your user data directory, in a file named `index.db`. `wend doctor` prints all four.

If you moved an agent's folder with its own variable, `CLAUDE_CONFIG_DIR` or `CODEX_HOME`, wend looks there instead. Sessions you still have in the old folder are added with one command, and stay in the index:

```bash
WEND_PROJECTS=~/.claude/projects WEND_CODEX_SESSIONS=~/.codex/sessions wend index --incremental
```

If your sessions live somewhere else again, set these; they win over the agents' own:

| Variable | Overrides |
|---|---|
| `WEND_PROJECTS` | The Claude Code sessions directory. |
| `WEND_CODEX_SESSIONS` | The Codex sessions directory. |
| `WEND_OPENCODE_DB` | The opencode database file. |
| `WEND_DB` | Where wend keeps its index. |

## Update

```bash
wend update
```

It replaces the binary with the newest release. `wend update --check` only reports what that is. `wend setup` then updates the plugin and the skills.

## Remove

Delete the `wend` binary and the index file; `wend doctor` prints where the index is. If you use the plugin, `claude plugin uninstall wend@wend`; for Codex and opencode, delete `wend-why` and `wend-share` in `~/.agents/skills`. The transcripts your agents keep are not touched. Sessions an agent has already deleted, and messages gone from a transcript, are only in the index, so deleting it removes them for good.

### One text

wend keeps what it has read when a Claude Code or Codex transcript is emptied, cut or deleted. To take a text out, such as a password, change it inside its line of the transcript and run `wend index`; `wend search --local` shows whether it is gone. When it is still found, or the line or the file is no longer there, the way is to delete the index file and run `wend index` again, which also drops every other session whose transcript is gone.
