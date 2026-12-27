#!/bin/sh
# Installs wend for the current user. Never asks for sudo.
#
#   curl -fsSL https://wend.usxperiments.com/install.sh | sh
#   wget -qO- https://wend.usxperiments.com/install.sh | sh
#
# Options, as environment variables in front of `sh`:
#   WEND_VERSION=0.4.0       a version other than the newest
#   WEND_INSTALL_DIR=DIR     another folder; you put it on your PATH yourself

set -eu

REPO="https://github.com/us/wend"

main() {
  if [ -t 1 ] && [ -z "${NO_COLOR:-}" ] && [ "${TERM:-dumb}" != dumb ]; then
    BOLD="$(printf '\033[1m')"
    RESET="$(printf '\033[0m')"
  else
    BOLD=""
    RESET=""
  fi

  target
  folder

  TMP="$(mktemp -d)"
  trap 'rm -rf "${TMP:?}"' EXIT
  trap 'exit 130' INT TERM

  case "${WEND_VERSION:-latest}" in
    latest) BASE="$REPO/releases/latest/download" ;;
    *) BASE="$REPO/releases/download/v${WEND_VERSION#v}" ;;
  esac
  # The release tests point this at a folder of archives.
  BASE="${WEND_DOWNLOAD_BASE:-$BASE}"

  say "Downloading wend for $TARGET"
  fetch "$BASE/$ASSET" "$TMP/$ASSET"
  fetch "$BASE/$ASSET.sha256" "$TMP/$ASSET.sha256"
  verify

  tar -xzf "$TMP/$ASSET" -C "$TMP"
  [ -f "$TMP/wend" ] || die "$ASSET holds no wend"
  chmod 755 "$TMP/wend"
  VERSION="$("$TMP/wend" --version 2>/dev/null)" || die "the downloaded wend does not run on this system"

  mkdir -p "$DIR" 2>/dev/null || die "cannot create $DIR"
  # Copied next to its place, then renamed: a wend that is running keeps its file.
  { cp "$TMP/wend" "$DIR/.wend.new" && mv -f "$DIR/.wend.new" "$DIR/wend"; } 2>/dev/null ||
    die "cannot write to $DIR; choose another folder with WEND_INSTALL_DIR"

  say "Installed $VERSION in $(short "$DIR")"
  agents
  finish
}

say() { printf '%s\n' "$*"; }
die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}
# A folder as people write it: ~ for the home folder.
short() {
  case "$1" in
    "$HOME"/*) printf '~%s' "${1#"$HOME"}" ;;
    *) printf '%s' "$1" ;;
  esac
}

# Names as the release assets have them.
target() {
  OS="$(uname -s)"
  ARCH="$(uname -m)"
  # A shell under Rosetta says x86_64 on Apple silicon.
  if [ "$OS" = Darwin ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
    ARCH=arm64
  fi
  case "$OS/$ARCH" in
    Darwin/arm64) TARGET=aarch64-apple-darwin ;;
    Darwin/x86_64) TARGET=x86_64-apple-darwin ;;
    # Static builds: they run on every distribution.
    Linux/x86_64 | Linux/amd64) TARGET=x86_64-unknown-linux-musl ;;
    Linux/aarch64 | Linux/arm64) TARGET=aarch64-unknown-linux-musl ;;
    MINGW*/* | MSYS*/* | CYGWIN*/*)
      die "on Windows, run this in PowerShell: irm https://wend.usxperiments.com/install.ps1 | iex"
      ;;
    *) die "there is no prebuilt wend for $OS on $ARCH. From source: cargo install --git $REPO wend-cli" ;;
  esac
  ASSET="wend-$TARGET.tar.gz"
}

