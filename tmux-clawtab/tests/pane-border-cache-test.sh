#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PLUGIN_DIR="$SCRIPT_DIR/.."
TEST_DIR="$(mktemp -d)"
trap 'rm -rf "$TEST_DIR"' EXIT

cat >"$TEST_DIR/tmux" <<'EOF'
#!/usr/bin/env bash
case "$1" in
    display-message)
        printf '@42\n'
        ;;
    list-clients)
        printf '%s\n' "$@" >>"$TEST_TMUX_OPTIONS"
        printf '/dev/test-client\n'
        ;;
    list-panes)
        printf '%s\n' "$@" >>"$TEST_TMUX_OPTIONS"
        printf '%%63|||120\n'
        ;;
    refresh-client)
        printf '%s\n' "$@" >>"$TEST_TMUX_OPTIONS"
        ;;
    show-option)
        if [ "${3:-}" = "pane-border-format" ]; then
            printf '%s\n' "$TEST_BORDER_FORMAT"
        else
            printf '%s\n' "${TEST_WINDOW_FORMAT:-}"
        fi
        ;;
    set-option)
        printf '%s\n' "$@" >>"$TEST_TMUX_OPTIONS"
        ;;
esac
EOF
cat >"$TEST_DIR/helper" <<'EOF'
#!/usr/bin/env bash
if [ "${3:-}" = "--path" ]; then
    printf '/workspace/project\n'
else
    printf '%s\n' "${TEST_HELPER_INFO:-1h ago | holders perf}"
fi
EOF
chmod +x "$TEST_DIR/tmux" "$TEST_DIR/helper"
export PATH="$TEST_DIR:$PATH"
export TEST_TMUX_OPTIONS="$TEST_DIR/options"
export CLAWTAB_PANE_INFO_HELPER="$TEST_DIR/helper"

bash "$PLUGIN_DIR/scripts/pane-border-cache.sh" '%63' 427
grep -Fq '@clawtab-agent-pane-last-action-at' "$TEST_TMUX_OPTIONS"
grep -Fq 'holders perf' "$TEST_TMUX_OPTIONS"
if grep -Fq '1h ago | holders perf' "$TEST_TMUX_OPTIONS"; then exit 1; fi
grep -Fxq '@clawtab-pane-has-info' "$TEST_TMUX_OPTIONS"
grep -Fxq 'refresh-client' "$TEST_TMUX_OPTIONS"
grep -Fxq '/dev/test-client' "$TEST_TMUX_OPTIONS"
grep -Fq '#{==:#{window_id},@42}' "$TEST_TMUX_OPTIONS"
grep -Fq '#{!:#{client_control_mode}}' "$TEST_TMUX_OPTIONS"

# A background window refresh must enumerate the hook's explicit target.
: >"$TEST_TMUX_OPTIONS"
bash "$PLUGIN_DIR/scripts/pane-border-cache.sh" --window '@42'
grep -Fxq '@42' "$TEST_TMUX_OPTIONS"
grep -Fq '@clawtab-agent-pane-last-action-at' "$TEST_TMUX_OPTIONS"
grep -Fxq 'refresh-client' "$TEST_TMUX_OPTIONS"

# All supported helper locations must become pane options, including the
# relocated helper used by existing tmux configurations.
for helper in '~/.config/tmux/clawtab-pane-info.sh' \
    "$HOME/.config/tmux/clawtab-pane-info.sh" \
    '~/.config/tmux/scripts/panes/clawtab-pane-info.sh' \
    "$HOME/.config/tmux/scripts/panes/clawtab-pane-info.sh"; do
    base="#(${helper} '#{pane_id}' '#{pane_width}'"
    export TEST_BORDER_FORMAT="${base} --path) #{?${base} --has-info),${base}),}"
    : >"$TEST_TMUX_OPTIONS"
    bash "$PLUGIN_DIR/clawtab.tmux"
    grep -Fq '#{@clawtab-pane-path}' "$TEST_TMUX_OPTIONS"
    grep -Fq '#{E:@clawtab-pane-info}' "$TEST_TMUX_OPTIONS"
    grep -Fq '#{@clawtab-pane-has-info}' "$TEST_TMUX_OPTIONS"
    grep -Fq '#{@clawtab-daemon-running}' "$TEST_TMUX_OPTIONS"
    grep -Fq '#{@clawtab-agent-title}' "$TEST_TMUX_OPTIONS"
    grep -Fxq 'top' "$TEST_TMUX_OPTIONS"
    grep -Fxq '@clawtab-pane-border-cache-command' "$TEST_TMUX_OPTIONS"
    if grep -Fq '#(' "$TEST_TMUX_OPTIONS"; then
        printf 'pane border still invokes a shell helper: %s\n' "$helper" >&2
        exit 1
    fi
done

