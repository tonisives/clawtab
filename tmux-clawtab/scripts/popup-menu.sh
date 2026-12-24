#!/usr/bin/env bash
# ClawTab popup - lazygit-style TUI with box-drawing borders
# Tabs: 1=Home  2=Plugins  3=Secrets  4=Skills
# Navigation: tab/S-tab switch tabs, j/k or up/down scroll, / to search
# Actions: enter to select, space to toggle, esc to close

CURRENT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Pane ID passed via temp file (avoids tmux % escaping issues)
PANE_FILE="$1"
if [ -z "$PANE_FILE" ] || [ ! -f "$PANE_FILE" ]; then
    echo "No pane ID"
    sleep 1
    exit 1
fi
PANE_ID=$(cat "$PANE_FILE")
rm -f "$PANE_FILE"

if [ -z "$PANE_ID" ]; then
    echo "No pane ID"
    sleep 1
    exit 1
fi

SESSION_CACHE_ROOT="${TMPDIR:-/tmp}/clawtab-session-cache"
SESSION_CACHE_FILE=""
SESSION_CACHE_PANE_PID=""
SESSION_CACHE_TMP_FILE=""
USAGE_CACHE_ROOT="${TMPDIR:-/tmp}/clawtab-usage-cache"
USAGE_CACHE_FILE=""
USAGE_CACHE_TMP_FILE=""
ACTION_FILE=""
ACTION_DONE_FILE=""
ACTION_PID=""
ACTION_LOADING=0
ACTION_FORMAT=""

AGENT_LABEL="Unsupported"

set_agent_label() {
    local pane_command="${1:-}"
    AGENT_LABEL="Unsupported"
    if echo "$pane_command" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+$'; then
        AGENT_LABEL="Claude Code"
    elif echo "$pane_command" | grep -qi 'claude'; then
        AGENT_LABEL="Claude Code"
    elif echo "$pane_command" | grep -qi 'codex'; then
        AGENT_LABEL="Codex"
    elif [ "$pane_command" = "hermes" ]; then
        AGENT_LABEL="Hermes"
    elif echo "$pane_command" | grep -qi 'opencode'; then
        AGENT_LABEL="OpenCode"
    elif echo "$pane_command" | grep -qiE 'agy|antigravity'; then
        AGENT_LABEL="Antigravity"
    fi
}

META_FILE=$(mktemp /tmp/clawtab-meta-XXXXXX)
TITLE_FILE=""
trap 'rm -f "$META_FILE" "$TITLE_FILE" "$SESSION_CACHE_TMP_FILE" "$USAGE_CACHE_TMP_FILE" "$ACTION_FILE" "$ACTION_DONE_FILE" "$DATA_PANE_COMMAND_FILE" "$DATA_SKILLS_FILE" "$DATA_SECRETS_FILE" "$DATA_SESSION_FILE" "$DATA_SESSION_DONE_FILE" "$DATA_DONE_FILE" "$USAGE_FILE" "$USAGE_DONE_FILE"' EXIT

# State
TAB=0
TABS=("Home" "Plugins" "Secrets" "Skills")
CURSOR=0
SCROLL=0
SEARCH=""
SEARCHING=0

# Terminal dimensions (avoid LINES/COLUMNS - bash reserves those)
TERM_ROWS=24
TERM_COLS=60

# Multi-select tracking (indices)
declare -a SECRET_SELECTED
declare -a SKILL_SELECTED

# Data arrays
declare -a SKILLS_LIST
declare -a SECRETS_LIST
declare -a PLUGIN_ITEMS
declare -a AGENT_ACTION_IDS
declare -a AGENT_ACTION_AVAILABLE
declare -a AGENT_ACTION_UNAVAILABLE_REASONS
AGENT_ACTIONS_JSON=""

# Filtered indices (populated by apply_filter)
declare -a FILTERED_INDICES

# Load data
load_skills() {
    SKILLS_LIST=()
    SKILL_SELECTED=()
    local skills_file="${1:-}"
    local skills_dir="$HOME/.claude/skills"
    if [ -n "$skills_file" ] && [ -f "$skills_file" ]; then
        while IFS= read -r line; do
            SKILLS_LIST+=("$line")
            SKILL_SELECTED+=(0)
        done < "$skills_file"
    elif [ -d "$skills_dir" ]; then
        while IFS= read -r line; do
            SKILLS_LIST+=("$line")
            SKILL_SELECTED+=(0)
        done < <(ls -1 "$skills_dir" 2>/dev/null)
    fi
}

load_secrets() {
    SECRETS_LIST=()
    SECRET_SELECTED=()
    local secrets_file="${1:-}"
    local raw=""
    if [ -n "$secrets_file" ] && [ -f "$secrets_file" ]; then
        raw=$(<"$secrets_file")
    elif command -v cwt &>/dev/null; then
        raw=$(cwt secrets 2>/dev/null)
    fi
    if [ -n "$raw" ] && [ "$raw" != "No secrets stored" ]; then
        while IFS= read -r line; do
            SECRETS_LIST+=("$line")
            SECRET_SELECTED+=(0)
        done <<< "$raw"
    fi
}

# Apply search filter - populates FILTERED_INDICES
apply_filter() {
    FILTERED_INDICES=()
    local count item lower_search lower_item
    case $TAB in
        1) count=${#PLUGIN_ITEMS[@]} ;;
        2) count=${#SECRETS_LIST[@]} ;;
        3) count=${#SKILLS_LIST[@]} ;;
        *) return ;;
    esac

    lower_search=$(printf '%s' "$SEARCH" | tr '[:upper:]' '[:lower:]')

    for ((i=0; i<count; i++)); do
        if [ $TAB -eq 1 ]; then
            item="${PLUGIN_ITEMS[$i]}"
        elif [ $TAB -eq 2 ]; then
            item="${SECRETS_LIST[$i]}"
        else
            item="${SKILLS_LIST[$i]}"
        fi
        if [ -z "$SEARCH" ]; then
            FILTERED_INDICES+=($i)
        else
            lower_item=$(printf '%s' "$item" | tr '[:upper:]' '[:lower:]')
            if [[ "$lower_item" == *"$lower_search"* ]]; then
                FILTERED_INDICES+=($i)
            fi
        fi
    done
}

