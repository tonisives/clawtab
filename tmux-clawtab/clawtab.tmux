#!/usr/bin/env bash
# ClawTab tmux plugin
#
# Install: add to .tmux.conf:
#   run-shell /path/to/clawtab.tmux
#
# Keybindings:
#   prefix + E   Floating ClawTab menu (auto-yes, secrets, skills)
#   prefix + y   Toggle auto-yes for current pane
#   prefix + o   Open current pane in ClawTab desktop
#   prefix + s   Search skills with fzf and insert /skill-name
#   prefix + f   Fork current Claude Code session into new pane below
#
# Pane title bar (top, right side):
#   [Y] green=on, dim=off - only shown for supported agent panes

CURRENT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Warn if cwt is missing - auto-yes sync silently fails without it.
if ! command -v cwt >/dev/null 2>&1; then
    tmux display-message "clawtab: cwt not in PATH - auto-yes sync disabled. Run 'make cwt-build && make cwt-copy-local'."
fi

# Key bindings (customizable via @clawtab-auto-yes-key, @clawtab-open-key)
auto_yes_key=$(tmux show-option -gqv @clawtab-auto-yes-key)
open_key=$(tmux show-option -gqv @clawtab-open-key)
: "${auto_yes_key:=y}"
: "${open_key:=o}"

skills_key=$(tmux show-option -gqv @clawtab-skills-key)
: "${skills_key:=s}"

fork_key=$(tmux show-option -gqv @clawtab-fork-key)
: "${fork_key:=f}"

menu_key=$(tmux show-option -gqv @clawtab-menu-key)
: "${menu_key:=E}"

sidebar_key=$(tmux show-option -gqv @clawtab-sidebar-key)
: "${sidebar_key:=\`}"

tmux bind-key "$menu_key" run-shell "$CURRENT_DIR/scripts/menu-launcher.sh '#{pane_id}'"
tmux bind-key "$auto_yes_key" run-shell "$CURRENT_DIR/scripts/toggle-auto-yes.sh"
tmux bind-key "$open_key" run-shell "$CURRENT_DIR/scripts/open-clawtab.sh"
tmux bind-key "$skills_key" run-shell "$CURRENT_DIR/scripts/search-skills-launcher.sh '#{pane_id}'"
tmux bind-key "$fork_key" run-shell "$CURRENT_DIR/scripts/fork-session.sh '#{pane_id}'"
tmux bind-key "$sidebar_key" run-shell "$CURRENT_DIR/scripts/sidebar-launcher.sh '#{pane_id}'"

# The daemon publishes agent activity itself. Stop the listener that older
# plugin versions left running in this server.
pkill -f '^bash [^ ]*/scripts/agent-status-listener\.sh' || true

# When entering a window, prefer a pane with an active question. The helper
# intentionally does nothing otherwise, preserving tmux's remembered active
# pane for that window. It runs in the background so a slow helper cannot
# block tmux input; the second argument is the active pane when the hook fired.
# tmux checks for a question itself, so most switches start no process.
priority_pane_script="$CURRENT_DIR/scripts/select-priority-pane.sh"
tmux set-hook -g 'after-select-window[110]' \
    "if-shell -F '#{P:#{?@clawtab-agent-asking,1,}}' { run-shell -b '$priority_pane_script \"#{window_id}\" \"#{P:#{?pane_active,#{pane_id},}}\"' }"

# rename-window disables automatic-rename. Remember explicit renames too,
# including when the chosen name equals the last generated title.
tmux set-hook -g 'after-rename-window[111]' \
    "if-shell -F '#{==:#{@clawtab-title-renaming},1}' 'set-option -wqu @clawtab-title-renaming' 'set-option -wq @clawtab-manual-window-name 1'"

