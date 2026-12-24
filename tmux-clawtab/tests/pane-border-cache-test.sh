#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PLUGIN_DIR="$SCRIPT_DIR/.."
TEST_DIR="$(mktemp -d)"
trap 'rm -rf "$TEST_DIR"' EXIT

cat >"$TEST_DIR/tmux" <<'EOF'
#!/usr/bin/env bash
case "$1" in
    show-option)
        if [ "${3:-}" = "pane-border-format" ]; then
            printf '%s\n' "$TEST_BORDER_FORMAT"
        else
            printf '%s\n' "${TEST_WINDOW_FORMAT:-}"
        fi
        ;;
    set-option | set-hook)
        printf '%s\n' "$@" >>"$TEST_TMUX_OPTIONS"
        ;;
esac
EOF
# The plugin stops an old listener, which must not reach the one in use.
printf '#!/bin/sh\n' >"$TEST_DIR/pkill"
chmod +x "$TEST_DIR/tmux" "$TEST_DIR/pkill"
export PATH="$TEST_DIR:$PATH"
export TEST_TMUX_OPTIONS="$TEST_DIR/options"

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
    grep -Fxq 'window-layout-changed[100]' "$TEST_TMUX_OPTIONS"
    grep -Fxq 'wait-for -S clawtab-panes' "$TEST_TMUX_OPTIONS"
    if grep -Fq '#(' "$TEST_TMUX_OPTIONS"; then
        printf 'pane border still invokes a shell helper: %s\n' "$helper" >&2
        exit 1
    fi
done

# Re-sourcing upgrades existing caches.
export TEST_BORDER_FORMAT='#{@clawtab-pane-path} #{@clawtab-pane-info}'
: >"$TEST_TMUX_OPTIONS"
bash "$PLUGIN_DIR/clawtab.tmux"
grep -Fq '#{E:@clawtab-pane-info}' "$TEST_TMUX_OPTIONS"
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

printf 'pane-border-cache tests passed\n'
