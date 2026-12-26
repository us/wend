#!/usr/bin/env bash
# /wend:share: runs when a person types the command, before the model sees it.
#
# wend answers with the preview, or with the link after `/wend:share yes`, and
# blocks the prompt, so nothing of this reaches the model. A missing or older
# wend is said the same way.

say() {
  printf '{"decision":"block","reason":"%s"}\n' "$1"
  exit 0
}

command -v wend >/dev/null 2>&1 ||
  say "wend is not installed, or not on your PATH. Install it: https://usxperiments.com/wend/"
answer="$(wend share-hook 2>/dev/null)" ||
  say "This needs wend 0.6.0 or newer. Run: wend update. Then type /wend:share again."
printf '%s\n' "$answer"
