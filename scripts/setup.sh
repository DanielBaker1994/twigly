#!/usr/bin/env bash
# shellcheck disable=SC2088  # "~/..." in messages is display text
# setup.sh: Twigly's own machine steps; ships as Twigly.app/Contents/Resources/setup.sh (~/.dotfiles/CONVENTIONS.md).
#   /Applications/Twigly.app/Contents/Resources/setup.sh install|check|uninstall   (setup.sh apps runs install)
set -uo pipefail
APP="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
LINK="$HOME/.local/bin/twigly"
CONF="$HOME/external/twigly.toml"

# helpers: same as ~/.dotfiles/setup.sh (run prints the command, and on failure how to retry it)
ok() { printf '\033[32m  ✔ %s\033[0m\n' "$1"; }
bad() { printf '  \033[31m✘\033[0m %s%s\n' "$1" "${2:+$(printf '  \033[2m→ %s\033[0m' "$2")}"; }
quote() { local c; c="$(printf '%q ' "$@")"; printf '%s' "${c% }"; }
show() { local c; c="$(quote "$@")"; printf '\033[2m  $ %s\033[0m\n' "${c//"$HOME"/\~}" >&2; }
run() {
    local e
    show "$@"
    "$@" && return 0
    e=$?
    printf '\033[31m  ✘ exit %s. Retry by hand:\n    %s\033[0m\n' "$e" "$(quote "$@")" >&2
    return "$e"
}
try() { show "$@"; "$@" >/dev/null 2>&1 || true; }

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

uninstall() {
    try pkill -f "$APP/Contents/MacOS/"
    [ -L "$LINK" ] && run rm "$LINK"
    echo "Kept your settings: ~/external/twigly.toml. Remove the app: sudo rm -rf $APP"
}

case "${1:-}" in
    install) install ;;
    check) check ;;
    uninstall) uninstall ;;
    *) sed -n '3,4p' "$0" >&2; exit 2 ;;
esac
