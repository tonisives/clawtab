#!/usr/bin/env bash
# Ask the ClawTab daemon to refresh pane borders. Editors opened before the
# daemon took over the borders still call this script.
exec tmux wait-for -S clawtab-panes