# Terminal size
get_size() {
    local sz
    sz=$(stty size 2>/dev/null)
    if [ -n "$sz" ]; then
        TERM_ROWS=${sz%% *}
        TERM_COLS=${sz##* }
    else
        TERM_ROWS=$(tput lines 2>/dev/null || echo 24)
        TERM_COLS=$(tput cols 2>/dev/null || echo 60)
    fi
}

# --- Color palette (256-color, tmux-safe) ---
C_BORDER='\033[38;5;240m'
C_TAB_ACTIVE='\033[1;48;5;31m\033[38;5;255m'
C_TAB_INACTIVE='\033[38;5;245m'
C_SELECTED='\033[48;5;236m\033[1;38;5;48m'
C_NORMAL='\033[38;5;252m'
C_DIM='\033[38;5;242m'
C_STATUS='\033[38;5;245m'
C_SEARCH='\033[38;5;220m'
C_CHECK_ON='\033[38;5;48m'
C_HEADER='\033[1;38;5;75m'
C_RESET='\033[0m'

# --- Box drawing ---
BOX_TL='╭' BOX_TR='╮' BOX_BL='╰' BOX_BR='╯'
BOX_H='─' BOX_V='│' BOX_ML='├' BOX_MR='┤'

# --- Drawing helpers ---
move_to() { printf '\033[%d;%dH' "$1" "$2" >&3; }
clear_line() { printf '\033[2K' >&3; }

# Generate n horizontal box-drawing characters
hfill() {
    local n=$1 i
    for ((i=0; i<n; i++)); do printf '%s' "$BOX_H"; done
}

# Draw left border at start of content row
draw_row_start() {
    move_to "$1" 1
    clear_line
    printf "${C_BORDER}${BOX_V}${C_RESET} " >&3
}

# Draw right border at end of content row
draw_row_end() {
    move_to "$1" "$TERM_COLS"
    printf "${C_BORDER}${BOX_V}${C_RESET}" >&3
}

# Draw an empty bordered row
draw_empty_row() {
    local row=$1 pad=$((TERM_COLS - 2))
    move_to "$row" 1
    printf "\033[2K${C_BORDER}${BOX_V}${C_RESET}%${pad}s${C_BORDER}${BOX_V}${C_RESET}" "" >&3
}

# --- Tab bar (top border) ---
draw_tabs() {
    local label_len=1  # 1 for the dash after corner
    for ((i=0; i<${#TABS[@]}; i++)); do
        if [ $i -gt 0 ]; then label_len=$((label_len + 3)); fi
        label_len=$((label_len + ${#TABS[$i]} + 2))
    done
    label_len=$((label_len + 1))  # trailing space before fill
    local top_meta="${AGENT_LABEL} ${PANE_ID} (yp yank)"
    local meta_len=$((${#top_meta} + 2))
    local fill=$((TERM_COLS - 2 - label_len - meta_len))
    if [ $fill -lt 0 ]; then
        top_meta=""
        meta_len=0
        fill=$((TERM_COLS - 2 - label_len))
    fi
    [ $fill -lt 0 ] && fill=0

    move_to 1 1
    clear_line
    printf "${C_BORDER}%s%s" "$BOX_TL" "$BOX_H" >&3
    for ((i=0; i<${#TABS[@]}; i++)); do
        if [ $i -gt 0 ]; then
            printf "${C_BORDER} | " >&3
        fi
        if [ $i -eq $TAB ]; then
            printf "${C_TAB_ACTIVE} %s ${C_RESET}" "${TABS[$i]}" >&3
        else
            printf "${C_TAB_INACTIVE} %s ${C_RESET}" "${TABS[$i]}" >&3
        fi
    done
    printf "${C_BORDER} %s" "$(hfill $fill)" >&3
    if [ -n "$top_meta" ]; then
        printf "${C_DIM} %s ${C_RESET}" "$top_meta" >&3
    fi
    printf "${C_BORDER}%s${C_RESET}" "$BOX_TR" >&3
}

# --- Status bar (bottom border) ---
draw_status_bar() {
    local text_len=0
    move_to "$TERM_ROWS" 1
    clear_line
    printf "${C_BORDER}${BOX_BL}${BOX_H} " >&3
    case $TAB in
        0|1)
            printf "${C_DIM}up/down${C_RESET}${C_STATUS} navigate  ${C_DIM}enter${C_RESET}${C_STATUS} run${C_RESET}" >&3
            text_len=27
            ;;
        2|3)
            local sel_count=0
            if [ $TAB -eq 2 ]; then
                for s in "${SECRET_SELECTED[@]}"; do [ "$s" = "1" ] && ((sel_count++)); done
            else
                for s in "${SKILL_SELECTED[@]}"; do [ "$s" = "1" ] && ((sel_count++)); done
            fi
            if [ $sel_count -gt 0 ]; then
                local action="fork with secrets"
                [ $TAB -eq 3 ] && action="send skills"
                # "N selected - enter to ACTION"
                printf "${C_CHECK_ON}%d selected${C_RESET}${C_STATUS} - ${C_DIM}enter${C_RESET}${C_STATUS} to %s${C_RESET}" "$sel_count" "$action" >&3
                local num_str="$sel_count"
                # N + " selected - enter to " + action
                text_len=$((${#num_str} + 21 + ${#action}))
            else
                # "space select  / search  enter run" = 33 visible chars
                printf "${C_DIM}space${C_RESET}${C_STATUS} select  ${C_DIM}/${C_RESET}${C_STATUS} search  ${C_DIM}enter${C_RESET}${C_STATUS} run${C_RESET}" >&3
                text_len=33
            fi
            ;;
    esac
    # Total: ╰(1) + ─(1) + space(1) + text + space(1) + fill + ╯(1) = TERM_COLS
    local fill=$((TERM_COLS - 5 - text_len))
    [ $fill -lt 0 ] && fill=0
    printf "${C_BORDER} %s%s${C_RESET}" "$(hfill $fill)" "$BOX_BR" >&3
}

# Draw search bar for plugins, secrets, and skills tabs (row 2)
draw_search_bar() {
    draw_row_start 2
    if [ $SEARCHING -eq 1 ]; then
        printf "${C_SEARCH}/${C_RESET} %s${C_DIM}|${C_RESET}" "$SEARCH" >&3
    elif [ -n "$SEARCH" ]; then
        printf "${C_DIM}/${C_RESET} %s" "$SEARCH" >&3
    else
        printf "${C_DIM}/ search...${C_RESET}" >&3
    fi
    draw_row_end 2
}

# Shortcuts tab items and cursor
SHORTCUT_CURSOR=0
SHORTCUT_ITEMS=("Rename title" "Toggle auto-yes" "Pin across ClawTab" "Fork session" "Move")

append_agent_action() {
    local action_id="$1"
    local title="$2"
    local available="$3"
    local unavailable_reason="${4:-}"

    [ -n "$action_id" ] || return 0
    if [ "$available" = "true" ]; then
        PLUGIN_ITEMS+=("Agent: $title")
        AGENT_ACTION_AVAILABLE+=("true")
        AGENT_ACTION_UNAVAILABLE_REASONS+=("")
    else
        [ -n "$unavailable_reason" ] || unavailable_reason="unavailable"
        PLUGIN_ITEMS+=("Agent: $title [disabled: $unavailable_reason]")
        AGENT_ACTION_AVAILABLE+=("false")
        AGENT_ACTION_UNAVAILABLE_REASONS+=("$unavailable_reason")
    fi
    AGENT_ACTION_IDS+=("$action_id")
}

load_agent_actions() {
    PLUGIN_ITEMS=()
    AGENT_ACTION_IDS=()
    AGENT_ACTION_AVAILABLE=()
    AGENT_ACTION_UNAVAILABLE_REASONS=()
    AGENT_ACTIONS_JSON=""
    local actions_file="${1:-}"
    if [ -z "$actions_file" ]; then
        command -v cwt &>/dev/null || return 0
    fi

    if [ "${ACTION_FORMAT:-}" = "text" ] || { [ -z "${ACTION_FORMAT:-}" ] && ! command -v jq &>/dev/null; }; then
        local action_id title status available unavailable_reason
        while IFS=$'\t' read -r action_id title status; do
            [ -n "$action_id" ] || continue
            if [ "$status" = "available" ]; then
                available="true"
                unavailable_reason=""
            else
                available="false"
                unavailable_reason="${status#unavailable: }"
            fi
            append_agent_action "$action_id" "$title" "$available" "$unavailable_reason"
        done < <(if [ -n "$actions_file" ]; then cat "$actions_file"; else cwt agent actions "$PANE_ID" 2>/dev/null || true; fi)
        return 0
    fi

    local actions_json
    if [ -n "$actions_file" ]; then
        actions_json=$(<"$actions_file")
    else
        actions_json=$(cwt agent actions "$PANE_ID" --json 2>/dev/null) || return 0
    fi
    if ! printf '%s' "$actions_json" | jq -e '.actions | type == "array"' >/dev/null 2>&1; then
        return 0
    fi
    AGENT_ACTIONS_JSON="$actions_json"

    local action_id title available unavailable_reason
    while IFS=$'\t' read -r action_id title available unavailable_reason; do
        append_agent_action "$action_id" "$title" "$available" "$unavailable_reason"
    done < <(
        printf '%s' "$actions_json" |
            jq -r '.actions[]? |
                [(.id // ""), (.title // ""),
                 (if .available == true then "true" else "false" end),
                 (.unavailable_reason // "")] |
                @tsv'
    )
}

start_agent_actions_load() {
    command -v cwt &>/dev/null || return 0
    ACTION_FILE=$(mktemp /tmp/clawtab-actions-XXXXXX)
    ACTION_DONE_FILE="${ACTION_FILE}.done"
    if command -v jq &>/dev/null; then
        ACTION_FORMAT="json"
    else
        ACTION_FORMAT="text"
    fi
    (
        if [ "$ACTION_FORMAT" = "json" ]; then
            cwt agent actions "$PANE_ID" --json > "$ACTION_FILE" 2>/dev/null || true
        else
            cwt agent actions "$PANE_ID" > "$ACTION_FILE" 2>/dev/null || true
        fi
        : > "$ACTION_DONE_FILE"
    ) &
    ACTION_PID=$!
    ACTION_LOADING=1
}

finish_agent_actions_load() {
    [ "$ACTION_LOADING" -eq 1 ] || return 1
    [ -f "$ACTION_DONE_FILE" ] || return 1
    load_agent_actions "$ACTION_FILE"
    ACTION_LOADING=0
    rm -f "$ACTION_FILE" "$ACTION_DONE_FILE"
    ACTION_FILE=""
    ACTION_DONE_FILE=""
    return 0
}

# Session info (loaded once)
SESSION_ID=""
SESSION_PROVIDER=""
SESSION_MODEL=""
SESSION_EFFORT=""
SESSION_DISPLAY_NAME=""
SESSION_FIRST_QUERY=""
SESSION_LAST_QUERY=""
SESSION_STARTED_AT=""
SESSION_RELATIVE_TIME=""
SESSION_ALERT=""
declare -a QUERY_LINES
QUERY_EXCERPT_ROWS_DRAWN=0

# Background data loading for the initial popup render.
DATA_PANE_COMMAND_FILE=""
DATA_SKILLS_FILE=""
DATA_SECRETS_FILE=""
DATA_SESSION_FILE=""
DATA_SESSION_DONE_FILE=""
DATA_DONE_FILE=""
DATA_PID=""
DATA_LOADING=0
DATA_SESSION_APPLIED=0

# Provider usage for the current agent (loaded once when the popup opens)
USAGE_PROVIDER=""
USAGE_TITLE=""
USAGE_SESSION=""
USAGE_WEEK=""
USAGE_WEEK_PERCENT=""
USAGE_WEEK_RESET_AT=""
USAGE_LINE=""
USAGE_FILE=""
USAGE_DONE_FILE=""
USAGE_PID=""
USAGE_LOADING=0
USAGE_STARTED=0

# Agent hook setup is checked once after the pane provider has been resolved.
HOOK_PROMPTED=0

relative_time() {
    local epoch=$1
    local now="${EPOCHSECONDS:-$(date +%s)}"
    local diff=$((now - epoch))
    if [ $diff -lt 60 ]; then
        echo "just now"
    elif [ $diff -lt 3600 ]; then
        local m=$((diff / 60))
        [ $m -eq 1 ] && echo "1m ago" || echo "${m}m ago"
    elif [ $diff -lt 86400 ]; then
        local h=$((diff / 3600))
        [ $h -eq 1 ] && echo "1h ago" || echo "${h}h ago"
    elif [ $diff -lt 604800 ]; then
        local d=$((diff / 86400))
        [ $d -eq 1 ] && echo "1d ago" || echo "${d}d ago"
    else
        local w=$((diff / 604800))
        [ $w -eq 1 ] && echo "1w ago" || echo "${w}w ago"
    fi
}

load_session_info() {
    local session_file="${1:-}"
    local line value epoch="" in_query=0

    SESSION_ID=""
    SESSION_PROVIDER=""
    SESSION_MODEL=""
    SESSION_EFFORT=""
    SESSION_DISPLAY_NAME=""
    SESSION_FIRST_QUERY=""
    SESSION_LAST_QUERY=""
    SESSION_STARTED_AT=""
    SESSION_RELATIVE_TIME=""
    SESSION_ALERT=""

    if [ -n "$session_file" ] && [ -f "$session_file" ]; then
        while IFS= read -r line || [ -n "$line" ]; do
            # Queries come last and can span lines that look like other fields.
            [ "$in_query" -eq 0 ] || [[ "$line" == last_query=* ]] || continue
            value="${line#*=}"
            case "$line" in
                alert=*) SESSION_ALERT="$value" ;;
                session_id=*) SESSION_ID="$value" ;;
                provider=*) SESSION_PROVIDER="$value" ;;
                model_id=*) SESSION_MODEL="${value//[[:cntrl:]]/}" ;;
                agent_effort=*) SESSION_EFFORT="${value//[[:cntrl:]]/}" ;;
                started_at=*) SESSION_STARTED_AT="$value" ;;
                started_epoch=*) epoch="$value" ;;
                display_name=*) SESSION_DISPLAY_NAME="$value" ;;
                first_query=*) SESSION_FIRST_QUERY="$value"; in_query=1 ;;
                last_query=*) SESSION_LAST_QUERY="$value"; in_query=1 ;;
            esac
        done < "$session_file"
        [ -z "$epoch" ] || SESSION_RELATIVE_TIME=$(relative_time "$epoch")
    fi

    case "$SESSION_PROVIDER" in
        codex) AGENT_LABEL="Codex" ;;
        opencode) AGENT_LABEL="OpenCode" ;;
        claude) AGENT_LABEL="Claude Code" ;;
        antigravity) AGENT_LABEL="Antigravity" ;;
        hermes) AGENT_LABEL="Hermes" ;;
    esac
}

prepare_session_cache() {
    local pane_pid cache_key
    pane_pid=$(tmux display-message -t "$PANE_ID" -p '#{pane_pid}' 2>/dev/null || true)
    [ -n "$pane_pid" ] || return 0

    mkdir -p "$SESSION_CACHE_ROOT" 2>/dev/null || return 0
    chmod 700 "$SESSION_CACHE_ROOT" 2>/dev/null || true
    cache_key="${PANE_ID//[^[:alnum:]_.-]/_}"
    SESSION_CACHE_FILE="$SESSION_CACHE_ROOT/$cache_key"
    SESSION_CACHE_PANE_PID="$pane_pid"
}

load_session_cache() {
    [ -n "$SESSION_CACHE_FILE" ] || return 1
    [ -s "$SESSION_CACHE_FILE" ] || return 1

    local raw line cached_pane_pid=""
    raw=$(<"$SESSION_CACHE_FILE")
    while IFS= read -r line; do
        case "$line" in
            pane_pid=*) cached_pane_pid="${line#pane_pid=}"; break ;;
        esac
    done <<< "$raw"

    [ "$cached_pane_pid" = "$SESSION_CACHE_PANE_PID" ] || return 1
    load_session_info "$SESSION_CACHE_FILE"
    return 0
}

cache_session_info() {
    [ -n "$SESSION_CACHE_FILE" ] || return 0
    [ -n "$SESSION_CACHE_PANE_PID" ] || return 0
    [ -s "$DATA_SESSION_FILE" ] || return 0
    SESSION_CACHE_TMP_FILE=$(mktemp "$SESSION_CACHE_FILE.tmp.XXXXXX" 2>/dev/null || true)
    [ -n "$SESSION_CACHE_TMP_FILE" ] || return 0
    {
        printf 'pane_pid=%s\n' "$SESSION_CACHE_PANE_PID"
        cat "$DATA_SESSION_FILE"
    } > "$SESSION_CACHE_TMP_FILE"
    chmod 600 "$SESSION_CACHE_TMP_FILE" 2>/dev/null || true
    mv -f "$SESSION_CACHE_TMP_FILE" "$SESSION_CACHE_FILE"
    SESSION_CACHE_TMP_FILE=""
}

# Word-wrap a text string into QUERY_LINES array for the current terminal width
# Usage: wrap_query_lines [text]  (defaults to SESSION_FIRST_QUERY)
wrap_query_lines() {
    QUERY_LINES=()
    local text="${1:-$SESSION_FIRST_QUERY}"
    [ -z "$text" ] && return
    local max_len=$((TERM_COLS - 8))
    [ $max_len -lt 10 ] && max_len=10
    local query="$text"
    while [ ${#query} -gt 0 ]; do
        if [ ${#query} -le $max_len ]; then
            QUERY_LINES+=("$query")
            break
        fi
        local chunk="${query:0:$max_len}"
        local break_at=$max_len
        local last_space="${chunk% *}"
        if [ ${#last_space} -gt 0 ] && [ ${#last_space} -lt ${#chunk} ]; then
            break_at=${#last_space}
        fi
        QUERY_LINES+=("${query:0:$break_at}")
        query="${query:$break_at}"
        query="${query# }"
    done
}

# Draw the wrapped query in at most max_rows. When it does not fit, preserve
# both ends so the initial request and its trailing constraints remain visible.
draw_query_excerpt() {
    local start_row=$1
    local max_rows=$2
    local total=${#QUERY_LINES[@]}
    local qi head_rows tail_rows max_len text keep

    QUERY_EXCERPT_ROWS_DRAWN=0
    [ $max_rows -le 0 ] && return
    [ $total -eq 0 ] && return

    if [ $total -le $max_rows ]; then
        for ((qi=0; qi<total; qi++)); do
            draw_row_start $((start_row + QUERY_EXCERPT_ROWS_DRAWN))
            printf "${C_NORMAL}  %s${C_RESET}" "${QUERY_LINES[$qi]}" >&3
            draw_row_end $((start_row + QUERY_EXCERPT_ROWS_DRAWN))
            ((QUERY_EXCERPT_ROWS_DRAWN++))
        done
        return
    fi

    max_len=$((TERM_COLS - 8))
    [ $max_len -lt 10 ] && max_len=10

    if [ $max_rows -eq 1 ]; then
        text="${QUERY_LINES[0]} ... ${QUERY_LINES[$((total - 1))]}"
        if [ ${#text} -gt $max_len ]; then
            keep=$(((max_len - 5) / 2))
            text="${text:0:$keep} ... ${text:$(( ${#text} - keep ))}"
        fi
        draw_row_start "$start_row"
        printf "${C_NORMAL}  %s${C_RESET}" "$text" >&3
        draw_row_end "$start_row"
        QUERY_EXCERPT_ROWS_DRAWN=1
        return
    fi

    if [ $max_rows -eq 2 ]; then
        text="${QUERY_LINES[0]}"
        keep=$((max_len - 4))
        [ ${#text} -gt $keep ] && text="${text:0:$keep}"
        draw_row_start "$start_row"
        printf "${C_NORMAL}  %s ...${C_RESET}" "$text" >&3
        draw_row_end "$start_row"

        text="${QUERY_LINES[$((total - 1))]}"
        [ ${#text} -gt $keep ] && text="${text:$(( ${#text} - keep ))}"
        draw_row_start $((start_row + 1))
        printf "${C_NORMAL}  ... %s${C_RESET}" "$text" >&3
        draw_row_end $((start_row + 1))
        QUERY_EXCERPT_ROWS_DRAWN=2
        return
    fi

    head_rows=$((max_rows / 2))
    tail_rows=$((max_rows - head_rows - 1))
    for ((qi=0; qi<head_rows; qi++)); do
        draw_row_start $((start_row + QUERY_EXCERPT_ROWS_DRAWN))
        printf "${C_NORMAL}  %s${C_RESET}" "${QUERY_LINES[$qi]}" >&3
        draw_row_end $((start_row + QUERY_EXCERPT_ROWS_DRAWN))
        ((QUERY_EXCERPT_ROWS_DRAWN++))
    done
    draw_row_start $((start_row + QUERY_EXCERPT_ROWS_DRAWN))
    printf "${C_DIM}  ...${C_RESET}" >&3
    draw_row_end $((start_row + QUERY_EXCERPT_ROWS_DRAWN))
    ((QUERY_EXCERPT_ROWS_DRAWN++))
    for ((qi=total-tail_rows; qi<total; qi++)); do
        draw_row_start $((start_row + QUERY_EXCERPT_ROWS_DRAWN))
        printf "${C_NORMAL}  %s${C_RESET}" "${QUERY_LINES[$qi]}" >&3
        draw_row_end $((start_row + QUERY_EXCERPT_ROWS_DRAWN))
        ((QUERY_EXCERPT_ROWS_DRAWN++))
    done
}

prepare_usage() {
    USAGE_PROVIDER=""
    USAGE_TITLE=""
    USAGE_SESSION=""
    USAGE_WEEK=""
    USAGE_WEEK_PERCENT=""
    USAGE_WEEK_RESET_AT=""
    USAGE_LINE=""

    case "$AGENT_LABEL" in
        Codex)
            USAGE_PROVIDER="codex"
            USAGE_TITLE="codex"
            ;;
        "Claude Code")
            USAGE_PROVIDER="claude"
            USAGE_TITLE="claude"
            ;;
        Antigravity)
            USAGE_PROVIDER="antigravity"
            USAGE_TITLE="antigravity"
            ;;
    esac

    [ -z "$USAGE_PROVIDER" ] && return
    mkdir -p "$USAGE_CACHE_ROOT" 2>/dev/null || true
    chmod 700 "$USAGE_CACHE_ROOT" 2>/dev/null || true
    USAGE_CACHE_FILE="$USAGE_CACHE_ROOT/$USAGE_PROVIDER"
    USAGE_LINE="${USAGE_TITLE} usage..."
}

load_usage_cache() {
    [ -n "$USAGE_CACHE_FILE" ] || return 1
    [ -s "$USAGE_CACHE_FILE" ] || return 1

    local raw line cached_provider=""
    raw=$(<"$USAGE_CACHE_FILE")
    while IFS= read -r line; do
        case "$line" in
            provider=*) cached_provider="${line#provider=}" ;;
            session=*) USAGE_SESSION="${line#session=}" ;;
            week=*) USAGE_WEEK="${line#week=}" ;;
            week_reset_at=*) USAGE_WEEK_RESET_AT="${line#week_reset_at=}" ;;
        esac
    done <<< "$raw"

    if [ "$cached_provider" != "$USAGE_PROVIDER" ]; then
        USAGE_SESSION=""
        USAGE_WEEK=""
        USAGE_WEEK_RESET_AT=""
        return 1
    fi
    USAGE_WEEK_PERCENT=$(usage_percent_value "$USAGE_WEEK")
    if [ -n "$USAGE_SESSION" ] && [ -n "$USAGE_WEEK" ]; then
        USAGE_LINE="${USAGE_TITLE} session $(compact_usage_value "$USAGE_SESSION" 0), week $(compact_usage_value "$USAGE_WEEK" 1)"
        return 0
    fi
    return 1
}

start_usage_load() {
    [ "$USAGE_STARTED" -eq 1 ] && return

    if [ "$AGENT_LABEL" = "Unsupported" ]; then
        local pane_command
        pane_command=$(tmux display-message -t "$PANE_ID" -p '#{pane_current_command}' 2>/dev/null || true)
        set_agent_label "$pane_command"
    fi
    prepare_usage
    [ -z "$USAGE_PROVIDER" ] && return
    USAGE_STARTED=1
    load_usage_cache || true

    if ! command -v cwt &>/dev/null; then
        if [ -z "$USAGE_SESSION" ] || [ -z "$USAGE_WEEK" ]; then
            USAGE_LINE="${USAGE_TITLE} usage unavailable"
        fi
        return
    fi

    USAGE_FILE=$(mktemp /tmp/clawtab-usage-XXXXXX)
    USAGE_DONE_FILE="${USAGE_FILE}.done"
    (
        cwt usage "$USAGE_PROVIDER" > "$USAGE_FILE" 2>/dev/null
        : > "$USAGE_DONE_FILE"
    ) &
    USAGE_PID=$!
    USAGE_LOADING=1
}

compact_usage_value() {
    local value="$1"
    local include_absolute="${2:-1}"
    local percent=""
    local reset=""
    local duration=""
    local absolute=""

    if [[ "$value" == *"% used"* ]]; then
        percent="${value%%\% used*}"
        if [[ "$value" == *,\ reset\ * ]]; then
            reset="${value#*, reset }"
        fi
    elif [[ "$value" == *"% left"* ]]; then
        local left="${value%%\% left*}"
        if [[ "$left" =~ ^[0-9]+$ ]]; then
            percent=$((100 - left))
        fi
        reset="${value#*\% left}"
        reset="${reset# (resets }"
        reset="${reset%)}"
    fi

    if [[ "$reset" == in\ * ]]; then
        reset="${reset#in }"
    fi
    if [[ "$reset" == *"("* ]]; then
        absolute="${reset#*(}"
        absolute="${absolute%)}"
        absolute=$(printf '%s' "$absolute" | tr '[:upper:]' '[:lower:]')
        duration="${reset%% (*}"
    else
        duration="$reset"
    fi
    if [ "$include_absolute" -eq 0 ]; then
        absolute=""
    fi
    if [[ "$duration" == *h* || "$duration" == *d* || "$duration" == *m* ]]; then
        duration="${duration// /}"
    fi

    if [ -z "$percent" ]; then
        printf "%s" "${value:-n/a}"
    elif [ -n "$absolute" ]; then
        printf "%s%% used / %s(%s)" "$percent" "$duration" "$absolute"
    elif [ -n "$duration" ]; then
        printf "%s%% used / %s" "$percent" "$duration"
    else
        printf "%s%% used" "$percent"
    fi
}

usage_percent_value() {
    local value="$1"
    local percent=""

    if [[ "$value" == *"% left"* ]]; then
        local left="${value%%\% left*}"
        if [[ "$left" =~ ^[0-9]+$ ]]; then
            percent=$((100 - left))
        fi
    elif [[ "$value" == *"% remaining"* ]]; then
        local remaining="${value%%\% remaining*}"
        if [[ "$remaining" =~ ^[0-9]+$ ]]; then
            percent=$((100 - remaining))
        fi
    elif [[ "$value" =~ ([0-9]+([.][0-9]+)?)% ]]; then
        percent=$(printf '%.0f' "${BASH_REMATCH[1]}")
    fi

    if [[ "$percent" =~ ^[0-9]+$ ]]; then
        [ "$percent" -gt 100 ] && percent=100
        [ "$percent" -lt 0 ] && percent=0
        printf '%s' "$percent"
    fi
}

week_progress_percent() {
    local reset_at now start elapsed
    reset_at="$USAGE_WEEK_RESET_AT"
    if [[ "$reset_at" =~ ^[0-9]+$ ]] && [ "$reset_at" -gt 0 ]; then
        now=$(date +%s)
        start=$((reset_at - 604800))
        elapsed=$((now - start))
        [ "$elapsed" -lt 0 ] && elapsed=0
        [ "$elapsed" -gt 604800 ] && elapsed=604800
        printf '%s' $((elapsed * 100 / 604800))
        return
    fi

    local day hour minute second
    day=$(date '+%u')
    hour=$(date '+%H')
    minute=$(date '+%M')
    second=$(date '+%S')
    elapsed=$(( (day - 1) * 86400 + hour * 3600 + minute * 60 + second ))
    printf '%s' $((elapsed * 100 / 604800))
}

finish_usage_load() {
    [ "$USAGE_LOADING" -eq 1 ] || return 1
    [ -f "$USAGE_DONE_FILE" ] || return 1

    local raw line
    local live_session=""
    local live_week=""
    local live_week_reset_at=""
    raw=$(<"$USAGE_FILE")
    while IFS= read -r line; do
        case "$line" in
            session=*) live_session="${line#session=}" ;;
            week=*) live_week="${line#week=}" ;;
            week_reset_at=*) live_week_reset_at="${line#week_reset_at=}" ;;
        esac
    done <<< "$raw"

    USAGE_LOADING=0
    rm -f "$USAGE_FILE" "$USAGE_DONE_FILE"

    if [ -n "$live_session" ] && [ -n "$live_week" ]; then
        USAGE_SESSION="$live_session"
        USAGE_WEEK="$live_week"
        USAGE_WEEK_RESET_AT="$live_week_reset_at"
        USAGE_WEEK_PERCENT=$(usage_percent_value "$USAGE_WEEK")
        USAGE_LINE="${USAGE_TITLE} session $(compact_usage_value "$USAGE_SESSION" 0), week $(compact_usage_value "$USAGE_WEEK" 1)"
        cache_usage_snapshot
    elif [ -z "$USAGE_SESSION" ] || [ -z "$USAGE_WEEK" ]; then
        USAGE_LINE="${USAGE_TITLE} usage unavailable"
    fi

    return 0
}

cache_usage_snapshot() {
    [ -n "$USAGE_CACHE_FILE" ] || return 0
    [ -n "$USAGE_SESSION" ] || return 0
    [ -n "$USAGE_WEEK" ] || return 0

    USAGE_CACHE_TMP_FILE=$(mktemp "$USAGE_CACHE_FILE.tmp.XXXXXX" 2>/dev/null || true)
    [ -n "$USAGE_CACHE_TMP_FILE" ] || return 0
    {
        printf 'provider=%s\n' "$USAGE_PROVIDER"
        printf 'session=%s\n' "$USAGE_SESSION"
        printf 'week=%s\n' "$USAGE_WEEK"
        printf 'week_reset_at=%s\n' "$USAGE_WEEK_RESET_AT"
    } > "$USAGE_CACHE_TMP_FILE"
    chmod 600 "$USAGE_CACHE_TMP_FILE" 2>/dev/null || true
    mv -f "$USAGE_CACHE_TMP_FILE" "$USAGE_CACHE_FILE"
    USAGE_CACHE_TMP_FILE=""
}

start_data_load() {
    DATA_PANE_COMMAND_FILE=$(mktemp /tmp/clawtab-data-XXXXXX)
    DATA_SKILLS_FILE="$DATA_PANE_COMMAND_FILE.skills"
    DATA_SECRETS_FILE="$DATA_PANE_COMMAND_FILE.secrets"
    DATA_SESSION_FILE="$DATA_PANE_COMMAND_FILE.session"
    DATA_SESSION_DONE_FILE="$DATA_PANE_COMMAND_FILE.session-done"
    DATA_DONE_FILE="$DATA_PANE_COMMAND_FILE.done"

    (
        (
            tmux display-message -t "$PANE_ID" -p '#{pane_current_command}' 2>/dev/null || true
        ) > "$DATA_PANE_COMMAND_FILE" &

        (
            if [ -d "$HOME/.claude/skills" ]; then
                ls -1 "$HOME/.claude/skills" 2>/dev/null
            fi
        ) > "$DATA_SKILLS_FILE" &

        (
            if command -v cwt &>/dev/null; then
                cwt secrets 2>/dev/null
            fi
        ) > "$DATA_SECRETS_FILE" &

        (
            if command -v cwt &>/dev/null; then
                if ! cwt agent info --fast "$PANE_ID" 2>/dev/null; then
                    cwt agent info "$PANE_ID" 2>/dev/null
                fi
            fi
            : > "$DATA_SESSION_DONE_FILE"
        ) > "$DATA_SESSION_FILE" &

        wait
        : > "$DATA_DONE_FILE"
    ) &
    DATA_PID=$!
    DATA_LOADING=1
}

finish_session_load() {
    [ "$DATA_LOADING" -eq 1 ] || return 1
    [ "$DATA_SESSION_APPLIED" -eq 0 ] || return 1
    [ -f "$DATA_SESSION_DONE_FILE" ] || return 1

    local pane_command=""
    if [ -f "$DATA_PANE_COMMAND_FILE" ]; then
        pane_command=$(<"$DATA_PANE_COMMAND_FILE")
    fi
    set_agent_label "$pane_command"
    if grep -q '^pane_id=' "$DATA_SESSION_FILE" 2>/dev/null; then
        load_session_info "$DATA_SESSION_FILE"
        cache_session_info
    fi
    DATA_SESSION_APPLIED=1
    start_usage_load
    return 0
}

finish_data_load() {
    [ "$DATA_LOADING" -eq 1 ] || return 1
    [ -f "$DATA_DONE_FILE" ] || return 1

    finish_session_load || true
    load_skills "$DATA_SKILLS_FILE"
    load_secrets "$DATA_SECRETS_FILE"

    DATA_LOADING=0
    rm -f "$DATA_PANE_COMMAND_FILE" "$DATA_SKILLS_FILE" "$DATA_SECRETS_FILE" "$DATA_SESSION_FILE" \
        "$DATA_SESSION_DONE_FILE" "$DATA_DONE_FILE"
    return 0
}

prepare_session_cache
load_session_cache || true
start_data_load
start_usage_load

trim_for_row() {
    local text="$1"
    local reserved_cols="${2:-16}"
    local min_len="${3:-10}"
    local max_len=$((TERM_COLS - reserved_cols))
    [ "$max_len" -lt "$min_len" ] && max_len=$min_len
    if [ ${#text} -le "$max_len" ]; then
        printf '%s' "$text"
    elif [ "$max_len" -le 3 ]; then
        printf '%s' "${text:0:$max_len}"
    else
        printf "%s..." "${text:0:$((max_len - 3))}"
    fi
}

draw_section_header() {
    local row=$1
    local label="$2"
    local fill=$((TERM_COLS - 2 - 1 - ${#label} - 2))
    [ $fill -lt 0 ] && fill=0
    move_to $row 1
    clear_line
    printf "${C_BORDER}${BOX_ML}${BOX_H}${C_HEADER} %s ${C_BORDER}%s${BOX_MR}${C_RESET}" "$label" "$(hfill $fill)" >&3
}

draw_session_summary() {
    local row=$1
    local model="$SESSION_MODEL" effort_suffix="" started=""
    local reserved=4 model_cols=0

    if [ -z "$model" ]; then
        model="${SESSION_EFFORT:+Effort: $SESSION_EFFORT}"
    elif [ -n "$SESSION_EFFORT" ]; then
        effort_suffix=" · $SESSION_EFFORT"
    fi
    [ -z "$model" ] || model_cols=$((${#model} + ${#effort_suffix} + 2))

    if [ -n "$SESSION_STARTED_AT" ]; then
        started="Started: $SESSION_STARTED_AT"
        local relative="${SESSION_RELATIVE_TIME:+  ($SESSION_RELATIVE_TIME)}"
        if [ $((${#started} + ${#relative} + model_cols)) -le $((TERM_COLS - 4)) ]; then
            started+="$relative"
        elif [ -n "$SESSION_RELATIVE_TIME" ] && [ $((${#started} + model_cols)) -gt $((TERM_COLS - 4)) ]; then
            started="Started: $SESSION_RELATIVE_TIME"
        fi
        started=$(trim_for_row "$started" 4 0)
        reserved=$((reserved + ${#started} + 2))
    fi

    if [ $((reserved + ${#effort_suffix})) -ge "$TERM_COLS" ]; then
        effort_suffix=""
    fi
    model=$(trim_for_row "$model" "$((reserved + ${#effort_suffix}))" 0)
    draw_row_start "$row"
    printf "${C_NORMAL}%s%s${C_RESET}" "$model" "$effort_suffix" >&3
    if [ -n "$started" ]; then
        move_to "$row" "$((TERM_COLS - ${#started} - 1))"
        printf "${C_DIM}%s${C_RESET}" "$started" >&3
    fi
    draw_row_end "$row"
}

draw_usage_line() {
    local row=$1
    draw_row_start "$row"
    if [ -n "$USAGE_LINE" ]; then
        local line="$USAGE_LINE"
        local max_len=$((TERM_COLS - 4))
        [ $max_len -lt 1 ] && max_len=1
        if [ ${#line} -gt $max_len ]; then
            if [ $max_len -gt 3 ]; then
                line="${line:0:$((max_len - 3))}..."
            else
                line="${line:0:$max_len}"
            fi
        fi
        printf "${C_NORMAL}%s${C_RESET}" "$line" >&3
    fi
    draw_row_end "$row"
}

draw_usage_bar() {
    local row=$1
    local usage="$USAGE_WEEK_PERCENT"
    local pace
    local bar_width
    local usage_pos
    local pace_width
    local i

    [ -n "$usage" ] || return
    pace=$(week_progress_percent)
    bar_width=$((TERM_COLS - 4))
    [ "$bar_width" -lt 10 ] && bar_width=10
    usage_pos=$((usage * (bar_width - 1) / 100))
    pace_width=$((pace * bar_width / 100))

    draw_row_start "$row"
    printf ' ' >&3
    for ((i=0; i<bar_width; i++)); do
        if [ "$i" -eq "$usage_pos" ]; then
            printf "${C_SEARCH}┆${C_RESET}" >&3
        elif [ "$i" -lt "$pace_width" ]; then
            printf "${C_CHECK_ON}━${C_RESET}" >&3
        else
            printf "${C_DIM}─${C_RESET}" >&3
        fi
    done
    draw_row_end "$row"
}

draw_usage_bar_legend() {
    local row=$1
    local pace
    local delta
    local comparison="on pace"
    local basis="calendar week"
    local text

    pace=$(week_progress_percent)
    delta=$((USAGE_WEEK_PERCENT - pace))
    [ -n "$USAGE_WEEK_RESET_AT" ] && basis="reset-based week"

    if [ "$delta" -gt 0 ]; then
        comparison="${delta}% ahead"
    elif [ "$delta" -lt 0 ]; then
        comparison="$((-delta))% behind"
    fi
    text="solid ${basis} ${pace}%  dotted usage ${USAGE_WEEK_PERCENT}%  ${comparison}"
    draw_row_start "$row"
    printf "${C_DIM}%s${C_RESET}" "$(trim_for_row "$text" 4)" >&3
    draw_row_end "$row"
}

hook_provider_for_agent() {
    case "$AGENT_LABEL" in
        "Claude Code") printf 'claude' ;;
        Codex) printf 'codex' ;;
        OpenCode) printf 'opencode' ;;
        Antigravity) printf 'antigravity' ;;
        Hermes) printf 'hermes' ;;
    esac
}

draw_hook_footer() {
    local text="$1"
    local fill=$((TERM_COLS - 5 - ${#text}))
    [ $fill -lt 0 ] && fill=0
    move_to "$TERM_ROWS" 1
    clear_line
    printf "${C_BORDER}${BOX_BL}${BOX_H} ${C_STATUS}%s${C_RESET}${C_BORDER} %s%s${C_RESET}" \
        "$text" "$(hfill "$fill")" "$BOX_BR" >&3
}

draw_hook_screen() {
    local title="$1"
    local first_line="$2"
    local second_line="$3"
    local footer="$4"
    local row

    get_size
    draw_tabs
    draw_section_header 2 "$title"
    for ((row=3; row<TERM_ROWS; row++)); do
        draw_empty_row "$row"
    done
    if [ $TERM_ROWS -gt 4 ]; then
        draw_row_start 4
        printf "${C_NORMAL}%s${C_RESET}" "$(trim_for_row "$first_line")" >&3
        draw_row_end 4
    fi
    if [ -n "$second_line" ] && [ $TERM_ROWS -gt 5 ]; then
        draw_row_start 5
        printf "${C_DIM}%s${C_RESET}" "$(trim_for_row "$second_line")" >&3
        draw_row_end 5
    fi
    draw_hook_footer "$footer"
}

maybe_prompt_hook_install() {
    [ "$HOOK_PROMPTED" -eq 0 ] || return 0
    HOOK_PROMPTED=1

    local provider status action action_label prompt_key result restart_hint confirmed
    provider=$(hook_provider_for_agent)
    [ -n "$provider" ] || return 0
    command -v cwt &>/dev/null || return 0

    status=$(cwt agent hooks status "$provider" 2>/dev/null) || return 0
    if [[ "$status" == *"configured=true"* ]] && [[ "$status" != *"needs_repair=true"* ]]; then
        return 0
    fi

    action="Install"
    action_label="install"
    if [[ "$status" == *"needs_repair=true"* ]]; then
        action="Repair"
        action_label="repair"
    fi
    draw_hook_screen \
        "${action} agent hooks" \
        "${AGENT_LABEL} hooks are not ready. ${action} them now?" \
        "Hooks make activity and permission detection immediate." \
        "enter ${action_label}   n not now"

    confirmed=0
    while IFS= read -rsn1 prompt_key; do
        case "$prompt_key" in
            y|Y|"") confirmed=1; break ;;
            n|N|q|Q|$'\x1b') return 0 ;;
        esac
    done
    [ "$confirmed" -eq 1 ] || return 0

    draw_hook_screen \
        "${action} agent hooks" \
        "${action}ing ${AGENT_LABEL} hooks..." \
        "" \
        "please wait"
    result=$(cwt agent hooks install "$provider" 2>&1) || {
        draw_hook_screen \
            "Hook setup failed" \
            "Could not set up ${AGENT_LABEL} hooks." \
            "Open ClawTab Settings for details or try again." \
            "press any key to continue"
        IFS= read -rsn1 _ || true
        return 0
    }

    if [[ "$result" != *"configured=true"* ]] || [[ "$result" == *"needs_repair=true"* ]]; then
        draw_hook_screen \
            "Hook setup failed" \
            "${AGENT_LABEL} hooks still need repair." \
            "Open ClawTab Settings for details or try again." \
            "press any key to continue"
        IFS= read -rsn1 _ || true
        return 0
    fi

    restart_hint="Restart running ${AGENT_LABEL} sessions to activate hooks."
    if [ "$provider" = "codex" ]; then
        restart_hint="Approve ClawTab in /hooks, then fully relaunch Codex."
    fi
    draw_hook_screen \
        "Agent hooks installed" \
        "${AGENT_LABEL} hooks are configured." \
        "$restart_hint" \
        "press any key to continue"
    IFS= read -rsn1 _ || true
}

# Draw shortcuts (Home) tab
draw_shortcuts() {
    local pane_options row
    pane_options=$'\n'"$(tmux show-options -pt "$PANE_ID" 2>/dev/null)"$'\n'

    draw_empty_row 2
    row=3
    if [ -n "$USAGE_LINE" ]; then
        draw_usage_line "$row"
        ((row++))
        if [ -n "$USAGE_WEEK_PERCENT" ]; then
            draw_usage_bar "$row"
            ((row++))
            draw_usage_bar_legend "$row"
            ((row++))
        fi
        draw_empty_row $row
        ((row++))
    fi
    for ((i=0; i<${#SHORTCUT_ITEMS[@]}; i++)); do
        draw_row_start $row
        local label="${SHORTCUT_ITEMS[$i]}"
        local suffix=""

        # Key hint
        local hint=""
        if [ $i -eq 0 ]; then hint="r / R AI"; fi
        if [ $i -eq 1 ]; then hint="Y"; fi
        if [ $i -eq 2 ]; then hint="p"; fi
        if [ $i -eq 3 ]; then hint="f"; fi
        if [ $i -eq 4 ]; then hint="m"; fi

        if [ $i -eq $SHORTCUT_CURSOR ]; then
            printf "${C_SELECTED} > %s ${C_RESET}" "$label" >&3
        else
            printf "${C_NORMAL}   %s ${C_RESET}" "$label" >&3
        fi

        # Add status info
        if [ $i -eq 1 ]; then
            if [[ "$pane_options" == *$'\n@clawtab-auto-yes 1\n'* ]]; then
                printf " ${C_CHECK_ON}ON${C_RESET}" >&3
            else
                printf " ${C_DIM}OFF${C_RESET}" >&3
            fi
        fi
        if [ $i -eq 2 ]; then
            if [[ "$pane_options" == *$'\n@clawtab-pinned 1\n'* ]]; then
                printf " ${C_CHECK_ON}ON${C_RESET}" >&3
            else
                printf " ${C_DIM}OFF${C_RESET}" >&3
            fi
        fi
        if [ -n "$hint" ]; then
            printf "  ${C_DIM}(%s)${C_RESET}" "$hint" >&3
        fi
        draw_row_end $row
        ((row++))
    done

    draw_empty_row $row
    ((row++))

    if [ -n "$SESSION_ALERT" ]; then
        local alert_size
        alert_size=$(printf '%s\n' "$SESSION_ALERT" | sed -n 's/^Codex session file is \([0-9][0-9]*\) MB.*/↑\1 MB/p')
        draw_section_header $row "Alert${alert_size:+ $alert_size}"
        ((row++))
        wrap_query_lines "$SESSION_ALERT"
        for alert_line in "${QUERY_LINES[@]}"; do
            [ "$row" -ge "$((TERM_ROWS - 2))" ] && break
            draw_row_start $row
            printf "${C_NORMAL}%s${C_RESET}" "$alert_line" >&3
            draw_row_end $row
            ((row++))
        done
        draw_empty_row $row
        ((row++))
    fi

    # Session info
    local session_summary="$SESSION_MODEL$SESSION_EFFORT$SESSION_STARTED_AT"
    if [ -n "$session_summary$SESSION_ID$SESSION_FIRST_QUERY$SESSION_LAST_QUERY" ]; then
        draw_section_header $row "Session"
        ((row++))

        draw_empty_row $row
        ((row++))

        if [ -n "$session_summary" ]; then
            draw_session_summary "$row"
            ((row++))
        fi

        local first_query_lines=0
        local last_query_lines=0
        local first_query_rows=0
        local last_query_rows=0
        local query_rows_available=0
        local query_fixed_rows=0

        if [ -n "$SESSION_FIRST_QUERY" ]; then
            wrap_query_lines "$SESSION_FIRST_QUERY"
            first_query_lines=${#QUERY_LINES[@]}
            ((query_fixed_rows++))
        fi
        if [ -n "$SESSION_LAST_QUERY" ]; then
            wrap_query_lines "$SESSION_LAST_QUERY"
            last_query_lines=${#QUERY_LINES[@]}
            query_fixed_rows=$((query_fixed_rows + 2))
        fi
        [ -n "$SESSION_ID" ] && query_fixed_rows=$((query_fixed_rows + 2))

        # Keep the final content row clear, matching the modal's existing
        # spacing above the bottom status border.
        query_rows_available=$((TERM_ROWS - row - query_fixed_rows - 1))
        [ $query_rows_available -lt 0 ] && query_rows_available=0

        if [ $first_query_lines -gt 0 ] && [ $last_query_lines -gt 0 ]; then
            first_query_rows=$((query_rows_available / 2))
            last_query_rows=$((query_rows_available - first_query_rows))
            if [ $first_query_lines -lt $first_query_rows ]; then
                last_query_rows=$((last_query_rows + first_query_rows - first_query_lines))
                first_query_rows=$first_query_lines
            elif [ $last_query_lines -lt $last_query_rows ]; then
                first_query_rows=$((first_query_rows + last_query_rows - last_query_lines))
                last_query_rows=$last_query_lines
            fi
        elif [ $first_query_lines -gt 0 ]; then
            first_query_rows=$query_rows_available
        else
            last_query_rows=$query_rows_available
        fi

        if [ -n "$SESSION_FIRST_QUERY" ]; then
            draw_row_start $row
            printf "${C_DIM}First query:${C_RESET}" >&3
            draw_row_end $row
            ((row++))

            wrap_query_lines "$SESSION_FIRST_QUERY"
            draw_query_excerpt "$row" "$first_query_rows"
            row=$((row + QUERY_EXCERPT_ROWS_DRAWN))
        fi

        if [ -n "$SESSION_LAST_QUERY" ]; then
            draw_empty_row $row
            ((row++))

            draw_row_start $row
            printf "${C_DIM}Latest query:${C_RESET}" >&3
            draw_row_end $row
            ((row++))

            wrap_query_lines "$SESSION_LAST_QUERY"
            draw_query_excerpt "$row" "$last_query_rows"
            row=$((row + QUERY_EXCERPT_ROWS_DRAWN))
        fi

        if [ -n "$SESSION_ID" ] && [ $row -lt $((TERM_ROWS - 1)) ]; then
            draw_empty_row $row
            ((row++))

            if [ $row -lt $((TERM_ROWS - 1)) ]; then
                draw_row_start $row
                printf "${C_DIM}Session ID:${C_RESET} ${C_NORMAL}%s${C_RESET}  ${C_DIM}(ys yank)${C_RESET}" "$(trim_for_row "$SESSION_ID" 27)" >&3
                draw_row_end $row
                ((row++))
            fi
        fi
    fi

    for ((r=row; r<TERM_ROWS; r++)); do
        draw_empty_row $r
    done
}

# Draw a list tab (secrets or skills)
draw_list() {
    local tab_type=$1  # "secrets" or "skills"
    apply_filter
    local count=${#FILTERED_INDICES[@]}
    local list_start=4

    draw_search_bar
    # Mid-separator between search bar and list
    local sep_fill=$((TERM_COLS - 2))
    move_to 3 1; clear_line
    printf "${C_BORDER}%s%s%s${C_RESET}" "$BOX_ML" "$(hfill $sep_fill)" "$BOX_MR" >&3

    if [ $count -eq 0 ]; then
        draw_row_start $list_start
        if [ -n "$SEARCH" ]; then
            printf "${C_DIM}No matches${C_RESET}" >&3
        elif [ "$tab_type" = "secrets" ]; then
            if ! command -v cwt &>/dev/null; then
                printf "${C_DIM}cwt not found${C_RESET}" >&3
            else
                printf "${C_DIM}No secrets available${C_RESET}" >&3
            fi
        else
            printf "${C_DIM}No skills found in ~/.claude/skills${C_RESET}" >&3
        fi
        draw_row_end $list_start
        for ((r=list_start+1; r<TERM_ROWS; r++)); do
            draw_empty_row $r
        done
        return
    fi

    # List fills from list_start to TERM_ROWS-2 (last content row before bottom border)
    local visible=$((TERM_ROWS - list_start - 1))
    # Reserve 1 row for scroll indicator if items overflow
    if [ $count -gt $visible ]; then
        visible=$((visible - 1))
    fi
    if [ $visible -lt 1 ]; then visible=1; fi

    # Clamp cursor
    if [ $CURSOR -ge $count ]; then CURSOR=$((count - 1)); fi
    if [ $CURSOR -lt 0 ]; then CURSOR=0; fi

    # Adjust scroll
    if [ $CURSOR -lt $SCROLL ]; then
        SCROLL=$CURSOR
    elif [ $CURSOR -ge $((SCROLL + visible)) ]; then
        SCROLL=$((CURSOR - visible + 1))
    fi

    local idx real_idx mark prefix
    for ((i=0; i<visible; i++)); do
        idx=$((SCROLL + i))
        draw_row_start $((list_start + i))
        if [ $idx -ge $count ]; then
            draw_row_end $((list_start + i))
            continue
        fi

        real_idx=${FILTERED_INDICES[$idx]}
        mark=" "

        if [ "$tab_type" = "secrets" ]; then
            [ "${SECRET_SELECTED[$real_idx]}" = "1" ] && mark="x"
            prefix="${SECRETS_LIST[$real_idx]}"
        else
            [ "${SKILL_SELECTED[$real_idx]}" = "1" ] && mark="x"
            prefix="/${SKILLS_LIST[$real_idx]}"
        fi

        if [ $idx -eq $CURSOR ]; then
            if [ "$mark" = "x" ]; then
                printf "${C_SELECTED} > ${C_CHECK_ON}[%s]${C_RESET} ${C_SELECTED}%s${C_RESET}" "$mark" "$prefix" >&3
            else
                printf "${C_SELECTED} > ${C_DIM}[%s]${C_RESET} ${C_SELECTED}%s${C_RESET}" "$mark" "$prefix" >&3
            fi
        else
            if [ "$mark" = "x" ]; then
                printf "${C_NORMAL}   ${C_CHECK_ON}[%s]${C_RESET} ${C_NORMAL}%s${C_RESET}" "$mark" "$prefix" >&3
            else
                printf "${C_NORMAL}   ${C_DIM}[%s]${C_RESET} ${C_NORMAL}%s${C_RESET}" "$mark" "$prefix" >&3
            fi
        fi
        draw_row_end $((list_start + i))
    done

    # Scroll indicator row (only if there are hidden items)
    local next_row=$((list_start + visible))
    if [ $count -gt $visible ]; then
        draw_row_start $next_row
        if [ $SCROLL -gt 0 ] && [ $((SCROLL + visible)) -lt $count ]; then
            printf "${C_DIM}... more above and below ...${C_RESET}" >&3
        elif [ $SCROLL -gt 0 ]; then
            printf "${C_DIM}... more above ...${C_RESET}" >&3
        elif [ $((SCROLL + visible)) -lt $count ]; then
            printf "${C_DIM}... more below ...${C_RESET}" >&3
        fi
        draw_row_end $next_row
        ((next_row++))
    fi

    # Fill gap between list end and bottom border
    for ((r=next_row; r<TERM_ROWS; r++)); do
        draw_empty_row $r
    done
}

draw_secrets() { draw_list "secrets"; }
draw_skills() { draw_list "skills"; }

# Draw the agent plugins for the current pane.
draw_plugins() {
    apply_filter
    local count=${#FILTERED_INDICES[@]}
    local list_start=4

    draw_search_bar
    # Mid-separator between search bar and list
    local sep_fill=$((TERM_COLS - 2))
    move_to 3 1; clear_line
    printf "${C_BORDER}%s%s%s${C_RESET}" "$BOX_ML" "$(hfill $sep_fill)" "$BOX_MR" >&3

    if [ $count -eq 0 ]; then
        draw_row_start $list_start
        if [ -n "$SEARCH" ]; then
            printf "${C_DIM}No matches${C_RESET}" >&3
        elif ! command -v cwt &>/dev/null; then
            printf "${C_DIM}cwt not found${C_RESET}" >&3
        elif [ "$ACTION_LOADING" -eq 1 ]; then
            printf "${C_DIM}Loading plugins...${C_RESET}" >&3
        else
            printf "${C_DIM}No plugins available${C_RESET}" >&3
        fi
        draw_row_end $list_start
        for ((r=list_start+1; r<TERM_ROWS; r++)); do
            draw_empty_row $r
        done
        return
    fi

    # List fills from list_start to TERM_ROWS-2 (last content row before bottom border)
    local visible=$((TERM_ROWS - list_start - 1))
    # Reserve 1 row for scroll indicator if items overflow
    if [ $count -gt $visible ]; then
        visible=$((visible - 1))
    fi
    if [ $visible -lt 1 ]; then visible=1; fi

    # Clamp cursor
    if [ $CURSOR -ge $count ]; then CURSOR=$((count - 1)); fi
    if [ $CURSOR -lt 0 ]; then CURSOR=0; fi

    # Adjust scroll
    if [ $CURSOR -lt $SCROLL ]; then
        SCROLL=$CURSOR
    elif [ $CURSOR -ge $((SCROLL + visible)) ]; then
        SCROLL=$((CURSOR - visible + 1))
    fi

    local idx real_idx prefix
    for ((i=0; i<visible; i++)); do
        idx=$((SCROLL + i))
        draw_row_start $((list_start + i))
        if [ $idx -ge $count ]; then
            draw_row_end $((list_start + i))
            continue
        fi

        real_idx=${FILTERED_INDICES[$idx]}
        prefix="${PLUGIN_ITEMS[$real_idx]}"
        if [ "${AGENT_ACTION_AVAILABLE[$real_idx]:-false}" != "true" ]; then
            if [ $idx -eq $CURSOR ]; then
                printf "${C_SELECTED} > ${C_DIM}%s ${C_RESET}" "$prefix" >&3
            else
                printf "${C_DIM}   %s ${C_RESET}" "$prefix" >&3
            fi
        elif [ $idx -eq $CURSOR ]; then
            printf "${C_SELECTED} > %s ${C_RESET}" "$prefix" >&3
        else
            printf "${C_NORMAL}   %s ${C_RESET}" "$prefix" >&3
        fi
        draw_row_end $((list_start + i))
    done

    # Scroll indicator row (only if there are hidden items)
    local next_row=$((list_start + visible))
    if [ $count -gt $visible ]; then
        draw_row_start $next_row
        if [ $SCROLL -gt 0 ] && [ $((SCROLL + visible)) -lt $count ]; then
            printf "${C_DIM}... more above and below ...${C_RESET}" >&3
        elif [ $SCROLL -gt 0 ]; then
            printf "${C_DIM}... more above ...${C_RESET}" >&3
        elif [ $((SCROLL + visible)) -lt $count ]; then
            printf "${C_DIM}... more below ...${C_RESET}" >&3
        fi
        draw_row_end $next_row
        ((next_row++))
    fi

    # Fill gap between list end and bottom border
    for ((r=next_row; r<TERM_ROWS; r++)); do
        draw_empty_row $r
    done
}

draw_tab_content() {
    case $TAB in
        0) draw_shortcuts ;;
        1) draw_plugins ;;
        2) draw_secrets ;;
        3) draw_skills ;;
    esac
}

# Get filtered item count for current tab
tab_count() {
    case $TAB in
        0) echo 0 ;;
        1|2|3) apply_filter; echo ${#FILTERED_INDICES[@]} ;;
    esac
}

# Resolve pane working directory
resolve_pane_path() {
    pane_path=$(tmux list-panes -t "$PANE_ID" -F '#{pane_id} #{pane_current_path}' 2>/dev/null | grep "^${PANE_ID} " | cut -d' ' -f2-)
}

edit_title() {
    command -v nvim &>/dev/null || return 0
    TITLE_FILE=$(mktemp /tmp/clawtab-title-XXXXXX)
    printf '%s\n' "$SESSION_DISPLAY_NAME" > "$TITLE_FILE"
    tput cnorm 2>/dev/null >&3
    nvim "$TITLE_FILE" </dev/tty >/dev/tty 2>/dev/tty
    tput civis 2>/dev/null >&3

    local title=""
    IFS= read -r title < "$TITLE_FILE" || true
    rm -f "$TITLE_FILE"
    TITLE_FILE=""
    title="${title#"${title%%[![:space:]]*}"}"
    title="${title%"${title##*[![:space:]]}"}"
    if cwt agent rename "$PANE_ID" "$title" >/dev/null 2>&1; then
        SESSION_DISPLAY_NAME="$title"
    fi
}

ai_rename_title() {
    command -v cwt &>/dev/null || return 0
    draw_empty_row 2
    draw_row_start 3
    printf "${C_SEARCH}Generating title...${C_RESET}" >&3
    draw_row_end 3
    local title
    if title=$(cwt agent ai-rename "$PANE_ID" 2>/dev/null); then
        SESSION_DISPLAY_NAME="$title"
    fi
}

toggle_shared_pin() {
    command -v cwt &>/dev/null || return 0
    local current
    current=$(tmux show-option -pqvt "$PANE_ID" @clawtab-pinned)
    if [ "$current" = "1" ]; then
        cwt agent unpin "$PANE_ID" >/dev/null 2>&1
    else
        cwt agent pin "$PANE_ID" >/dev/null 2>&1
    fi
}

select_agent_option() {
    local prompt="$1"
    shift
    local header=""
    if [ "${1:-}" = "--header" ]; then
        header="${2:-}"
        shift 2
    fi
    [ "$#" -gt 0 ] || return 1
    tput cnorm 2>/dev/null >&3
    local -a fzf_args
    fzf_args=("--prompt=$prompt" --reverse --no-info)
    [ -n "$header" ] && fzf_args+=("--header=$header")
    local selected
    selected=$(printf '%s\n' "$@" | fzf "${fzf_args[@]}")
    local result=$?
    tput civis 2>/dev/null >&3
    [ "$result" -eq 0 ] || return 1
    printf '%s' "$selected"
}

agent_action_is_available() {
    local action_id="$1"
    local i
    for ((i=0; i<${#AGENT_ACTION_IDS[@]}; i++)); do
        if [ "${AGENT_ACTION_IDS[$i]}" = "$action_id" ]; then
            [ "${AGENT_ACTION_AVAILABLE[$i]:-false}" = "true" ]
            return
        fi
    done
    return 1
}

agent_value_is_blank() {
    local value="$1"
    [ -z "${value//[[:space:]]/}" ]
}

# Keys are read unbuffered and without echo, so quick typing neither shows up on
# the menu nor waits for Enter. FD 3 is the terminal.
tty_key_input() { stty -echo -icanon <&3 2>/dev/null || true; }
tty_line_input() { stty echo icanon <&3 2>/dev/null || true; }

agent_parameter_prompt() {
    local title="$1"
    local description="$2"
    local placeholder="$3"

    tput cnorm 2>/dev/null >&3
    printf "\r\033[2K${C_HEADER}%s${C_RESET}" "$title" >&3
    if [ -n "$description" ]; then
        printf " ${C_DIM}%s${C_RESET}" "$description" >&3
    fi
    if [ -n "$placeholder" ]; then
        printf " ${C_DIM}[%s]${C_RESET}" "$placeholder" >&3
    fi
    printf " ${C_SEARCH}>${C_RESET} " >&3
}

select_agent_parameter() {
    local title="$1"
    local description="$2"
    local default_value="$3"
    shift 3

    local -a ordered_options
    ordered_options=()
    if [ -n "$default_value" ]; then
        ordered_options+=("$default_value")
    fi

    local option
    for option in "$@"; do
        [ "$option" = "$default_value" ] && continue
        ordered_options+=("$option")
    done

    if [ -n "$description" ]; then
        select_agent_option "$title> " --header "$description" "${ordered_options[@]}"
    else
        select_agent_option "$title> " "${ordered_options[@]}"
    fi
}

collect_agent_parameter() {
    local parameter_json="$1"
    local parameter_input_fd="${2:-}"
    local title description default_value placeholder required kind
    title=$(printf '%s' "$parameter_json" | jq -r '.title // .name // "Parameter"')
    description=$(printf '%s' "$parameter_json" | jq -r '.description // ""')
    default_value=$(printf '%s' "$parameter_json" | jq -r '.default_value // ""')
    placeholder=$(printf '%s' "$parameter_json" | jq -r '.placeholder // ""')
    required=$(printf '%s' "$parameter_json" | jq -r 'if .required == true then "true" else "false" end')
    kind=$(printf '%s' "$parameter_json" | jq -r '.kind // ""')

    local value=""
    local -a options
    options=()

    case "$kind" in
        string)
            agent_parameter_prompt "$title" "$description" "$placeholder"
            tty_line_input
            if [ "$parameter_input_fd" = "4" ]; then
                IFS= read -r value <&4
            elif [ -t 0 ] && [ -r /dev/tty ]; then
                IFS= read -r value </dev/tty
            else
                IFS= read -r value
            fi
            local read_status=$?
            tty_key_input
            tput civis 2>/dev/null >&3
            [ "$read_status" -eq 0 ] || return 1
            if [ -z "$value" ] && [ -n "$default_value" ]; then
                value="$default_value"
            fi
            ;;
        boolean)
            options=("true" "false")
            if ! value=$(select_agent_parameter "$title" "$description" "$default_value" "${options[@]}"); then
                return 1
            fi
            ;;
        choice|model|effort)
            while IFS= read -r option; do
                options+=("$option")
            done < <(printf '%s' "$parameter_json" | jq -r '.options[]?')

            if [ "${#options[@]}" -eq 0 ]; then
                if [ -n "$default_value" ]; then
                    value="$default_value"
                elif [ "$required" = "true" ]; then
                    return 2
                else
                    return 0
                fi
            else
                if ! value=$(select_agent_parameter "$title" "$description" "$default_value" "${options[@]}"); then
                    return 1
                fi
            fi
            ;;
        *)
            return 3
            ;;
    esac

    printf '%s' "$value"
}

run_agent_action_from_menu() {
    local action_id="$1"
    agent_action_is_available "$action_id" || return 0

    if ! command -v jq &>/dev/null; then
        tmux display-message "ClawTab: jq and fzf are required to choose model and effort"
        draw
        return 0
    fi

    if [ -z "$AGENT_ACTIONS_JSON" ]; then
        AGENT_ACTIONS_JSON=$(cwt agent actions "$PANE_ID" --json 2>/dev/null) || {
            draw
            return 0
        }
    fi

    local action_json parameter_count
    action_json=$(printf '%s' "$AGENT_ACTIONS_JSON" | jq -c \
        --arg action_id "$action_id" \
        '[.actions[]? | select(.id == $action_id and .available == true)] | .[0] // empty') || {
        draw
        return 0
    }
    [ -n "$action_json" ] || return 0

    parameter_count=$(printf '%s' "$action_json" | jq -r '(.parameters // []) | length') || {
        draw
        return 0
    }

    local -a run_args
    run_args=("$action_id" "$PANE_ID")
    if [ "$parameter_count" -eq 0 ]; then
        cwt agent action run "${run_args[@]}" >/dev/null 2>&1 || true
        return 1
    fi

    local has_model=0 has_effort=0 picker_count=0 unsupported_kind=0 kind
    while IFS= read -r kind; do
        case "$kind" in
            model) has_model=1; picker_count=$((picker_count + 1)) ;;
            effort) has_effort=1; picker_count=$((picker_count + 1)) ;;
            choice|boolean) picker_count=$((picker_count + 1)) ;;
            string) ;;
            *) unsupported_kind=1 ;;
        esac
    done < <(printf '%s' "$action_json" | jq -r '.parameters[]?.kind // ""')

    if [ "$unsupported_kind" -eq 1 ]; then
        tmux display-message "ClawTab: unsupported action parameter"
        draw
        return 0
    fi

    if [ "$has_model" -eq 1 ] || [ "$has_effort" -eq 1 ]; then
        local missing_model_effort_options
        missing_model_effort_options=$(printf '%s' "$action_json" | jq -r '
            any(.parameters[]?;
                (.kind == "model" or .kind == "effort") and
                ((.options // []) | length == 0) and
                ((.default_value // "") == ""))')
        if [ "$missing_model_effort_options" = "true" ]; then
            tmux display-message "ClawTab: no model and effort options are available"
            draw
            return 0
        fi
    fi

    if [ "$picker_count" -gt 0 ] && ! command -v fzf &>/dev/null; then
        if [ "$has_model" -eq 1 ] || [ "$has_effort" -eq 1 ]; then
            tmux display-message "ClawTab: jq and fzf are required to choose model and effort"
        else
            tmux display-message "ClawTab: fzf is required to choose action parameters"
        fi
        draw
        return 0
    fi

    local parameter_json name title required value parameter_status run_arg
    exec 4<&0
    while IFS= read -r parameter_json; do
        [ -n "$parameter_json" ] || continue
        name=$(printf '%s' "$parameter_json" | jq -r '.name // ""')
        title=$(printf '%s' "$parameter_json" | jq -r '.title // .name // "Parameter"')
        required=$(printf '%s' "$parameter_json" | jq -r 'if .required == true then "true" else "false" end')

        if value=$(collect_agent_parameter "$parameter_json" 4); then
            :
        else
            parameter_status=$?
            case "$parameter_status" in
                2)
                    tmux display-message "ClawTab: no options are available for this action parameter"
                    ;;
                3)
                    tmux display-message "ClawTab: unsupported action parameter"
                    ;;
                4)
                    tmux display-message "ClawTab: required action parameter is missing"
                    ;;
                *)
                    exec 4<&-
                    draw
                    return 0
                    ;;
            esac
            exec 4<&-
            draw
            return 0
        fi

        if [ "$required" = "true" ] && agent_value_is_blank "$value"; then
            tmux display-message "ClawTab: required action parameter is missing"
            exec 4<&-
            draw
            return 0
        fi
        if [ -n "$value" ]; then
            printf -v run_arg '%s=%s' "$name" "$value"
            run_args+=("$run_arg")
        fi
    done < <(printf '%s' "$action_json" | jq -c '.parameters[]?')
    exec 4<&-

    if ! cwt agent action run "${run_args[@]}" >/dev/null 2>&1; then
        if [ "$has_model" -eq 1 ] && [ "$has_effort" -eq 1 ]; then
            tmux display-message "ClawTab: could not start model switch"
        else
            tmux display-message "ClawTab: could not start plugin action"
        fi
        draw
        return 0
    fi
    return 1
}

# Actions
do_enter() {
    local sel_count secret_count
    case $TAB in
        0)
            case $SHORTCUT_CURSOR in
                0)
                    edit_title
                    draw
                    return 0
                    ;;
                1)
                    "$CURRENT_DIR/toggle-auto-yes.sh" "$PANE_ID"
                    draw_shortcuts
                    draw_status_bar
                    return 0
                    ;;
                2)
                    toggle_shared_pin
                    draw_shortcuts
                    draw_status_bar
                    return 0
                    ;;
                3)
                    "$CURRENT_DIR/fork-session.sh" "$PANE_ID"
                    return 1
                    ;;
                4)
                    python3 "$CURRENT_DIR/move.py" "$PANE_ID" >&3
                    printf '\033[?1049h' >&3
                    tput civis 2>/dev/null >&3
                    draw
                    return 0
                    ;;
                *)
                    local action_index=$((SHORTCUT_CURSOR - 5))
                    local action_id="${AGENT_ACTION_IDS[$action_index]:-}"
                    if [ -n "$action_id" ]; then
                        cwt agent action run "$action_id" "$PANE_ID" >/dev/null 2>&1 || true
                        return 1
                    fi
                    ;;
            esac
            return 0
            ;;
        1)
            apply_filter
            if [ ${#FILTERED_INDICES[@]} -gt 0 ]; then
                local plugin_index=${FILTERED_INDICES[$CURSOR]}
                local action_id="${AGENT_ACTION_IDS[$plugin_index]:-}"
                if [ -n "$action_id" ]; then
                    run_agent_action_from_menu "$action_id"
                    return $?
                fi
            fi
            return 0
            ;;
        2|3)
            # Count selected secrets and skills
            sel_count=0
            for s in "${SKILL_SELECTED[@]}"; do [ "$s" = "1" ] && ((sel_count++)); done

            secret_count=0
            for s in "${SECRET_SELECTED[@]}"; do [ "$s" = "1" ] && ((secret_count++)); done

            # Auto-select single filtered result if nothing is selected
            apply_filter
            if [ $sel_count -eq 0 ] && [ $secret_count -eq 0 ] && [ ${#FILTERED_INDICES[@]} -eq 1 ]; then
                local auto_idx=${FILTERED_INDICES[0]}
                if [ $TAB -eq 3 ]; then
                    SKILL_SELECTED[$auto_idx]=1
                    sel_count=1
                elif [ $TAB -eq 2 ]; then
                    SECRET_SELECTED[$auto_idx]=1
                    secret_count=1
                fi
            fi

            # If nothing selected, do nothing
            if [ $sel_count -eq 0 ] && [ $secret_count -eq 0 ]; then return 0; fi

            # Send selected skills (without Enter - let user confirm)
            if [ $sel_count -gt 0 ]; then
                local first_skill=1
                for i in "${!SKILLS_LIST[@]}"; do
                    if [ "${SKILL_SELECTED[$i]}" = "1" ]; then
                        if [ $first_skill -eq 0 ]; then
                            tmux send-keys -t "$PANE_ID" " "
                        fi
                        tmux send-keys -t "$PANE_ID" "/${SKILLS_LIST[$i]}"
                        first_skill=0
                    fi
                done
            fi

            # Fork with selected secrets
            if [ $secret_count -gt 0 ]; then
                resolve_pane_path

                cat > "$META_FILE" << EOF
PANE_ID=$PANE_ID
PANE_PATH=$pane_path
EOF
                for i in "${!SECRETS_LIST[@]}"; do
                    if [ "${SECRET_SELECTED[$i]}" = "1" ]; then
                        echo "${SECRETS_LIST[$i]}" >> "$META_FILE"
                    fi
                done

                # Touch the JSONL by sending "forking" + ESC ESC to make this the most recent session
                tmux send-keys -t "$PANE_ID" "forking" Enter Escape Escape
                sleep 0.3

                tmux run-shell -b "$CURRENT_DIR/fork-with-secrets-exec.sh '$META_FILE'"
                META_FILE="/dev/null"
            fi

            return 1
            ;;
    esac
}

do_space() {
    case $TAB in
        0)
            if [ $SHORTCUT_CURSOR -eq 1 ]; then
                "$CURRENT_DIR/toggle-auto-yes.sh" "$PANE_ID"
                draw_shortcuts
                draw_status_bar
            fi
            ;;
        1)
            # Plugins are activated with Enter and are not multi-selectable.
            ;;
        2)
            apply_filter
            if [ ${#FILTERED_INDICES[@]} -gt 0 ]; then
                real_idx=${FILTERED_INDICES[$CURSOR]}
                if [ "${SECRET_SELECTED[$real_idx]}" = "1" ]; then
                    SECRET_SELECTED[$real_idx]=0
                else
                    SECRET_SELECTED[$real_idx]=1
                fi
                if [ $CURSOR -lt $((${#FILTERED_INDICES[@]} - 1)) ]; then
                    ((CURSOR++))
                fi
            fi
            ;;
        3)
            apply_filter
            if [ ${#FILTERED_INDICES[@]} -gt 0 ]; then
                real_idx=${FILTERED_INDICES[$CURSOR]}
                if [ "${SKILL_SELECTED[$real_idx]}" = "1" ]; then
                    SKILL_SELECTED[$real_idx]=0
                else
                    SKILL_SELECTED[$real_idx]=1
                fi
                if [ $CURSOR -lt $((${#FILTERED_INDICES[@]} - 1)) ]; then
                    ((CURSOR++))
                fi
            fi
            ;;
    esac
}

switch_tab() {
    new_tab=$1
    if [ $new_tab -ne $TAB ]; then
        TAB=$new_tab
        CURSOR=0
        SCROLL=0
        SEARCH=""
        SEARCHING=0
    fi
}

# Main draw
draw() {
    get_size
    draw_tabs
    draw_tab_content
    draw_status_bar
}

# Read the bytes after Escape. A non-zero timeout is required: in bash,
# `read -t 0` only checks whether input is available and does not consume it.
read_escape_key() {
    local k2="" k3=""
    if ! IFS= read -rsn1 -t 0.15 k2; then
        echo "esc"
        return
    fi
    if [ "$k2" != "[" ] && [ "$k2" != "O" ]; then
        echo "unknown"
        return
    fi
    if ! IFS= read -rsn1 -t 0.15 k3; then
        echo "unknown"
        return
    fi
    case "$k3" in
        A) echo "up" ;;
        B) echo "down" ;;
        C) echo "right" ;;
        D) echo "left" ;;
        H) echo "home" ;;
        F) echo "end" ;;
        Z) echo "prev_tab" ;;
        *) echo "unknown" ;;
    esac
}

# Decode the key typed after y.
read_yank_key() {
    case "$1" in
        "s") echo "shortcut_yank_session" ;;
        "p") echo "shortcut_yank_pane" ;;
        $'\x1b') read_escape_key >/dev/null; echo "unknown" ;;
        *) echo "unknown" ;;
    esac
}

# tmux stops drawing while a message is shown. -C keeps the menu updating under
# it, but older versions do not have the flag.
notify() {
    tmux display-message -C "ClawTab: $1" 2>/dev/null || tmux display-message "ClawTab: $1"
}

# Terminals can ignore the tmux clipboard escape (Alacritty with osc52 disabled),
# so on macOS write the clipboard directly too.
yank() {
    local label="$1" value="$2"
    tmux set-buffer -w -- "$value"
    if command -v pbcopy &>/dev/null && ! printf '%s' "$value" | pbcopy; then
        notify "could not copy $label"
        return
    fi
    notify "$label yanked"
}

# The cached ID may belong to an earlier session in this pane, so a quick yank
# waits for the current one.
wait_for_session() {
    local tries=0
    while [ "$DATA_SESSION_APPLIED" -eq 0 ] && ! finish_session_load; do
        [ "$tries" -lt 150 ] || return 1
        tries=$((tries + 1))
        sleep 0.02
    done
}

# Decode a keypress (reads the rest of an escape sequence)
read_key() {
    case "$1" in
        "") echo "enter" ;;
        " ") echo "space" ;;
        $'\t') echo "next_tab" ;;
        $'\x1b') read_escape_key ;;
        "j") echo "down" ;;
        "k") echo "up" ;;
        "q") echo "esc" ;;
        "1") echo "tab1" ;;
        "2") echo "tab2" ;;
        "3") echo "tab3" ;;
        "4") echo "tab4" ;;
        "r") echo "shortcut_r" ;;
        "R") echo "shortcut_ai_rename" ;;
        "Y") echo "shortcut_auto_yes" ;;
        "p") echo "shortcut_pin" ;;
        "y") echo "yank_prefix" ;;
        "f") echo "shortcut_f" ;;
        "m") echo "shortcut_move" ;;
        "/") echo "search" ;;
        $'\x7f') echo "backspace" ;;
        *) echo "char:$1" ;;
    esac
}

