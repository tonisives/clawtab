#!/usr/bin/env bash
# Run the ClawTab menu in a native floating tmux pane. Unlike display-popup,
# this overlays its agent pane without locking the rest of the tmux client.

CURRENT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

run_control_pane() {
    local target_pane="$1"
    local pane_file

    pane_file=$(mktemp /tmp/clawtab-pane-XXXXXX)
    trap 'rm -f "$pane_file"' EXIT
    printf '%s\n' "$target_pane" > "$pane_file"
    "$CURRENT_DIR/popup-menu.sh" "$pane_file"
}

if [ "${1:-}" = "--run" ]; then
    run_control_pane "$2"
    exit $?
fi

PANE_ID="$1"
[[ "$PANE_ID" != %* ]] && PANE_ID="%$PANE_ID"

# Print the pane's state on the first line, then every pane with the agent pane
# it controls. Each tmux call delays the menu, so ask for everything at once.
query_pane() {
    tmux display-message -t "$1" -p \
        '#{?pane_id,#{pane_id},-} #{?@clawtab-control-for,#{@clawtab-control-for},-} #{?@clawtab-menu-size,#{@clawtab-menu-size},95} #{pane_left} #{pane_top} #{pane_width} #{pane_height} #{window_zoomed_flag} #{pane_current_path}' \
        \; list-panes -a -F '#{pane_id} #{@clawtab-control-for}' 2>/dev/null
}

read_pane_state() {
    PANE_STATE=$(query_pane "$PANE_ID")
    read -r FOUND_PANE OWNER_PANE MENU_SIZE PANE_X PANE_Y PANE_WIDTH PANE_HEIGHT WINDOW_ZOOMED PANE_PATH \
        <<< "${PANE_STATE%%$'\n'*}"
}

read_pane_state

# Invoking the menu while its floating pane is focused should resolve back to
# the agent pane instead of nesting another floating pane.
if [[ "$OWNER_PANE" == %* ]]; then
    PANE_ID="$OWNER_PANE"
    read_pane_state
fi

if [ "$FOUND_PANE" != "$PANE_ID" ]; then
    tmux display-message "clawtab: pane $PANE_ID no longer exists"
    exit 1
fi

# Toggle the floating pane already attached to this agent pane.
while read -r existing_pane owner_pane; do
    if [ "$owner_pane" = "$PANE_ID" ]; then
        tmux kill-pane -t "$existing_pane"
        exit 0
    fi
done <<< "${PANE_STATE#*$'\n'}"

if ! [[ "$MENU_SIZE" =~ ^[0-9]+$ ]] || [ "$MENU_SIZE" -lt 40 ] || [ "$MENU_SIZE" -gt 100 ]; then
    MENU_SIZE=95
fi

printf -v CONTROL_COMMAND '%q --run %q' "$CURRENT_DIR/control-pane-launcher.sh" "$PANE_ID"

CONTROL_WIDTH=$((PANE_WIDTH * MENU_SIZE / 100))
CONTROL_HEIGHT=$((PANE_HEIGHT * MENU_SIZE / 100))
[ "$CONTROL_WIDTH" -lt 1 ] && CONTROL_WIDTH=1
[ "$CONTROL_HEIGHT" -lt 1 ] && CONTROL_HEIGHT=1

CONTROL_X=$((PANE_X + (PANE_WIDTH - CONTROL_WIDTH) / 2))
CONTROL_Y=$((PANE_Y + (PANE_HEIGHT - CONTROL_HEIGHT) / 2))

# A new pane ends zoom, unless it is always on top.
ON_TOP=()
[ "$WINDOW_ZOOMED" = 1 ] && ON_TOP=(-A)

# The new pane becomes current for the chained commands. Tag it right away so a
# second invocation closes it even while its TUI is still starting.
NEW_PANE=$(tmux new-pane ${ON_TOP[@]+"${ON_TOP[@]}"} -t "$PANE_ID" -c "$PANE_PATH" \
    -x "$CONTROL_WIDTH" -y "$CONTROL_HEIGHT" \
    -X "$CONTROL_X" -Y "$CONTROL_Y" \
    -P -F '#{pane_id}' "$CONTROL_COMMAND" \
    \; set-option -p @clawtab-control-for "$PANE_ID" \
    \; set-option -p remain-on-exit off \
    \; select-pane -T "ClawTab $PANE_ID" 2>/dev/null)

if [ -z "$NEW_PANE" ]; then
    # Native floating panes were added with the new-pane command. Fall back to the
    # original popup on older tmux versions rather than changing the tiled layout.
    if ! tmux list-commands | grep -q '^new-pane '; then
        exec "$CURRENT_DIR/popup-menu-launcher.sh" "$PANE_ID"
    fi
    tmux display-message "clawtab: failed to create floating menu for $PANE_ID"
    exit 1
fi
