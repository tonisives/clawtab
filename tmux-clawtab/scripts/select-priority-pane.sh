#!/usr/bin/env bash

# Select a pane with an active question or alert when entering a window.
# Otherwise leave tmux's remembered active pane untouched, as in a zoomed window.
set -u

window_id="${1:-}"
hook_pane="${2:-}"
[ -n "$window_id" ] || exit 0
read -r zoomed active_pane <<EOF
$(tmux display-message -p -t "$window_id" '#{window_zoomed_flag} #{pane_id}' 2>/dev/null)
EOF
[ "${zoomed:-}" = "1" ] && exit 0
# The hook runs in the background. If a pane was selected after it fired
# (a key, a click or a ClawTab focus), keep that choice.
[ -n "$hook_pane" ] && [ "${active_pane:-}" != "$hook_pane" ] && exit 0

target_pane="$({
    tmux list-panes -t "$window_id" \
        -F '#{pane_id}|||#{@clawtab-agent-asking}|||#{pane_active}' \
        2>/dev/null || true
} | awk '
    {
        split($0, field, /\|\|\|/)
    }
    field[2] == "1" && field[3] == "1" {
        active = field[1]
    }
    field[2] == "1" && first == "" {
        first = field[1]
    }
    END {
        if (active != "") print active
        else if (first != "") print first
    }
')"

[ -n "$target_pane" ] || exit 0
tmux select-pane -t "$target_pane" 2>/dev/null || true
