#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
HELPER="$SCRIPT_DIR/../scripts/select-priority-pane.sh"
REAL_TMUX="$(command -v tmux)"
TEST_DIR="$(mktemp -d)"
trap 'rm -rf "$TEST_DIR"' EXIT

cat >"$TEST_DIR/tmux" <<'EOF'
#!/usr/bin/env bash
case "${1:-}" in
    display-message)
        printf '%s %s\n' "${TMUX_TEST_ZOOMED:-0}" "${TMUX_TEST_ACTIVE:-%1}"
        ;;
    list-panes)
        printf '%b' "${TMUX_TEST_PANES:-}"
        ;;
    select-pane)
        printf '%s\n' "${3:-}" >>"$TMUX_TEST_SELECTIONS"
        ;;
esac
EOF
chmod +x "$TEST_DIR/tmux"

export PATH="$TEST_DIR:$PATH"
export TMUX_TEST_SELECTIONS="$TEST_DIR/selections"

assert_selection() {
    local expected="$1"
    local panes="$2"
    local actual

    : >"$TMUX_TEST_SELECTIONS"
    TMUX_TEST_PANES="$panes" "$HELPER" '@1' ${TMUX_TEST_HOOK_PANE:+"$TMUX_TEST_HOOK_PANE"}
    actual="$(sed -n '1p' "$TMUX_TEST_SELECTIONS")"
    if [ "$actual" != "$expected" ]; then
        printf 'expected selection %s, got %s\n' "$expected" "${actual:-<none>}" >&2
        exit 1
    fi
}

assert_no_selection() {
    local panes="$1"

    : >"$TMUX_TEST_SELECTIONS"
    TMUX_TEST_PANES="$panes" "$HELPER" '@1' ${TMUX_TEST_HOOK_PANE:+"$TMUX_TEST_HOOK_PANE"}
    if [ -s "$TMUX_TEST_SELECTIONS" ]; then
        printf 'expected no selection, got %s\n' "$(sed -n '1p' "$TMUX_TEST_SELECTIONS")" >&2
        exit 1
    fi
}

assert_selection '%2' $'%1|||0|||1\n%2|||1|||0\n%3|||0|||0\n'
assert_selection '%3' $'%1|||1|||0\n%2|||0|||0\n%3|||1|||1\n'
assert_selection '%1' $'%1|||1|||0\n%2|||0|||1\n%3|||1|||0\n'
assert_no_selection $'%1|||0|||0\n%2|||0|||1\n'
TMUX_TEST_ZOOMED=1 assert_no_selection $'%1|||0|||1\n%2|||1|||0\n%3|||0|||0\n'
# Background hook: skip when the active pane changed after the hook fired.
TMUX_TEST_HOOK_PANE=%1 TMUX_TEST_ACTIVE=%1 assert_selection '%2' $'%1|||0|||1\n%2|||1|||0\n'
TMUX_TEST_HOOK_PANE=%1 TMUX_TEST_ACTIVE=%3 assert_no_selection $'%1|||0|||0\n%2|||1|||0\n%3|||0|||1\n'

# The real hook starts the helper only when a pane in the window has a question.
server() { "$REAL_TMUX" -S "$TEST_DIR/tmux.sock" "$@"; }
trap 'server kill-server 2>/dev/null || true; rm -rf "$TEST_DIR"' EXIT
printf '#!/bin/sh\necho "$1 $2" >>"%s/calls"\n' "$TEST_DIR" >"$TEST_DIR/helper"
chmod +x "$TEST_DIR/helper"
: >"$TEST_DIR/calls"
server -f /dev/null new-session -d -s hook 'sleep 60'
first="$(server display-message -p '#{window_id}')"
asking="$(server split-window -P -F '#{pane_id}' 'sleep 60')"
active="$(server split-window -P -F '#{pane_id}' 'sleep 60')"
second="$(server new-window -P -F '#{window_id}' 'sleep 60')"
sed -n "/^tmux set-hook -g 'after-select-window\[110\]'/,/[^\\\\]\$/p" "$SCRIPT_DIR/../clawtab.tmux" >"$TEST_DIR/hook.sh"
(tmux() { server "$@"; }; priority_pane_script="$TEST_DIR/helper"; source "$TEST_DIR/hook.sh")
server set-option -p -t "$asking" @clawtab-agent-asking 0
server select-window -t "$first"
server select-window -t "$second"
sleep 0.3
[[ ! -s "$TEST_DIR/calls" ]]
server set-option -p -t "$asking" @clawtab-agent-asking 1
server select-window -t "$first"
sleep 0.3
[[ "$(cat "$TEST_DIR/calls")" == "$first $active" ]]

printf 'select-priority-pane tests passed\n'
