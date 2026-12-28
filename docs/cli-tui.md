# CLI & TUI

Starting with the next release, `cwt` replaces `cwtctl` for all CLI commands.
For example, `cwtctl daemon ping` becomes `cwt daemon ping`. The desktop app
keeps its `clawtab` launcher.

`cwt` and `cwttui` communicate over Unix domain sockets. There are two separate sockets, served by two separate processes:

- `/tmp/clawtab.sock` -- daemon. Background lifecycle: jobs, scheduling, relay, auto-yes. Always running once installed (`cwt daemon install`).
- `/tmp/clawtab-desktop.sock` -- desktop app. UI actions: focus a pane, open a tmux pane in the GUI. Only available when the desktop window is running.

`cwt` selects the right socket per command. The wire format is the same on both: newline-delimited JSON.

## CLI: cwt

```
cwt <command> [args]
```

### Account login

Run `cwt login` to sign in with Google in your browser. Choose another account to switch logins. ClawTab saves one account; each successful login overwrites the previous login.

```sh
cwt login
cwt login --provider apple
cwt login --email you@example.com
cwt login --no-browser
```

Email login prompts for a password with input hidden. `--no-browser` prints the browser sign-in URL for headless hosts. Login uses the configured relay and machine name; override them with `--relay URL` or `--name NAME`.

Login reuses the machine's pairing when the selected account owns it, or pairs this host with the new account. A running daemon reloads the login and reconnects without restarting local agents. If the daemon is stopped, start it with `cwt daemon install`. Canceling or failing authentication leaves the saved login unchanged.

### Managed terminal sessions

These commands work with managed sessions on macOS, Linux, and Windows. The owner process keeps each terminal alive independently of the desktop app and daemon. Remote access still needs the host daemon.

| Command | Description |
|---------|-------------|
| `session start -- <program> [args]` | Start and attach in the current directory |
| `session start --detached -- <program> [args]` | Start in the background |
| `session list [--json]` | List session IDs and state |
| `session attach <id>` | Reconnect to a running session |
| `session capture <id> [--history] [--ansi]` | Read terminal output |
| `session stop <id>` | Stop the session |
| `session resume <id>` | Attach if running, or resume an interrupted provider conversation when available |

Closing the terminal keeps its agent running by default. Add `--close-with-terminal` or `--keep-running` to choose a policy at launch. Press **Ctrl+] then d** to detach explicitly. The [managed session guide](managed-sessions.md) explains Remote control and recovery.

### Commands requiring daemon

