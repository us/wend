# Codex and opencode

wend is not tied to Claude Code. The same index holds sessions from all three tools, and almost every command works on all of them.

## What works today

- Indexing and search work for all three tools.
- `wend show`, `wend tree` and `wend name` work for all three.
- `wend resume` prints the right command for each tool.
- `wend why` traces the writing session for Claude Code only; Codex and opencode are not traced yet.

Recovering compacted history (`--recovered`) and `wend recap` read the compaction records Claude Code writes, so they are Claude Code features.

Results are tagged with their tool, so you can see at a glance where each came from: `[claude|project]`, `[codex|project]` or `[opencode|project]`. To restrict a search to one tool:

```bash
wend search "auth bug" --source codex
```

## Resume commands

`wend resume` prints the command for the session's own tool, always starting with a `cd` into the directory the session ran in:

- Codex: `codex resume SESSION_ID`
- opencode: `opencode run --session SESSION_ID`

## Where the sessions are read from

Codex rollout logs are read from `~/.codex/sessions`, searched recursively. opencode sessions are read from the `opencode.db` database under `~/.local/share/opencode`. If either is missing, wend simply skips it; opencode not being installed is not an error. `wend doctor` shows what it found. To point wend somewhere else, set `WEND_CODEX_SESSIONS` or `WEND_OPENCODE_DB` (see [Install](#install)).

## The wend-why skill for Codex and opencode

The `wend-why` skill is a plain `SKILL.md` file, and Codex and opencode both read that format as a native skill. Clone the repository once and link the skill into each tool's skills folder:

```bash
git clone https://github.com/us/wend
mkdir -p ~/.agents/skills ~/.config/opencode/skills
ln -s "$(pwd)/wend/plugin/skills/wend-why" ~/.agents/skills/wend-why
ln -s "$(pwd)/wend/plugin/skills/wend-why" ~/.config/opencode/skills/wend-why
```

The first link is for Codex, the second for opencode. After that, asking either tool "why did we choose this library?" runs `wend why` and `wend search` and answers with session citations, exactly as in Claude Code. See [Why is this line here](#why).

Note that `wend why` itself only traces edits made by Claude Code today. For a Codex or opencode repository the skill still helps through `wend search`, but a specific line may come back with no record.
