#!/usr/bin/env bash
# install.sh — the one install/uninstall path (called by the Makefile).
#
#   install.sh install     password once, build, stop Twigly, replace /Applications/Twigly.app,
#                          link ~/.local/bin/twigly, launch
#   install.sh uninstall   stop, remove the app, the CLI link and its privacy grants
#   install.sh stop        stop every running Twigly
#
# Config (~/external/twigly.toml) is never touched.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"

APP_NAME="Twigly"
BUNDLE_ID="dev.twigly.app"
BUNDLE="$ROOT/target/bundle/$APP_NAME.app"
INSTALLED="/Applications/$APP_NAME.app"
CLI_LINK="$HOME/.local/bin/twigly"
LSR=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister

ok()  { printf '\033[32m  ✔ %s\033[0m\n' "$*"; }
die() { printf '\033[31minstall: %s\033[0m\n' "$*" >&2; exit 1; }

need_sudo() {
  [ "$(id -u)" != 0 ] || die "run as yourself (make asks for the password), not under sudo"
  sudo -n true 2>/dev/null || { echo "Twigly needs your password once (replace $INSTALLED)."; sudo -v; }
  ( while kill -0 $$ 2>/dev/null; do sudo -n true 2>/dev/null; sleep 50; done ) &
  KEEP=$!
  trap 'kill "$KEEP" 2>/dev/null || true' EXIT
}

# Every running Twigly (the menu bar app; the twigly-wt.sh CLI is short-lived bash).
stop_all() {
  pgrep -x twigly >/dev/null || { ok "Twigly not running"; return 0; }
  pkill -x twigly 2>/dev/null || sudo -n pkill -x twigly 2>/dev/null || true
  for _ in $(seq 1 30); do pgrep -x twigly >/dev/null || break; sleep 0.1; done
  if pgrep -x twigly >/dev/null; then
    pkill -9 -x twigly 2>/dev/null || sudo -n pkill -9 -x twigly 2>/dev/null || true
    sleep 0.3
  fi
  ! pgrep -x twigly >/dev/null || die "could not stop twigly ($(pgrep -x twigly | tr '\n' ' '))"
  ok "stopped Twigly"
}

cmd_install() {
  need_sudo
  # build BEFORE stopping anything: a failed build leaves the running app alone
  "$ROOT/scripts/bundle_macos.sh"
  stop_all
  sudo rm -rf "$INSTALLED"
  [ ! -e "$INSTALLED" ] || die "could not remove the old $INSTALLED"
  sudo ditto "$BUNDLE" "$INSTALLED"
  sudo chown -R "$(id -un):admin" "$INSTALLED"
  xattr -cr "$INSTALLED" 2>/dev/null || true   # quarantine etc.; com.apple.provenance is harmless
  codesign --verify --strict "$INSTALLED" || die "the installed copy does not verify"
  "$LSR" -u "$BUNDLE" 2>/dev/null || true       # one registered copy per bundle id
  "$LSR" -f "$INSTALLED"
  mkdir -p "$(dirname "$CLI_LINK")"
  ln -sfn "$INSTALLED/Contents/Resources/twigly-wt.sh" "$CLI_LINK"
  ok "installed $INSTALLED, CLI $CLI_LINK"
  open -g "$INSTALLED"
  ok "running"
}

cmd_uninstall() {
  need_sudo
  stop_all
  if [ -e "$INSTALLED" ]; then
    "$LSR" -u "$INSTALLED" 2>/dev/null || true
    sudo rm -rf "$INSTALLED"
    ok "removed $INSTALLED"
  fi
  rm -f "$CLI_LINK"
  tccutil reset All "$BUNDLE_ID" >/dev/null 2>&1 || true
  ok "removed $CLI_LINK and privacy grants (config ~/external/twigly.toml kept)"
}

case "${1:-}" in
  install)   cmd_install ;;
  uninstall) cmd_uninstall ;;
  stop)      stop_all ;;
  *) sed -n '2,9p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
