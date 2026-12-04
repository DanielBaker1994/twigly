#!/usr/bin/env bash
# shellcheck disable=SC2088  # "~/..." in messages is display text
# setup.sh: Twigly's machine steps; ships as Twigly.app/Contents/Resources/setup.sh (~/.dotfiles/CONVENTIONS.md).
#   setup.sh install|check|permissions|stop|logs|uninstall   (~/.dotfiles/setup.sh apps runs install + permissions)
#   DRY=1 setup.sh install   print the commands only.  Settings in ~/external/twigly.toml are kept.
set -uo pipefail
APP="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
case "$APP" in *.app) ;; *) APP=/Applications/Twigly.app ;; esac   # run from the repo: the installed app
LINK="$HOME/.local/bin/twigly"
CONF="$HOME/external/twigly.toml"

# ---- shared helpers v1: identical in ~/.dotfiles/setup.sh and every app's setup.sh (setup.sh check compares) ----
ok() { printf '\033[32m  ✔ %s\033[0m\n' "$1"; }
bad() { printf '  \033[31m✘\033[0m %s%s\n' "$1" "${2:+$(printf '  \033[2m→ %s\033[0m' "$2")}"; }
warn() { printf '\033[33m  ! %s\033[0m\n' "$1"; }
dry() { [ "${DRY:-0}" = 1 ]; }
quote() { local c; c="$(printf '%q ' "$@")"; printf '%s' "${c% }"; }
show() { local c; c="$(quote "$@")"; printf '\033[2m  $ %s\033[0m\n' "${c//"$HOME"/\~}" >&2; }
# run CMD...: print the exact command, run it (DRY=1: print only); on failure print it to retry by hand
run() {
    local e
    show "$@"
    dry && return 0
    "$@" && return 0
    e=$?
    printf '\033[31m  ✘ exit %s. Retry by hand:\n    %s\033[0m\n' "$e" "$(quote "$@")" >&2
    return "$e"
}
# try CMD...: like run, but failing is fine (pkill with nothing running, unloading something not loaded)
try() { show "$@"; dry || "$@" >/dev/null 2>&1 || true; }
# ---- end shared helpers ----

install() {
    run mkdir -p "${LINK%/*}" &&
        run ln -sfn "$APP/Contents/Resources/twigly-wt.sh" "$LINK" &&
        run open -g "$APP"
}

check() {
    local n=0
    [ "$(readlink "$LINK")" = "$APP/Contents/Resources/twigly-wt.sh" ] && ok "~/.local/bin/twigly -> $APP" ||
        { bad "~/.local/bin/twigly missing or wrong" "$0 install"; n=1; }
    grep -q '^\[\[repos\]\]' "$CONF" 2>/dev/null && ok "~/external/twigly.toml has repos" ||
        { bad "~/external/twigly.toml has no [[repos]]" "add a repository in Twigly"; n=1; }
    pgrep -qf "$APP/Contents/MacOS/" && ok "running" || { bad "not running" "open -g $APP"; n=1; }
    return "$n"
}

permissions() { :; }   # none needed

stop() { try pkill -f "$APP/Contents/MacOS/"; }

logs() { echo "$HOME/Library/Logs/twigly/twigly.log"; }

uninstall() {
    stop
    [ -L "$LINK" ] && run rm "$LINK"
    [ -e "$APP" ] && run sudo rm -rf "$APP"
    echo "Kept your settings: ~/external/twigly.toml"
}

case "${1:-}" in
    install) install ;;
    check) check ;;
    permissions) permissions ;;
    stop) stop ;;
    logs) logs ;;
    uninstall) uninstall ;;
    *) sed -n '3,5p' "$0" >&2; exit 2 ;;
esac