# Where wend goes: the folder you name, else over the wend you have, else a
# folder that is on every PATH, else ~/.local/bin.
folder() {
  OLD="$(command -v wend 2>/dev/null || true)"
  case "$OLD" in /*) ;; *) OLD="" ;; esac
  if [ -n "${WEND_INSTALL_DIR:-}" ]; then
    DIR="$WEND_INSTALL_DIR"
    # A quoted "~/bin" reaches us as it is.
    # shellcheck disable=SC2088
    case "$DIR" in "~/"*) DIR="$HOME/${DIR#"~/"}" ;; esac
  elif [ -n "$OLD" ] && [ -w "$(dirname "$OLD")" ]; then
    DIR="$(dirname "$OLD")"
  else
    DIR="$HOME/.local/bin"
    case ":$PATH:" in
      *:/usr/local/bin:*) [ ! -w /usr/local/bin ] || DIR=/usr/local/bin ;;
    esac
  fi
}

fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 2 -o "$2" "$1" && return
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$2" "$1" && return
  else
    die "curl or wget is needed"
  fi
  die "could not download $1
Check your connection. A release that is minutes old may still be uploading: try again shortly."
}

# The archive must be the one the release lists.
verify() {
  WANT="$(awk 'NR == 1 { print $1 }' "$TMP/$ASSET.sha256")"
  if command -v sha256sum >/dev/null 2>&1; then
    GOT="$(sha256sum "$TMP/$ASSET")"
  elif command -v shasum >/dev/null 2>&1; then
    GOT="$(shasum -a 256 "$TMP/$ASSET")"
  else
    die "sha256sum or shasum is needed to check the download"
  fi
  GOT="${GOT%% *}"
  [ "${#WANT}" -eq 64 ] && [ "$WANT" = "$GOT" ] ||
    die "the download does not match its checksum; nothing was installed"
}

# `wend setup` asks about the agents, wend cloud and other machines. Only with
# a person at the terminal: a script never changes any of it.
agents() {
  [ -t 1 ] && (: </dev/tty) 2>/dev/null || return 0
  # A wend before 0.6.0 has no setup.
  "$DIR/wend" setup --help >/dev/null 2>&1 || return 0
  say ""
  # Ctrl-C here ends the question, not the installation.
  trap : INT
  "$DIR/wend" setup </dev/tty || true
  trap 'exit 130' INT
}

# The one next command, and what it takes for the shell to find it.
finish() {
  case ":$PATH:" in
    *":$DIR:"*)
      NOW="$(command -v wend 2>/dev/null || true)"
      if [ -n "$NOW" ] && [ "$NOW" != "$DIR/wend" ]; then
        say "Another wend comes first on your PATH: $NOW. Remove that one to use this one."
      fi
      say ""
      say "Next: ${BOLD}wend${RESET}"
      return
      ;;
  esac
  LINE="export PATH=\"$DIR:\$PATH\""
  if [ -n "${WEND_INSTALL_DIR:-}" ]; then
    say ""
    say "$DIR is not on your PATH. Add it: $LINE"
    return
  fi
  # shellcheck disable=SC2016
  LINE='export PATH="$HOME/.local/bin:$PATH"'
  ADD="$LINE"
  case "$(basename "${SHELL:-sh}")" in
    zsh) PROFILE="${ZDOTDIR:-$HOME}/.zshrc" ;;
    bash)
      PROFILE="$HOME/.bashrc"
      # Terminals on macOS open login shells, which read the first of these only:
      # a new .bash_profile would switch off a .profile that exists.
      if [ "$OS" = Darwin ]; then
        PROFILE="$HOME/.bash_profile"
        for f in .profile .bash_login .bash_profile; do
          [ -f "$HOME/$f" ] && PROFILE="$HOME/$f"
        done
      fi
      ;;
    fish)
      PROFILE="${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/wend.fish"
      # shellcheck disable=SC2016
      ADD='fish_add_path "$HOME/.local/bin"'
      LINE="$ADD"
      ;;
    sh | dash | ash | ksh) PROFILE="$HOME/.profile" ;;
    # A shell whose files and syntax we do not know.
    *)
      say ""
      say "$(short "$DIR") is not on your PATH. Add it there, then run: ${BOLD}wend${RESET}"
      return
      ;;
  esac
  say ""
  if grep -qsxF "$ADD" "$PROFILE" ||
    { mkdir -p "$(dirname "$PROFILE")" && printf '\n%s\n' "$ADD" >>"$PROFILE"; } 2>/dev/null; then
    say "New terminals find wend: $(short "$PROFILE") puts $(short "$DIR") on your PATH."
    say "Next, in this one:"
  else
    say "$(short "$DIR") is not on your PATH, and $(short "$PROFILE") could not be changed."
    say "Add this line to it, and run it here:"
  fi
  say ""
  say "  ${BOLD}$LINE${RESET}"
  say "  ${BOLD}wend${RESET}"
}

main
