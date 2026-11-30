#!/usr/bin/env bash
# Sync this machine's sessions to wend cloud when a Claude Code session ends.
#
# Same rules as index-check.sh: return immediately, print nothing (hook stdout
# is injected into the session), close stdin. `wend sync --background` itself
# does nothing unless logged in, uploads only sources this device already
# confirmed, and runs one at a time.

command -v wend >/dev/null 2>&1 || exit 0
nohup wend sync --background </dev/null >/dev/null 2>&1 & disown 2>/dev/null || true
exit 0
