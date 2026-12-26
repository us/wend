#!/usr/bin/env bash
# `wend share-hook` answers for what a person typed. An agent that runs it
# from its shell is refused: only the person decides what is shared. This
# catches an agent that was talked into it; it is not a sandbox.

case "$(cat)" in
  *share-hook*)
    printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Only the user shares a session: ask them to type /wend:share."}}'
    ;;
esac
exit 0