# Append auto-yes indicator to pane-border-format (right-aligned)
# Uses pane option @clawtab-auto-yes for instant toggle feedback (no shell cache delay)
current_border=$(tmux show-option -gqv pane-border-format)
border_cache_enabled=0
rewrite_pane_info_helper() {
    local helper_ref="$1"
    local base_call="#(${helper_ref} '#{pane_id}' '#{pane_width}'"
    local path_call="${base_call} --path)"
    local has_info_call="${base_call} --has-info)"
    local info_call="${base_call})"
    local path_cache='#{@clawtab-pane-path}'
    local has_info_cache='#{@clawtab-pane-has-info}'
    local info_cache='#{E:@clawtab-pane-info}'

    if [[ "$current_border" == *"$base_call"* ]]; then
        current_border="${current_border//$path_call/$path_cache}"
        current_border="${current_border//$has_info_call/$has_info_cache}"
        current_border="${current_border//$info_call/$info_cache}"
        border_cache_enabled=1
    fi
}
rewrite_pane_info_helper "~/.config/tmux/clawtab-pane-info.sh"
rewrite_pane_info_helper "$HOME/.config/tmux/clawtab-pane-info.sh"
rewrite_pane_info_helper "~/.config/tmux/scripts/panes/clawtab-pane-info.sh"
rewrite_pane_info_helper "$HOME/.config/tmux/scripts/panes/clawtab-pane-info.sh"
if [[ "$current_border" == *"@clawtab-pane-path"* && "$current_border" == *"@clawtab-pane-info"* ]]; then
    current_border="${current_border//'#{@clawtab-pane-info}'/'#{E:@clawtab-pane-info}'}"
    border_cache_enabled=1
fi