# Re-sourcing upgrades existing caches, while editor/helper text keeps literal hashes.
export TEST_BORDER_FORMAT='#{@clawtab-pane-path} #{@clawtab-pane-info}'
: >"$TEST_TMUX_OPTIONS"
bash "$PLUGIN_DIR/clawtab.tmux"
grep -Fq '#{E:@clawtab-pane-info}' "$TEST_TMUX_OPTIONS"
export TEST_HELPER_INFO='file #{literal}.rs'
: >"$TEST_TMUX_OPTIONS"
bash "$PLUGIN_DIR/scripts/pane-border-cache.sh" '%63' 427
grep -Fq 'file ##{literal}.rs#{?#{@clawtab-agent-pane-last-action-at},' "$TEST_TMUX_OPTIONS"
unset TEST_HELPER_INFO

# A border already using the generated title must not get a second label.
export TEST_BORDER_FORMAT='before #{@clawtab-agent-title} after'
: >"$TEST_TMUX_OPTIONS"
bash "$PLUGIN_DIR/clawtab.tmux"
[ "$(grep -o 'clawtab-agent-title' "$TEST_TMUX_OPTIONS" | wc -l | tr -d ' ')" = 1 ]

# Re-sourcing upgrades an existing auto-yes marker in place.
export TEST_BORDER_FORMAT='#[align=right]#{?#{==:#{@clawtab-auto-yes},1},#[fg=green#,bold][Y]#[default],#{?#{||:#{m:*.*.*,#{pane_current_command}},#{||:#{m:*codex*,#{pane_current_command}},#{m:*claude*,#{pane_current_command}}}},#[fg=colour240][y]#[default],}}'
: >"$TEST_TMUX_OPTIONS"
bash "$PLUGIN_DIR/clawtab.tmux"
grep -Fq '#{@clawtab-daemon-running}' "$TEST_TMUX_OPTIONS"
[ "$(grep -o 'clawtab-auto-yes},' "$TEST_TMUX_OPTIONS" | wc -l | tr -d ' ')" = 1 ]

# A user-defined pane border has the same marker inside a larger format.
export TEST_BORDER_FORMAT='before #{?#{==:#{@clawtab-auto-yes},1},[Y],#{?#{m:*codex*,#{pane_current_command}},[y],}} after'
: >"$TEST_TMUX_OPTIONS"
bash "$PLUGIN_DIR/clawtab.tmux"
grep -Fq 'before #{?#{@clawtab-daemon-running},#{?#{==:#{@clawtab-auto-yes-pending},1},#[fg=colour240#,bold][y...]#[default],#{?#{==:#{@clawtab-auto-yes},1},[Y],#{?#{m:*codex*,#{pane_current_command}},[y],}}},} after' "$TEST_TMUX_OPTIONS"

# Loading state is installed once, even after repeated plugin reloads.
grep -Fq '[y...]' "$TEST_TMUX_OPTIONS"
export TEST_BORDER_FORMAT="$(sed -n '/^pane-border-format$/{n;p;}' "$TEST_TMUX_OPTIONS")"
: >"$TEST_TMUX_OPTIONS"
bash "$PLUGIN_DIR/clawtab.tmux"
[ "$(grep -o 'clawtab-auto-yes-pending' "$TEST_TMUX_OPTIONS" | wc -l | tr -d ' ')" = 1 ]

# Reloading upgrades existing alert labels without duplicating the markers.
export TEST_BORDER_FORMAT='#{?#{@clawtab-daemon-running},#{?#{==:#{@clawtab-agent-pane-alert},1},#[fg=colour208#,bold]! Alert #[default],},} #{@clawtab-agent-title}'
export TEST_WINDOW_FORMAT='#{?#{@clawtab-agent-alert},#[fg=colour208#,bold]!#[default],}'
: >"$TEST_TMUX_OPTIONS"
bash "$PLUGIN_DIR/clawtab.tmux"
grep -Fq '@clawtab-agent-pane-working' "$TEST_TMUX_OPTIONS"
grep -Fq '!#{?#{@clawtab-agent-size-mb}, ↑#{@clawtab-agent-size-mb} MB,}' "$TEST_TMUX_OPTIONS"
if grep -Fq '! Alert' "$TEST_TMUX_OPTIONS"; then exit 1; fi
export TEST_BORDER_FORMAT="$(sed -n '/^pane-border-format$/{n;p;}' "$TEST_TMUX_OPTIONS")"
: >"$TEST_TMUX_OPTIONS"
bash "$PLUGIN_DIR/clawtab.tmux"
if grep -Fq '! Alert' "$TEST_TMUX_OPTIONS"; then exit 1; fi
unset TEST_WINDOW_FORMAT

# Exercise the listener's real event decoder without starting a listener.
JQ_BIN="$(command -v jq)"
sed -n '/^snapshot_action_for_event() {/,/^}/p' "$PLUGIN_DIR/scripts/agent-status-listener.sh" >"$TEST_DIR/event-decoder.sh"
source "$TEST_DIR/event-decoder.sh"
action=$(snapshot_action_for_event '{"PaneDisplayNameChanged":{"pane_id":"%63","display_name":"holders perf"}}')
[ "$(printf '%s' "$action" | jq -r '.RefreshPaneBorder')" = '%63' ]
action=$(snapshot_action_for_event '{"PaneDisplayNameChanged":{"pane_id":"%63","display_name":null}}')
[ "$(printf '%s' "$action" | jq -r '.RefreshPaneBorder')" = '%63' ]

printf 'pane-border-cache tests passed\n'
