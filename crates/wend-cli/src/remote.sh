# Runs on a machine picked in `wend setup`, through `ssh NAME sh -s VERSION`:
# installs wend there and hands the connection to it. All of this has to be
# read before wend starts, because wend reads the same stdin: keep the call
# and the exit on the last line.
main() {
  # What a terminal there has and this connection has not: npm, nvm and
  # Homebrew on PATH, and where the agents and wend keep their files. It stops
  # at the last name: a job those files left running would keep the pipe open.
  # shellcheck disable=SC2016
  FOUND="$("${SHELL:-sh}" -lic 'printf "\nwend-env:%s\n" "PATH=$PATH" \
    "XDG_CONFIG_HOME=$XDG_CONFIG_HOME" "XDG_DATA_HOME=$XDG_DATA_HOME" \
    "WEND_CREDENTIALS=$WEND_CREDENTIALS" "WEND_DB=$WEND_DB" \
    "WEND_PROJECTS=$WEND_PROJECTS" "WEND_CODEX_SESSIONS=$WEND_CODEX_SESSIONS" \
    "WEND_OPENCODE_DB=$WEND_OPENCODE_DB" "CODEX_HOME=$CODEX_HOME" \
    "CLAUDE_CONFIG_DIR=$CLAUDE_CONFIG_DIR"' </dev/null 2>/dev/null |
    sed -n -e 's/^wend-env://p' -e '/^CLAUDE_CONFIG_DIR=/q')"
  while IFS= read -r PAIR; do
    # shellcheck disable=SC2163
    case "$PAIR" in *=?*) export "$PAIR" ;; esac
  done <<WEND_ENV
$FOUND
WEND_ENV

  if [ "$(wend --version </dev/null 2>/dev/null)" != "wend $1" ]; then
    sh >&2 <<'WEND_INSTALL_SH' || return 1
@INSTALL_SH@
WEND_INSTALL_SH
  fi
  for W in "$(command -v wend)" "$HOME/.local/bin/wend"; do
    if "$W" setup-remote --help </dev/null >/dev/null 2>&1; then
      # A person picked this machine in a terminal, on the other side.
      WEND_ALLOW_NONINTERACTIVE=1 exec "$W" setup-remote
    fi
  done
  echo "the wend there is older than this one and could not be replaced" >&2
  return 1
}
main "$@"; exit