auto_yes_start='#{?#{==:#{@clawtab-auto-yes},1},'
if [[ "$current_border" != *"clawtab-daemon-running"* &&
      "$current_border" == *"$auto_yes_start"* ]]; then
    border_prefix="${current_border%%"$auto_yes_start"*}"
    border_rest="${current_border:${#border_prefix}}"
    depth=0
    for ((i = 0; i < ${#border_rest}; i++)); do
        if [[ "${border_rest:i:2}" == '#{' ]]; then
            depth=$((depth + 1))
            i=$((i + 1))
        elif [[ "${border_rest:i:1}" == '}' ]]; then
            depth=$((depth - 1))
            if [ "$depth" -eq 0 ]; then
                auto_yes_expression="${border_rest:0:i+1}"
                current_border="${border_prefix}#{?#{@clawtab-daemon-running},${auto_yes_expression},}${border_rest:i+1}"
                break
            fi
        fi
    done
elif [[ "$current_border" != *"clawtab-auto-yes"* ]]; then
    clawtab_part="#[align=right]#{?#{@clawtab-daemon-running},#{?#{==:#{@clawtab-auto-yes},1},#[fg=green#,bold][Y]#[default],#{?#{||:#{m:*.*.*,#{pane_current_command}},#{||:#{m:*codex*,#{pane_current_command}},#{m:*claude*,#{pane_current_command}}}},#[fg=colour240][y]#[default],}},}"
    current_border="${current_border}${clawtab_part}"
fi
# Pending takes precedence over the last confirmed state, including on reload.
if [[ "$current_border" != *"@clawtab-auto-yes-pending"* &&
      "$current_border" == *"$auto_yes_start"* ]]; then
    border_prefix="${current_border%%"$auto_yes_start"*}"
    border_rest="${current_border:${#border_prefix}}"
    depth=0
    for ((i = 0; i < ${#border_rest}; i++)); do
        if [[ "${border_rest:i:2}" == '#{' ]]; then
            depth=$((depth + 1))
            i=$((i + 1))
        elif [[ "${border_rest:i:1}" == '}' ]]; then
            depth=$((depth - 1))
            if [ "$depth" -eq 0 ]; then
                auto_yes_expression="${border_rest:0:i+1}"
                current_border="${border_prefix}#{?#{==:#{@clawtab-auto-yes-pending},1},#[fg=colour240#,bold][y...]#[default],${auto_yes_expression}}${border_rest:i+1}"
                break
            fi
        fi
    done
fi
if [[ "$current_border" != *"@clawtab-agent-title"* ]]; then
    # Rich pane helpers already include the display name in their cached info.
    agent_title='#{?#{@clawtab-pane-has-info},,#{?#{@clawtab-agent-title},#{@clawtab-agent-title} ,}}'
    current_border="${agent_title}${current_border}"
fi
old_alert_border='#{?#{@clawtab-daemon-running},#{?#{==:#{@clawtab-agent-pane-alert},1},#[fg=colour208#,bold]! Alert #[default],},}'
alert_border='#{?#{@clawtab-daemon-running},#{?#{==:#{@clawtab-agent-pane-alert},1},#[fg=colour208#,bold]! Alert#{?#{@clawtab-agent-pane-size-mb}, ↑#{@clawtab-agent-pane-size-mb} MB,} #[default],},}'
# Remove older leading state labels when upgrading an existing server.
current_border="${current_border/"$old_alert_border"/}"
current_border="${current_border/"$alert_border"/}"
old_pane_activity='#{?#{@clawtab-daemon-running},#{?#{==:#{@clawtab-agent-pane-present},1},#{?#{==:#{@clawtab-agent-pane-alert},1},,#{?#{==:#{@clawtab-agent-asking},1},#[fg=yellow#,bold]Waiting #[default],#{?#{==:#{@clawtab-agent-pane-working},1},#[fg=cyan#,bold]Working #[default],#[fg=green]Idle #[default]}}},},}'
current_border="${current_border/"$old_pane_activity"/}"
right_pane_activity='#{?#{@clawtab-daemon-running},#{?#{==:#{@clawtab-agent-pane-present},1},#[align=right] #{?#{==:#{@clawtab-agent-pane-alert},1},#[fg=colour208#,bold]!,#{?#{==:#{@clawtab-agent-asking},1},#[fg=yellow#,bold]!,#{?#{==:#{@clawtab-agent-pane-working},1},#[fg=cyan#,bold]*,#[fg=green#,bold]✓}}}#[default],},}'
current_border="${current_border/"$right_pane_activity"/}"
previous_pane_activity='#{?#{@clawtab-daemon-running},#{?#{==:#{@clawtab-agent-pane-present},1}, #{?#{==:#{@clawtab-agent-pane-alert},1},#[fg=colour208#,bold]!,#{?#{==:#{@clawtab-agent-asking},1},#[fg=yellow#,bold]!,#{?#{==:#{@clawtab-agent-pane-working},1},#[fg=cyan#,bold]*,#[fg=green#,bold]✓}}}#[default],},}'
# Background work shows a dotted circle, or & in a client without UTF-8.
pane_activity='#{?#{@clawtab-daemon-running},#{?#{==:#{@clawtab-agent-pane-present},1}, #{?#{==:#{@clawtab-agent-pane-alert},1},#[fg=colour208#,bold]!,#{?#{==:#{@clawtab-agent-asking},1},#[fg=yellow#,bold]!,#{?#{==:#{@clawtab-agent-pane-working},1},#[fg=cyan#,bold]*,#{?#{==:#{@clawtab-agent-pane-background},1},#[fg=cyan#,bold]#{?client_utf8,◌,&},#[fg=green#,bold]✓}}}}#[default],},}'
current_border="${current_border/"$previous_pane_activity"/"$pane_activity"}"
# Keep title, activity age and state together in the centered information group.
info_slot='#{E:@clawtab-pane-info}'
center_slot="${info_slot}${pane_activity}"
current_border="${current_border/"$center_slot"/"$info_slot"}"
if [[ "$current_border" == *"$info_slot"* ]]; then
    current_border="${current_border/"$info_slot"/"$center_slot"}"
else
    fallback_slot='#{@clawtab-agent-title}'
    fallback_center="#[align=centre]${fallback_slot}${pane_activity}"
    if [[ "$current_border" != *"$fallback_center"* ]]; then
        current_border="${current_border/"$fallback_slot"/"$fallback_center"}"
    fi
fi
tmux set-option -g pane-border-format "$current_border"
tmux set-option -g pane-border-status top

if [ "$border_cache_enabled" -eq 1 ]; then
    # The daemon fills the border options while this one is set. Hooks signal it
    # inside tmux, without starting a process.
    tmux set-option -gq @clawtab-pane-border-cache-command \
        "$(printf '%q' "$CURRENT_DIR/scripts/pane-border-cache.sh")"
    for border_hook in after-new-window after-split-window window-layout-changed; do
        tmux set-hook -g "$border_hook[100]" 'wait-for -S clawtab-panes'
    done
    # Older versions also ran a script on every focus change.
    tmux set-hook -gu 'pane-focus-in[100]'
    tmux set-hook -gu 'after-select-window[100]'
else
    tmux set-option -gqu @clawtab-pane-border-cache-command
fi

# Append activity indicators without replacing a user's existing window
# formats. The custom window options are updated by the daemon.
# Keep the old spinner format only for upgrading already-running tmux servers.
spinner_command=$(printf '%q' "$CURRENT_DIR/scripts/agent-spinner.sh")
clawtab_question_part="#{?#{@clawtab-agent-question},#[fg=yellow#,bold]!#[default],}"
previous_clawtab_working_part="#{?#{@clawtab-agent-working},#{?#{@clawtab-agent-question}, ,}#[fg=cyan#,bold]*#[default],}"
# Alternates on each timed status refresh. That redraws only the status line, so it
# needs no process and no shorter status-interval. Borders have no such refresh.
clawtab_working_icon='#{?#{&&:#{client_utf8},#{e|m:#{e|/:#{T:#{l:%s}},#{status-interval}},2}},✻,*}'
clawtab_working_part="#{?#{@clawtab-agent-working},#{?#{@clawtab-agent-question}, ,}#[fg=cyan#,bold]${clawtab_working_icon}#[default],}"
previous_clawtab_check_part="#{?#{@clawtab-agent-present},#{?#{@clawtab-agent-question},,#{?#{@clawtab-agent-working},,#[fg=green#,bold]✓#[default]}},}"
clawtab_check_part="#{?#{@clawtab-agent-present},#{?#{@clawtab-agent-question},,#{?#{@clawtab-agent-working},,#{?#{==:#{@clawtab-agent-background},1},#[fg=cyan#,bold]#{?client_utf8,◌,&},#[fg=green#,bold]✓}#[default]}},}"
clawtab_activity_prefix="#{?#{||:#{@clawtab-agent-question},#{||:#{@clawtab-agent-working},#{@clawtab-agent-present}}}, ,}"
old_clawtab_activity_core="${clawtab_question_part}${clawtab_working_part}${clawtab_check_part}"
old_clawtab_activity_part="${clawtab_activity_prefix}${old_clawtab_activity_core}"
previous_clawtab_activity_core="#{?#{@clawtab-daemon-running},${old_clawtab_activity_core},}"
previous_static_activity_part="#{?#{@clawtab-daemon-running},${old_clawtab_activity_part},}"
old_clawtab_alert_part="#{?#{@clawtab-agent-alert},#[fg=colour208#,bold]!#[default],}"
clawtab_alert_part="#{?#{@clawtab-agent-alert},#[fg=colour208#,bold]!#{?#{@clawtab-agent-size-mb}, ↑#{@clawtab-agent-size-mb} MB,}#[default],}"
clawtab_current_activity_core="${clawtab_alert_part}#{?#{@clawtab-agent-alert},#{?#{||:#{@clawtab-agent-question},#{@clawtab-agent-working}}, ,},}${clawtab_question_part}${clawtab_working_part}#{?#{@clawtab-agent-alert},,${clawtab_check_part}}"
clawtab_activity_core="#{?#{@clawtab-daemon-running},${clawtab_current_activity_core},}"
clawtab_activity_part="#{?#{@clawtab-daemon-running},${clawtab_activity_prefix}${clawtab_current_activity_core},}"
animated_clawtab_working_part="#{?#{@clawtab-agent-working},#{?#{@clawtab-agent-question}, ,}#[fg=cyan]#(${spinner_command})#[default],}"
animated_clawtab_activity_core="${clawtab_question_part}${animated_clawtab_working_part}${clawtab_check_part}"
previous_clawtab_activity_part="#{?#{@clawtab-agent-question}, #[fg=yellow#,bold]!#[default],}#{?#{@clawtab-agent-working}, #[fg=cyan]#(${spinner_command})#[default],}#{?#{@clawtab-agent-present}, #[fg=green#,bold]✓#[default],}"
legacy_clawtab_activity_part="#{?#{@clawtab-agent-question},#[fg=red#,bold]!#[default],#{?#{@clawtab-agent-working},#[fg=cyan]#(${spinner_command})#[default],#{?#{@clawtab-agent-present},#[fg=green#,bold]✓#[default],}}}"
legacy_clawtab_basic_part="#{?#{@clawtab-agent-question},#[fg=red#,bold]!#[default],}#{?#{@clawtab-agent-working},#[fg=cyan]#(${spinner_command})#[default],}"
had_animated_activity=0

activity_part_for_format() {
    local format="$1"
    if [[ "$format" == *" " ]]; then
        printf '%s' "$clawtab_activity_core"
    else
        printf '%s' "$clawtab_activity_part"
    fi
}

append_activity_format() {
    local option_name="$1"
    local current_format
    local base_format
    local activity_part
    current_format=$(tmux show-option -gqv "$option_name")

    # Upgrade the alert marker in place before checking for existing indicators.
    if [[ "$current_format" == *"$old_clawtab_alert_part"* ]]; then
        current_format="${current_format/"$old_clawtab_alert_part"/"$clawtab_alert_part"}"
        tmux set-option -g "$option_name" "$current_format"
    fi

    # Older formats have a still working marker, and a check during background work.
    if [[ "$current_format" == *"$previous_clawtab_working_part"* ]]; then
        current_format="${current_format/"$previous_clawtab_working_part"/"$clawtab_working_part"}"
        tmux set-option -g "$option_name" "$current_format"
    fi
    if [[ "$current_format" == *"$previous_clawtab_check_part"* ]]; then
        current_format="${current_format/"$previous_clawtab_check_part"/"$clawtab_check_part"}"
        tmux set-option -g "$option_name" "$current_format"
    fi

    # Do not append the current indicators more than once when the plugin is
    # reloaded.
    if [[ "$current_format" == *"$clawtab_activity_core"* ]]; then
        return
    fi
    if [[ "$current_format" == *"$clawtab_activity_part"* ]]; then
        return
    fi

    if [[ "$current_format" == *"$previous_static_activity_part"* ]]; then
        tmux set-option -g "$option_name" "${current_format/"$previous_static_activity_part"/"$clawtab_activity_part"}"
        return
    fi
    if [[ "$current_format" == *"$previous_clawtab_activity_core"* ]]; then
        tmux set-option -g "$option_name" "${current_format/"$previous_clawtab_activity_core"/"$clawtab_activity_core"}"
        return
    fi

    if [[ "$current_format" == *"$old_clawtab_activity_part"* ]]; then
        current_format="${current_format/"$old_clawtab_activity_part"/"$clawtab_activity_part"}"
        tmux set-option -g "$option_name" "$current_format"
        return
    fi
    if [[ "$current_format" == *"$old_clawtab_activity_core"* ]]; then
        current_format="${current_format/"$old_clawtab_activity_core"/"$clawtab_activity_core"}"
        tmux set-option -g "$option_name" "$current_format"
        return
    fi

    if [[ "$current_format" == *"$animated_clawtab_activity_core"* ]]; then
        current_format="${current_format/"$animated_clawtab_activity_core"/"$clawtab_activity_core"}"
        tmux set-option -g "$option_name" "$current_format"
        had_animated_activity=1
        return
    fi

    if [[ "$current_format" == *"$previous_clawtab_activity_part"* ]]; then
        base_format="${current_format/"$previous_clawtab_activity_part"/}"
        activity_part="$(activity_part_for_format "$base_format")"
        tmux set-option -g "$option_name" "${base_format}${activity_part}"
        had_animated_activity=1
        return
    fi

    # Upgrade the previous indicator format in place so color and padding
    # changes also reach an already-running tmux server.
    if [[ "$current_format" == *"$legacy_clawtab_activity_part"* ]]; then
        base_format="${current_format/"$legacy_clawtab_activity_part"/}"
        activity_part="$(activity_part_for_format "$base_format")"
        tmux set-option -g "$option_name" "${base_format}${activity_part}"
        had_animated_activity=1
        return
    fi
    if [[ "$current_format" == *"$legacy_clawtab_basic_part"* ]]; then
        base_format="${current_format/"$legacy_clawtab_basic_part"/}"
        activity_part="$(activity_part_for_format "$base_format")"
        tmux set-option -g "$option_name" "${base_format}${activity_part}"
        had_animated_activity=1
        return
    fi

    # Upgrade a status format installed by an older plugin version without
    # duplicating its ! and spinner indicators.
    if [[ "$current_format" == *"clawtab-agent-question"* && "$current_format" == *"clawtab-agent-working"* ]]; then
        activity_part="$(activity_part_for_format "$current_format")"
        tmux set-option -g "$option_name" "${current_format}${activity_part}"
    else
        activity_part="$(activity_part_for_format "$current_format")"
        tmux set-option -g "$option_name" "${current_format}${activity_part}"
    fi
}

append_activity_format window-status-format
append_activity_format window-status-current-format

# Remove the old focus stamps; the sessions picker owns focus history.
for focus_hook in after-select-window client-session-changed client-attached; do
    tmux set-hook -gu "$focus_hook[112]"
done

# Retain this expression only to upgrade already-running status formats.
visit_time='#{?#{@clawtab-window-visited-at},#{@clawtab-window-visited-at},#{window_activity}}'
visit_age="#{e|-:#{T:#{l:%s}},${visit_time}}"
visit_color="#{?#{e|<:${visit_age},3600},#a7c88d,#{?#{e|<:${visit_age},86400},#e5c07b,#e88b8b}}"
visit_label="#{?#{e|<:${visit_age},60},jn,#{?#{e|<:${visit_age},3600},#{e|/:${visit_age},60}m,#{?#{e|<:${visit_age},86400},#{e|/:${visit_age},3600}h,#{e|/:${visit_age},86400}d}}}"
visit_part="#[fg=${visit_color}]${visit_label}#[default]"


action_age='#{e|-:#{T:#{l:%s}},#{@clawtab-agent-last-action-at}}'
action_color="#{?#{e|<:${action_age},3600},#a7c88d,#{?#{e|<:${action_age},86400},#e5c07b,#e88b8b}}"
action_label="#{?#{e|<:${action_age},60},jn,#{?#{e|<:${action_age},3600},#{e|/:${action_age},60}m,#{?#{e|<:${action_age},86400},#{e|/:${action_age},3600}h,#{e|/:${action_age},86400}d}}}"
action_part="#{?#{@clawtab-agent-last-action-at},#[fg=${action_color}]${action_label}#[default],}"

append_action_format() {
    local option_name="$1"
    local current_format replacement
    current_format=$(tmux show-option -gqv "$option_name")
    if [[ "$current_format" == *'@clawtab-agent-last-action-at'* ]]; then
        return
    fi
    if [[ "$current_format" == *"$visit_part"* ]]; then
        current_format="${current_format/"$visit_part"/"$action_part"}"
    elif [[ "$current_format" == *"$clawtab_activity_part"* ]]; then
        replacement="#{?#{@clawtab-agent-last-action-at}, ${action_part},}${clawtab_activity_part}"
        current_format="${current_format/"$clawtab_activity_part"/"$replacement"}"
    elif [[ "$current_format" == *"$clawtab_activity_core"* ]]; then
        replacement="${action_part}${clawtab_activity_part}"
        current_format="${current_format/"$clawtab_activity_core"/"$replacement"}"
    fi
    tmux set-option -g "$option_name" "$current_format"
}

append_action_format window-status-format
append_action_format window-status-current-format

# Older plugin versions forced a one-second status refresh to animate the
# working marker. Restore tmux's default only when this load upgraded one of
# those animated formats, so a user's explicit interval remains untouched.
if [ "$had_animated_activity" -eq 1 ] && [ "$(tmux show-option -gqv status-interval)" = "1" ]; then
    tmux set-option -g status-interval 15
fi

# Note: MouseDown1Border would conflict with drag-to-resize, so no border click binding.
# Use prefix + y (or configured key) to toggle auto-yes.
