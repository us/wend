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

  case "$ASSET" in
    *.zip)
      command -v unzip >/dev/null 2>&1 || die "unzip is needed to unpack $ASSET"
      unzip -oq "$TMP/$ASSET" -d "$TMP"
      ;;
    *) tar -xzf "$TMP/$ASSET" -C "$TMP" ;;
  esac
  [ -f "$TMP/$EXE" ] || die "$ASSET holds no $EXE"
  chmod 755 "$TMP/$EXE"
  VERSION="$("$TMP/$EXE" --version 2>/dev/null)" || die "the downloaded wend does not run on this system"

  mkdir -p "$DIR" 2>/dev/null || die "cannot create $DIR"
  # Copied next to its place, then renamed: a wend that is running keeps its file.
  { cp "$TMP/$EXE" "$DIR/.$EXE.new" && mv -f "$DIR/.$EXE.new" "$DIR/$EXE"; } 2>/dev/null ||
    die "cannot write to $DIR; choose another folder with WEND_INSTALL_DIR"

  say "Installed $VERSION in $(short "$DIR")"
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
  EXE=wend
  case "$OS/$ARCH" in
    Darwin/arm64) TARGET=aarch64-apple-darwin ;;
    Darwin/x86_64) TARGET=x86_64-apple-darwin ;;
    # Static builds: they run on every distribution.
    Linux/x86_64 | Linux/amd64) TARGET=x86_64-unknown-linux-musl ;;
    Linux/aarch64 | Linux/arm64) TARGET=aarch64-unknown-linux-musl ;;
    MINGW*/* | MSYS*/* | CYGWIN*/*)
      TARGET=x86_64-pc-windows-msvc
      EXE=wend.exe
      ;;
    *) die "there is no prebuilt wend for $OS on $ARCH. From source: cargo install --git $REPO wend-cli" ;;
  esac
  case "$TARGET" in
    *windows*) ASSET="wend-$TARGET.zip" ;;
    *) ASSET="wend-$TARGET.tar.gz" ;;
  esac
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
  elif [ -d /usr/local/bin ] && [ -w /usr/local/bin ]; then
    DIR=/usr/local/bin
  else
    DIR="$HOME/.local/bin"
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
  # "HASH  FILE" from the unix builds, the hash alone from the Windows one.
  WANT="$(tr -d '\r' <"$TMP/$ASSET.sha256" | awk 'NR == 1 { print tolower($1) }')"
  if command -v sha256sum >/dev/null 2>&1; then
    GOT="$(sha256sum "$TMP/$ASSET")"
  elif command -v shasum >/dev/null 2>&1; then
    GOT="$(shasum -a 256 "$TMP/$ASSET")"
  else
    die "sha256sum or shasum is needed to check the download"
  fi
  # A leading backslash marks an escaped file name (Git for Windows).
  GOT="$(printf '%s' "$GOT" | awk 'NR == 1 { sub(/^\\/, "", $1); print tolower($1) }')"
  [ "${#WANT}" -eq 64 ] && [ "$WANT" = "$GOT" ] ||
    die "the download does not match its checksum; nothing was installed"
}

# The one next command, and what it takes for the shell to find it.
finish() {
  case ":$PATH:" in
    *":$DIR:"*)
      NOW="$(command -v wend 2>/dev/null || true)"
      if [ -n "$NOW" ] && [ "$NOW" != "$DIR/wend" ] && [ "${NOW%.exe}" != "$DIR/wend" ]; then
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
    *) PROFILE="$HOME/.profile" ;;
  esac
  say ""
  if grep -qsF "$ADD" "$PROFILE" ||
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