# Decode a keypress while in search mode
read_search_key() {
    case "$1" in
        "") echo "enter" ;;
        $'\t') echo "next_tab" ;;
        $'\x1b') read_escape_key ;;
        $'\x7f') echo "backspace" ;;
        *) echo "char:$1" ;;
    esac
}

# FD 3 = real terminal. All drawing goes through FD 3.
# Default stdout goes to /dev/null to suppress stray output.
exec 3>&1 1>/dev/null
tty_key_input

# Hide cursor, enable alternate screen
tput civis 2>/dev/null >&3
printf '\033[?1049h' >&3
trap 'printf "\033[?1049l" >&3; tty_line_input; tput cnorm 2>/dev/null >&3; if [ -n "$ACTION_PID" ]; then kill "$ACTION_PID" 2>/dev/null || true; fi; if [ -n "$DATA_PID" ]; then kill "$DATA_PID" 2>/dev/null || true; fi; if [ -n "$USAGE_PID" ]; then kill "$USAGE_PID" 2>/dev/null || true; fi; rm -f "$META_FILE" "$TITLE_FILE" "$SESSION_CACHE_TMP_FILE" "$USAGE_CACHE_TMP_FILE" "$ACTION_FILE" "$ACTION_DONE_FILE" "$DATA_PANE_COMMAND_FILE" "$DATA_SKILLS_FILE" "$DATA_SECRETS_FILE" "$DATA_SESSION_FILE" "$DATA_SESSION_DONE_FILE" "$DATA_DONE_FILE" "$USAGE_FILE" "$USAGE_DONE_FILE"' EXIT

