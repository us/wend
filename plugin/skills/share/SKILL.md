---
name: wend-share
description: "Share this one session with the user's team through wend cloud. Use only when the user asks to share, send or link the current session or chat with their team or a teammate. Triggers: 'share this session', 'send this chat to the team', 'give me a link to this session'."
disable-model-invocation: true
---

# Share this session

You cannot share a session, and must not try: sharing uploads it, so only the
user does that, in a terminal they type in. Do not run `wend share` yourself.
Give them the command instead.

1. Find this session's id:
   - Claude Code: `${CLAUDE_SESSION_ID}`
   - Codex: the value of the environment variable `CODEX_THREAD_ID`
   - opencode: the value of the environment variable `OPENCODE_SESSION_ID`
2. Tell the user to run this in a terminal:

   ```
   wend share <session id>
   ```

   It removes known secrets, shows what would go and to whom, and asks. After
   a yes it prints a link that only members of their team can open.
   `wend unshare <session id>` closes the link.

If wend is missing or does not know `wend share <session id>`, they need wend
0.6.0 or newer: `wend update`, or https://usxperiments.com/wend/ to install it.