| Command | Description |
|---------|-------------|
| `jobs list` / `jobs ls` | List all jobs grouped by group |
| `jobs create` | Create a scheduled agent job in the current project directory; works without the daemon |
| `jobs run <group>/<job>` | Run a job and follow its output |
| `jobs pause <group>/<job>` | Pause a running job |
| `jobs edit <group>/<job>` | Edit job YAML in nvim; works without the daemon |
| `jobs resume <group>/<job>` | Resume a paused job |
| `jobs restart <group>/<job>` | Restart a completed/failed job |
| `jobs status` | Show all job statuses as JSON |
| `usage <provider>` | Show local quota usage for `claude`, `codex`, `antigravity`, or `zai` |
| `secrets` / `secrets get <k>...` | Secret access |
| `message send <text> [--kind <kind>] [--channel <channel>]` | Send an update, question, approval, completion, or failure |
| `message schedule <text> (--at RFC3339\|--in 24h) [--as-user]` | Schedule a reminder, linked to the creating agent session when available |
| `message scheduled [--offset N]` | List reminders awaiting delivery |
| `message list [--pending] [--offset N] [--query TEXT]` | List messages and their responses; search terms match message content and source fields |
| `message reply <id> [text] [--action <id>]` | Answer a question or choose an action |
| `call <question> [--about TEXT] [--wait]` | [Ring your phone](messages.md#take-a-call-from-an-agent) from a pinned agent |
| `message get\|wait\|cancel\|read\|dismiss <id>` | Inspect a message or change its state |
| `message focus <id>` | Show a message's card and give the macOS desktop message bar keyboard focus |
| `message show\|settings\|templates` | Open the queue or manage delivery and card layouts |

Messages appear on desktop and also reach mobile while the Mac is idle, locked, or its screen is asleep. Use `--channel mobile` for immediate mobile delivery, `--channel telegram` for Telegram, or repeat the flag to include several channels. Questions and approvals support `--wait` and repeated `--choice [id=]label` options. `nfn` and `telegram send` remain compatibility aliases. See [Messages and notifications](../desktop/docs/enhanced-notifications.md) for delivery settings and JSON requests.

### Agent commands

| Command | Description |
|---------|-------------|
| `agent auto-yes` | Show panes with auto-yes enabled |
| `agent auto-yes toggle [pane_id]` | Toggle auto-yes for a pane |
| `agent auto-yes check [pane_id]` | Check auto-yes (exit 0=on, 1=off) |
| `agent info [pane_id]` | Show first query / session date for an agent pane |
| `agent info restore-command [pane_id]` | Print a restore command for an agent pane |
| `agent rename <pane_id> <title>` | Set the pane name shown on every connected surface |
| `agent pin [pane_id]` | Pin the pane across tmux, desktop, web, and mobile; defaults to `$TMUX_PANE` |
| `agent unpin [pane_id]` | Remove the shared pane pin; defaults to `$TMUX_PANE` |
| `agent calls [on\|off] [pane_id]` | Show or change whether an agent may [ring your phone](messages.md#take-a-call-from-an-agent) |
| `agent actions [pane_id] [--json]` | List the agent actions available for a pane |
| `agent action run <id> [pane_id] [key=value ...]` | Start an action by its full action ID |
| `agent action status <run_id>` | Show an action run |
| `agent action cancel <run_id>` | Cancel an action run |

### Plugin commands

ClawTab installs no agent actions by default. Local executable plugins live at
`~/.config/clawtab/agent-plugins/<plugin-id>/plugin.yaml` and are discovered
when actions are listed or started. See [Local Executable Plugins](./agent-plugins.md)
for the manifest, host API, capabilities, and approval rules.

```sh
cwt plugin installed --json
cwt plugin approve <plugin-id> <fingerprint>
cwt plugin revoke <plugin-id>
cwt plugin list
cwt plugin <name> run [pane_id] [key=value ...]
cwt plugin <name> status <run_id>
cwt plugin <name> cancel <run_id>
```

`plugin list` shows actions matching the current pane's provider and version.
Activation mismatches are hidden. Matching untrusted or invalid actions are not
available to run. When no pane ID is supplied, `cwt` uses `$TMUX_PANE`.
Plugin runs return a JSON run record immediately; use `status` to poll the
asynchronous action.

### Daemon lifecycle commands

| Command | Description |
|---------|-------------|
| `daemon ping` | Check if the daemon is running |
| `daemon install` | Install and start the launchd service |
| `daemon stop` | Stop the daemon while keeping the launchd service installed |
| `daemon uninstall` | Stop and remove the launchd service |
| `daemon status` | Show whether the daemon is installed and running |
| `daemon restart` | Restart the daemon |
| `daemon logs` | Show recent daemon logs |

### Pane commands (require desktop app)

| Command | Description |
|---------|-------------|
| `pane open [pane_id]` | Open a tmux pane in the ClawTab GUI |
| `pane focus <left\|right\|up\|down>` | Move focus between ClawTab panes |

`pane focus` is intended to be called from `tmux.conf` and vim/nvim configs to share `Ctrl-h/j/k/l` navigation between vim windows, tmux panes, and ClawTab panes. See [Vim / Tmux Navigation](./vim-tmux-navigation.md).

Exit codes: `0` on success, `1` on error (with message on stderr).

### Edit a job or disable its schedule

```bash
cwt jobs edit tskr/data-story-scout
```

This opens the job's `job.yaml` in `nvim`. Set `enabled: false` to disable future scheduled runs, or `enabled: true` to enable them. You can also edit `cron` and the other job settings. Save and quit with `:wq`; the running daemon reloads saved changes automatically. The edit command works even when the daemon is offline.

`jobs pause` and `jobs resume` control a running process. Disabling scheduling does not stop a job that is already running.

### Create a scheduled agent job

Run `cwt jobs create` from the project directory. The interactive form accepts a name, schedule, provider, and model. It starts with `codex` and `gpt-6.1-sol`; edit those fields to choose another model. Press `Tab` to change fields, `Ctrl-R` to switch schedule type, and `Ctrl-K` to toggle one-time config cleanup. Press `Enter` to write the description in `nvim`; `Esc` cancels.

For a command without prompts, supply a name, exactly one schedule, and exactly one description source:

```bash
cwt jobs create --provider codex --model gpt-6.1-sol --name daily-review --cron '0 9 * * *' --description-file review.md
cwt jobs create --provider codex --model gpt-6.1-sol --name follow-up --at '2026-10-02 09:00' --description 'Check the results'
cat task.md | cwt jobs create --provider codex --model gpt-6.1-sol --name task --at '2026-10-02T09:00:00+07:00' --description-stdin --keep-config
```

`--at` accepts a local `YYYY-MM-DD HH:MM` time or RFC 3339 with an explicit offset. The date must be in the future when the job is created. `--description-file` reads a text or Markdown file. These commands create agent jobs with descriptions stored in `job.md`; use the desktop app to configure a Binary job that runs a script directly.

Scheduling is part of `jobs create`; there is no separate `jobs schedule` command. Use `--provider opencode` to pin a job to OpenCode, regardless of ClawTab's default agent. The other supported providers are `claude`, `codex`, `antigravity`, and `hermes`. Both `--provider` and `--model` are required. Each job stores its own model selection.

```bash
opencode models
cwt jobs create --name daily-review-pinned --provider opencode --model 'anthropic/claude-sonnet-4-5' --cron '0 9 * * *' --description-file review.md
```

`--model` requires `--provider`. For OpenCode, choose a `provider/model` ID from `opencode models`; the example ID must be available through your configured provider. Install and authenticate that CLI on the machine running the job. Creating a job saves its configuration without starting the agent; the running daemon executes it when due.

The command finds the nearest configured job group whose `folder_path` contains the current directory. If none matches, it uses a group derived from the current directory name. Job files are stored under `~/.config/clawtab/jobs/<group>/<name>/`.

One-time jobs due while the daemon was offline run when it returns. By default, the daemon removes their config after the agent starts; the tmux pane and run history stay available for inspection. `--keep-config` leaves the job disabled after launch. Cron jobs keep their config and repeat.

## TUI: cwttui `beta`

Full-screen terminal UI built with [ratatui](https://ratatui.rs/).

```bash
cwttui
```

If ClawTab is not running, the TUI exits with an error message.

### Layout

```
┌─ ClawTab ──────────────────────┐
│ > -- daily-backup               │
│   >> deploy-staging             │
│   ok review-prs                 │
│   !! failed-job                 │
│   || paused-job                 │
├─ Status ────────────────────────┤
│ Started: deploy-staging         │
├─────────────────────────────────┤
│ q:quit r:run p:pause u:resume   │
│ R:restart s:refresh S:settings  │
│ o:tmux j/k:nav                  │
└─────────────────────────────────┘
```

### Status Indicators

| Icon | Meaning |
|------|---------|
| `--` | Idle |
| `>>` | Running |
| `ok` | Last run succeeded |
| `!!` | Last run failed |
| `\|\|` | Paused |

### Keybindings

| Key | Action |
|-----|--------|
| `j` / `Down` | Next job |
| `k` / `Up` | Previous job |
| `r` | Run selected job |
| `p` | Pause selected job |
| `u` | Resume selected job |
| `R` | Restart selected job |
| `s` | Force refresh data |
| `S` | Open GUI settings |
| `o` | Focus job's tmux window |
| `q` / `Esc` | Quit |

Auto-refreshes every 5 seconds.

## IPC Protocol

Both sockets use the same wire format: newline-delimited JSON, single request/response per line.

### Daemon socket -- `/tmp/clawtab.sock`

Commands (`IpcCommand` variants):

```json
"Ping"
{"ListJobs": null}
{"RunJob": {"name": "daily-backup"}}
{"PauseJob": {"name": "daily-backup"}}
{"ResumeJob": {"name": "daily-backup"}}
{"RestartJob": {"name": "daily-backup"}}
"GetStatus"
"GetAgentActivity"
"OpenSettings"
{"ToggleAutoYes": {"pane_id": "%12"}}
```

Responses (`IpcResponse` variants):

```json
"Pong"
"Ok"
{"Jobs": ["daily-backup", "deploy"]}
{"Status": {"daily-backup": {"state": "idle"}}}
{"AgentActivity": [{"pane_id": "%12", "working": true, "asking": false}]}
{"Error": "Job not found"}
```

Raw usage:

```bash
echo '"Ping"' | nc -U /tmp/clawtab.sock
```

### Desktop socket -- `/tmp/clawtab-desktop.sock`

Commands (`DesktopIpcCommand` variants):

```json
{"FocusPane": {"direction": "left"}}
{"OpenPane": {"pane_id": "%12"}}
```

Direction is one of `left`, `right`, `up`, `down`.

Responses share `IpcResponse`; the desktop handler only ever returns `"Ok"` or `{"Error": "..."}`.

Raw usage:

```bash
echo '{"FocusPane": {"direction": "left"}}' | nc -U /tmp/clawtab-desktop.sock
```

### Event push socket -- `/tmp/clawtab-events.sock`

The daemon also exposes a one-way event-push socket. Clients connect and read newline-delimited `IpcEvent` JSON values pushed by the daemon (job status changes, auto-yes changes, relay status, agent activity, etc.). No requests are sent.

Agent activity events use this shape:

```json
{"AgentActivityChanged": [{"pane_id": "%12", "working": true, "asking": false}]}
```

`GetAgentActivity` is an IPC-only command used by the tmux plugin; it is not a
user-facing `cwt` command. The plugin also requires `jq` to decode the local
JSON response. `working` is true for a short window after the daemon detects
new terminal scrollback or a repeated color-only animation in the visible
agent UI; echoed input and layout reflows are ignored. `asking` takes precedence
for that pane when a question is detected.


### Session file size warnings

ClawTab alerts when an active Codex session transcript reaches 200 MB. The daemon checks the file's metadata and reports its size through the existing agent alert status. The tmux window list shows `! ↑590 MB`, the top pane border shows `! Alert ↑590 MB`, and app session lists show `! ↑590 MB`, using the current file size. Windows with several size warnings show the largest one. The tmux popup and desktop, web, and remote agent details also label the warning `Alert ↑590 MB` and show the suggested next step. Working and question state continue to be tracked while the warning is visible.

Configure **Settings > General > Session health > Session file warning (MB)** on the host, or set `session_file_warning_mb` in the host's ClawTab settings. Sizes use decimal MB; `0` disables the warning. The warning clears when the file falls below the threshold, the threshold increases, or a smaller session replaces it. Compacting a Codex conversation reduces model context but does not shrink its transcript file.