# Initial draw
draw
start_agent_actions_load

# Event loop
max=0
YANK_PREFIX=0
# Check often while data is loading. Bash 3 only accepts whole seconds.
LOADING_KEY_WAIT=0.05
[ "${BASH_VERSINFO[0]}" -ge 4 ] || LOADING_KEY_WAIT=1
while true; do
    if finish_agent_actions_load; then
        draw_tab_content
    fi
    if finish_session_load; then
        draw_tabs
        draw_tab_content
        draw_status_bar
    fi

    if finish_data_load; then
        maybe_prompt_hook_install
        draw_tabs
        draw_tab_content
        draw_status_bar
    fi

    if finish_usage_load; then
        draw_tabs
        draw_tab_content
        draw_status_bar
    fi

    key_wait=1
    if [ $((ACTION_LOADING + DATA_LOADING + USAGE_LOADING)) -gt 0 ]; then
        key_wait=$LOADING_KEY_WAIT
    fi
    IFS= read -rsn1 -t "$key_wait" key || continue

    if [ $SEARCHING -eq 1 ]; then
        search_key=$(read_search_key "$key")
        case "$search_key" in
            esc)
                SEARCHING=0
                SEARCH=""
                CURSOR=0
                SCROLL=0
                draw
                ;;
            enter)
                SEARCHING=0
                CURSOR=0
                SCROLL=0
                # If exactly 1 result, auto-execute it
                apply_filter
                if [ ${#FILTERED_INDICES[@]} -eq 1 ]; then
                    do_enter || break
                else
                    draw
                fi
                ;;
            backspace)
                if [ -n "$SEARCH" ]; then
                    SEARCH="${SEARCH%?}"
                    CURSOR=0
                    SCROLL=0
                fi
                draw_tab_content
                draw_status_bar
                ;;
            char:*)
                SEARCH+="${search_key#char:}"
                CURSOR=0
                SCROLL=0
                draw_tab_content
                draw_status_bar
                ;;
            up)
                SEARCHING=0
                draw_tab_content
                draw_status_bar
                ;;
            down)
                SEARCHING=0
                draw_tab_content
                draw_status_bar
                ;;
            next_tab)
                SEARCHING=0
                SEARCH=""
                switch_tab $(( (TAB + 1) % 4 ))
                draw
                ;;
            prev_tab)
                SEARCHING=0
                SEARCH=""
                switch_tab $(( (TAB + 3) % 4 ))
                draw
                ;;
        esac
        continue
    fi

    if [ $YANK_PREFIX -eq 1 ]; then
        YANK_PREFIX=0
        local_key=$(read_yank_key "$key")
    else
        local_key=$(read_key "$key")
    fi
    case "$local_key" in
        yank_prefix)
            YANK_PREFIX=1
            ;;
        esc)
            break
            ;;
        tab1) switch_tab 0; draw ;;
        tab2) switch_tab 1; draw ;;
        tab3) switch_tab 2; draw ;;
        tab4) switch_tab 3; draw ;;
        next_tab)
            switch_tab $(( (TAB + 1) % 4 ))
            draw
            ;;
        prev_tab)
            switch_tab $(( (TAB + 3) % 4 ))
            draw
            ;;
        search)
            if [ $TAB -ne 0 ]; then
                SEARCHING=1
                SEARCH=""
                CURSOR=0
                SCROLL=0
                draw_tab_content
                draw_status_bar
            fi
            ;;
        up)
            if [ $TAB -eq 0 ]; then
                if [ $SHORTCUT_CURSOR -gt 0 ]; then
                    ((SHORTCUT_CURSOR--))
                fi
                draw_tabs; draw_shortcuts; draw_status_bar
            else
                apply_filter
                max=${#FILTERED_INDICES[@]}
                if [ $max -gt 0 ]; then
                    if [ $CURSOR -gt 0 ]; then
                        ((CURSOR--))
                    else
                        CURSOR=$((max - 1))
                    fi
                    draw_tab_content
                    draw_status_bar
                fi
            fi
            ;;
        down)
            if [ $TAB -eq 0 ]; then
                max=${#SHORTCUT_ITEMS[@]}
                if [ $SHORTCUT_CURSOR -lt $((max - 1)) ]; then
                    ((SHORTCUT_CURSOR++))
                fi
                draw_tabs; draw_shortcuts; draw_status_bar
            else
                apply_filter
                max=${#FILTERED_INDICES[@]}
                if [ $max -gt 0 ]; then
                    if [ $CURSOR -lt $((max - 1)) ]; then
                        ((CURSOR++))
                    else
                        CURSOR=0
                        SCROLL=0
                    fi
                    draw_tab_content
                    draw_status_bar
                fi
            fi
            ;;
        space)
            do_space
            if [ $TAB -eq 0 ]; then
                draw_tabs
                draw_shortcuts
            else
                draw_tab_content
            fi
            draw_status_bar
            ;;
        enter)
            if ! do_enter; then
                break
            fi
            ;;
        shortcut_r)
            if [ $TAB -eq 0 ]; then
                edit_title
                draw
            fi
            ;;
        shortcut_ai_rename)
            if [ $TAB -eq 0 ]; then
                ai_rename_title
                draw
            fi
            ;;
        shortcut_auto_yes)
            "$CURRENT_DIR/toggle-auto-yes.sh" "$PANE_ID"
            if [ $TAB -eq 0 ]; then draw_shortcuts; draw_status_bar; fi
            ;;
        shortcut_pin)
            toggle_shared_pin
            if [ $TAB -eq 0 ]; then draw_shortcuts; draw_status_bar; fi
            ;;
        shortcut_yank_session)
            session_shown=$DATA_SESSION_APPLIED
            if ! wait_for_session; then
                notify "session ID is still loading"
            elif [ -n "$SESSION_ID" ]; then
                yank "session ID" "$SESSION_ID"
            else
                notify "no session ID available"
            fi
            [ "$session_shown" -eq "$DATA_SESSION_APPLIED" ] || draw
            ;;
        shortcut_yank_pane)
            yank "pane ID" "$PANE_ID"
            ;;
        shortcut_f)
            "$CURRENT_DIR/fork-session.sh" "$PANE_ID"
            break
            ;;
        shortcut_move)
            python3 "$CURRENT_DIR/move.py" "$PANE_ID" >&3
            printf '\033[?1049h' >&3
            tput civis 2>/dev/null >&3
            draw
            ;;
        char:*)
            # Auto-search: typing on secrets/skills tabs enters search mode
            if [ $TAB -ne 0 ]; then
                SEARCHING=1
                SEARCH="${local_key#char:}"
                CURSOR=0
                SCROLL=0
                draw_tab_content
                draw_status_bar
            fi
            ;;
    esac
done
