# Install

These docs follow the next release (0.3.0). Until it ships, the cloud, team, why and filter commands need a build from main, so use the source install below for them.

wend is a single binary for macOS, Linux and Windows. Pick the route that suits you; all three give you the same `wend` command.

## One-line installer

macOS and Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/us/wend/main/install.sh | sh
```

The script downloads the latest release for your platform and puts `wend` in `/usr/local/bin`. Two environment variables change that:

| Variable | Effect |
|---|---|
| `WEND_VERSION` | Install a specific release, for example `v0.2.0`, instead of the latest. |
| `WEND_INSTALL_DIR` | Install into another directory, for example `$HOME/.local/bin`. Make sure it is on your PATH. |

Installing through `curl` also avoids the macOS Gatekeeper quarantine flag that a browser download would carry.

## Prebuilt archive

Download the archive for your platform from the [GitHub releases page](https://github.com/us/wend/releases), unpack it and put `wend` somewhere on your PATH. Archives exist for macOS (Apple silicon and Intel), Linux (x86-64, glibc and static musl) and Windows (x86-64).

Prebuilt binaries are the lean, keyword-only build. For meaning-based search, build from source with the `semantic` feature (below).

## From source

You need a recent stable Rust toolchain.

```bash
git clone https://github.com/us/wend
cd wend
cargo install --path crates/wend-cli
```

For semantic search, add the feature:

```bash
cargo install --path crates/wend-cli --features semantic
```

## Check it works

```bash
wend --version
wend doctor
```

`wend doctor` reports where wend looks for sessions, where its index lives, and what this build can do. Before the first index it says the index is not built.

## Build the index

```bash
wend index
```

The first run reads every session wend can find. Later runs are quick, because only changed files are re-read, and `wend index --incremental` states that explicitly. After indexing, `wend doctor` shows the totals. These are its last three lines:

```text
sessions:     4 (claude: 4)
messages:     17
semantic:     not in this build (rebuild with --features semantic or --features azure) (0 chunk(s) embedded)
```

The [Quick start](#quick-start) walks through the first search, read and resume. You can skip the index entirely for a one-off search with `wend search "query" --live`, which greps the raw transcripts. See [Search](#search).

## Where wend looks

By default wend reads Claude Code sessions from `~/.claude/projects`, Codex sessions from `~/.codex/sessions` and opencode sessions from its `opencode.db` database under `~/.local/share/opencode`. Its own index lives in your user data directory, in a file named `index.db`.

If your sessions live elsewhere, override the locations with environment variables:

| Variable | Overrides |
|---|---|
| `WEND_PROJECTS` | The Claude Code sessions directory. |
| `WEND_CODEX_SESSIONS` | The Codex sessions directory. |
| `WEND_OPENCODE_DB` | The opencode database file. |
| `WEND_DB` | Where wend keeps its index. |

These are also the safe way to try wend on a copy of some sessions before pointing it at the real ones.

## Update

```bash
wend update --check
wend update
```

`--check` only reports the newest release. Without it, wend downloads that release and installs it over the running binary.
