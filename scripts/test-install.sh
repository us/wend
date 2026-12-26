#!/usr/bin/env bash
# Runs the installers on a scratch home, from an archive of the given binary
# instead of a release: scripts/test-install.sh target/debug/wend
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$1"
WORK="$(mktemp -d)"
trap 'rm -rf "${WORK:?}"' EXIT

EXE=wend
WINDOWS=""
case "$(uname -s)/$(uname -m)" in
  Darwin/arm64) TARGET=aarch64-apple-darwin ;;
  Darwin/x86_64) TARGET=x86_64-apple-darwin ;;
  Linux/x86_64) TARGET=x86_64-unknown-linux-musl ;;
  Linux/aarch64) TARGET=aarch64-unknown-linux-musl ;;
  *) TARGET=x86_64-pc-windows-msvc EXE=wend.exe WINDOWS=1 ;;
esac
[ -f "$BIN" ] || BIN="$BIN.exe"

sum() { if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }

mkdir "$WORK/release" "$WORK/pack"
cp "$BIN" "$WORK/pack/$EXE"
if [ -n "$WINDOWS" ]; then
  ASSET="wend-$TARGET.zip"
  (cd "$WORK/pack" && 7z a "$WORK/release/$ASSET" "$EXE" >/dev/null)
  # The release writes the bare uppercase hash for this one.
  (cd "$WORK/release" && sum "$ASSET" | sed 's/^\\//' | cut -c1-64 | tr a-f A-F >"$ASSET.sha256")
else
  ASSET="wend-$TARGET.tar.gz"
  tar -czf "$WORK/release/$ASSET" -C "$WORK/pack" "$EXE"
  (cd "$WORK/release" && sum "$ASSET" >"$ASSET.sha256")
  BASE="file://$WORK/release"
fi

fail() {
  echo "FAIL: $1"
  cat "$WORK/out" 2>/dev/null || true
  exit 1
}
has() { grep -qF -- "$1" "$WORK/out" || fail "no '$1' in the output"; }

if [ -n "$WINDOWS" ]; then
  # Both PowerShells, and over an existing wend. PATH must not grow twice.
  for ps in powershell pwsh pwsh; do
    WEND_DOWNLOAD_BASE="$(cygpath -w "$WORK/release")" "$ps" -NoProfile -ExecutionPolicy Bypass -Command \
      "Get-Content -Raw '$(cygpath -w "$ROOT/install.ps1")' | Invoke-Expression; wend --version" >"$WORK/out" 2>&1 || fail "$ps"
    has "Next: wend"
  done
  [ "$(ls "$LOCALAPPDATA/Programs/wend")" = wend.exe ] || fail "leftovers beside wend.exe"
  n="$(powershell -NoProfile -Command "@([Environment]::GetEnvironmentVariable('Path','User') -split ';' | Where-Object { \$_ -like '*Programs\\wend' }).Count" | tr -d '\r')"
  [ "$n" = 1 ] || fail "PATH holds wend $n times"
  # The other script names the right one.
  if sh "$ROOT/install.sh" >"$WORK/out" 2>&1; then fail "install.sh ran on Windows"; fi
  has "install.ps1 | iex"
  echo "installers: ok"
  exit
fi

# install SHELL [NAME=VALUE...]: one run on the scratch home, without another wend on PATH.
CLEAN=/usr/bin:/bin:/usr/sbin:/sbin
install() {
  local shell="$1"
  shift
  env -u ZDOTDIR -u XDG_CONFIG_HOME HOME="$WORK/home" SHELL="$shell" PATH="$CLEAN" \
    WEND_DOWNLOAD_BASE="$BASE" "$@" sh "$ROOT/install.sh" >"$WORK/out" 2>&1
}
mkdir "$WORK/home"

# A folder of your own: installed there, no profile touched.
install /bin/zsh WEND_INSTALL_DIR="$WORK/own" || fail "own folder"
"$WORK/own/$EXE" --version >/dev/null
has "is not on your PATH"
[ -z "$(ls -A "$WORK/home")" ] || fail "a profile was changed"

# Over the wend that is on PATH, also when it is the only change.
install /bin/zsh PATH="$WORK/own:$CLEAN" || fail "update in place"
has "Next: wend"
[ -z "$(ls -A "$WORK/home")" ] || fail "installed twice"

# The home folder, once per profile. Only where /usr/local/bin is not ours to write.
if [ ! -w /usr/local/bin ]; then
  for shell in zsh bash fish sh; do
    install "/bin/$shell" || fail "$shell"
    install "/bin/$shell" || fail "$shell, second run"
    has "New terminals find wend"
    case "$shell" in
      zsh) profile=.zshrc ;;
      bash) if [ "$(uname -s)" = Darwin ]; then profile=.bash_profile; else profile=.bashrc; fi ;;
      fish) profile=.config/fish/conf.d/wend.fish ;;
      sh) profile=.profile ;;
    esac
    [ "$(grep -c '.local/bin' "$WORK/home/$profile")" = 1 ] || fail "$profile"
  done
  [ "$(HOME="$WORK/home" PATH="$CLEAN" sh -c '. "$HOME/.profile"; command -v wend')" = "$WORK/home/.local/bin/wend" ] ||
    fail "the profile does not find wend"
fi

# A download that is not what the release lists installs nothing.
cp "$WORK/release/$ASSET.sha256" "$WORK/good.sha256"
printf '%064d  x\n' 0 >"$WORK/release/$ASSET.sha256"
if install /bin/zsh WEND_INSTALL_DIR="$WORK/bad"; then fail "a wrong checksum was accepted"; fi
has "does not match its checksum"
[ ! -e "$WORK/bad" ] || fail "something was installed"
cp "$WORK/good.sha256" "$WORK/release/$ASSET.sha256"

echo "installers: ok"
