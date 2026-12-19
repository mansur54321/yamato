# IPC: `yamato-msg`

Reference for the commands the running shell accepts from `yamato-msg` (or `yamato msg`), for hotkeys and scripts.

Related: [keybinds](keybinds.md) (the shortcuts that call these commands), [configuration](configuration.md), [styles](styles.md), [integrations](integrations.md).

## Usage

```sh
yamato-msg <command> [args…]
yamato msg <command> [args…]    # the same through the main binary
yamato-msg help                 # every command with its one-line help
```

`yamato-msg` is a separate small binary that links no GTK, so it starts faster than `yamato msg`; both send the same request.

- Output: the reply text on standard output, if there is any.
- Exit status: `0` on success, `1` when the shell answers with an error or cannot be reached (the message goes to standard error, prefixed `yamato: `), `2` when no command is given.
- A command that only acts (opening a panel, for example) prints nothing.

### Protocol

The shell listens on the Unix socket `$XDG_RUNTIME_DIR/yamato-<WAYLAND_DISPLAY>.sock` (`WAYLAND_DISPLAY` defaults to `wayland-0`), so each Wayland session has its own shell and a second shell on the same display refuses to start. One request per connection:

- Request: one line, a JSON array of strings: `["toggle","media"]`.
- Reply: one line, `{"ok": true|false, "msg": "…"}`.

The shell answers a request within 10 seconds or replies with an error; the client waits up to 15 seconds.

```sh
printf '["style"]\n' | socat - UNIX-CONNECT:"$XDG_RUNTIME_DIR/yamato-$WAYLAND_DISPLAY.sock"
```

## Panels

| Command | Description | Example |
|---|---|---|
| `toggle <panel>` | Open the panel, or close it if it is open. Exactly one argument. | `yamato-msg toggle agenda` |
| `open <panel>` | Open a panel on the focused output. Only one panel is open at a time; nothing opens while the shell is in `lock on`. | `yamato-msg open settings` |
| `close [panel]` | Close a panel; without an argument, close all. | `yamato-msg close` |
| `panels` | List the panel names, one a line. | `yamato-msg panels` |
| `bar [toggle\|show\|hide]` | Show or hide the bar on every output. Without an argument: toggle. | `yamato-msg bar hide` |
| `overview [toggle\|workspaces\|search [prefix]]` | The launcher, search and workspace overview. `toggle` (the default) opens or closes it; `workspaces` opens it on the workspace view (in styles with the ii bar, where the workspace grid is always part of the overview, it is the same as `toggle`); `search <prefix>` opens the search with a prefix typed in, and closes it when repeated with the same prefix. | `yamato-msg overview search ";"` |
| `overlay [toggle\|open\|close]` | The widget overlay. Without an argument: toggle. | `yamato-msg overlay open` |
| `crosshair [on\|off]` | Pin or remove the overlay's crosshair widget. Without an argument: toggle. Prints `on` or `off`. | `yamato-msg crosshair on` |
| `recorder [full\|region]` | Open the recording panel, optionally with the capture area preselected. | `yamato-msg recorder region` |
| `day [next\|status]` | Without an argument: toggle the day panel. `next` prints the countdown to the next event or task (empty when there is none within three hours); `status` prints the number of links loaded from `services.toml`. | `yamato-msg day next` |
| `sidebar_right` | Toggle the right sidebar in styles with the ii bar, the notification centre in the others. Takes no arguments. | `yamato-msg sidebar_right` |

Panel names for `toggle`, `open` and `close`:

| Panel | What it is |
|---|---|
| `agenda` | Calendar and tasks |
| `audio` | Volume mixer |
| `bluetooth` | Bluetooth devices |
| `day` | "My day": links, account limits and agent activity |
| `energy` | Battery and power profile |
| `instruments` | Quick settings |
| `keys` | Shortcuts sheet |
| `media` | Media player |
| `network` | Network and Wi-Fi |
| `notifications` | Notification centre |
| `overview` | Launcher, search and workspace overview |
| `recorder` | Screen recording: area and sound |
| `session` | Session menu (lock, log out, suspend, reboot, power off) |
| `settings` | Settings window |
| `sidebar_left` | Left sidebar of the ii layout (system monitor) |
| `sidebar_right` | Right sidebar of the ii layout (quick toggles, timer) |
| `styles` | Style picker |
| `system` | System monitor |
| `timer` | Pomodoro and stopwatch |
| `vpn` | VPN profiles |
| `wallpaper` | Wallpaper gallery |
| `weather` | Forecast |

Aliases accepted by `toggle`, `open` and `close`:

- `quick` is `instruments`.
- `system` is `sidebar_left` while the active style uses the ii bar.
- `sidebar_right` is `notifications` unless the active style uses the ii bar.
- A name that is a command but not a panel is passed on as `<name> <verb>`: `toggle overlay` runs `overlay toggle`.

The overview's search prefixes (for `overview search <prefix>` and for typing): `;` clipboard history, `:` emoji, `@` windows, `>` applications, `/` actions, `=` calculator, `$` shell command, `?` web search.

## Style and wallpaper

| Command | Description | Example |
|---|---|---|
| `style` | Print the name of the current style. | `yamato-msg style` |
| `style list` | List the installed styles. | `yamato-msg style list` |
| `style next` / `style prev` | Switch to the next or previous style in the list, skipping any that fails to load. Prints the new name. | `yamato-msg style next` |
| `style <name>` | Switch to a style. Prints its name. | `yamato-msg style sumi` |
| `reload` | Re-read the current style from disk (CSS, `meta.toml`, exported files). Prints its name. | `yamato-msg reload` |
| `background` | Print `live` when the style's live wallpaper is shown, else the path of the current style's wallpaper. | `yamato-msg background` |
| `background still` | Print the path of the style's still wallpaper (the chosen one, else the style's own). | `yamato-msg background still` |
| `background live` | Return to the style's live wallpaper, forgetting the chosen picture. Fails if the style has none. | `yamato-msg background live` |
| `background selected <style> <file>` | Record `<file>` (an absolute path) as the wallpaper chosen for `<style>`. Fails unless `<style>` is the current one. Used by `yamato-wallpaper`; it does not set the picture itself. | `yamato-msg background selected sumi ~/Pictures/a.jpg` |
| `background begin <style>` | Cancel a wallpaper change of the shell that is still in progress. Used by `yamato-wallpaper` before it sets a picture. | `yamato-msg background begin sumi` |
| `scene` | Print the state of the style's live scene (`slide N of M`, or why it is not running). | `yamato-msg scene` |
| `scene next` / `scene prev` / `scene <N>` | Show the next, the previous or the N-th slide (from 1). | `yamato-msg scene 3` |
| `scene hold` | Stay on the current slide; repeat to release. | `yamato-msg scene hold` |
| `scene on` / `off` / `toggle` | Turn the live scene on or off for this session. `on` also returns from a chosen still wallpaper to the scene. | `yamato-msg scene off` |
| `winter [on\|off\|toggle]` | The style's garland and snow for this session. Without an argument: print the state. | `yamato-msg winter off` |

See [styles](styles.md) for what a switch does.

## Media and sound

| Command | Description | Example |
|---|---|---|
| `media` / `media status` | Print the state and track of the active MPRIS player, or `no player`. | `yamato-msg media` |
| `media play-pause` | Play or pause (`toggle` is accepted too). | `yamato-msg media play-pause` |
| `media next` / `media prev` | Next or previous track (`previous` is accepted too). | `yamato-msg media next` |
| `media spectrum` | Print the latest audio spectrum as 20 block characters (empty when no analyser is running). Used by the lock screen. | `yamato-msg media spectrum` |
| `volume [+N\|-N\|N\|mute\|unmute\|toggle]` | Output volume in percent: relative step, absolute value, or mute. `N%` is accepted. Without an argument: print it. Limited by `[audio] max_volume`. | `yamato-msg volume +5` |
| `mic [+N\|-N\|N\|mute\|unmute\|toggle]` | The same for the default microphone. | `yamato-msg mic toggle` |

## System

| Command | Description | Example |
|---|---|---|
| `brightness [+N\|-N\|N\|up\|down]` | Brightness of the focused screen in percent, shown on the OSD. `up` / `down` step by the default amount. Without an argument: print it. | `yamato-msg brightness +5` |
| `battery` | Print charge, time estimate and power draw, or `no battery`. | `yamato-msg battery` |
| `profile [next\|power-saver\|balanced\|performance]` | Print the power profile, cycle it, or set one. | `yamato-msg profile next` |
| `dnd [on\|off\|toggle]` | Do-not-disturb. Prints `on` or `off`; without an argument only prints. | `yamato-msg dnd toggle` |
| `dt [on\|off\|toggle] [minutes]` | "Devil Trigger": do-not-disturb plus a countdown, 25 minutes by default (at most 1440). Without an argument: print the state. | `yamato-msg dt on 45` |
| `notifications [clear\|list]` | Print the history status, clear the history, or list it (`id`, application, summary, tab-separated). | `yamato-msg notifications list` |
| `network` | Print the network state. Read-only. | `yamato-msg network` |
| `vpn` / `vpn status` | List the VPN profiles with scope, kind and state. | `yamato-msg vpn` |
| `vpn info <name>` | Print the details of a profile. | `yamato-msg vpn info office` |
| `vpn up\|down\|toggle <name>` | Connect or disconnect a profile. | `yamato-msg vpn toggle office` |
| `vpn off` | Disconnect every VPN. | `yamato-msg vpn off` |
| `bluetooth [on\|off\|toggle]` | Print the adapter and devices, or switch the adapter. | `yamato-msg bluetooth off` |
| `weather [refresh]` | Print the current weather; `refresh` fetches first. | `yamato-msg weather refresh` |
| `agenda [refresh]` | Print the status of the calendar and task data; `refresh` fetches now. | `yamato-msg agenda refresh` |
| `todo add <text>` | Add a task due today. | `yamato-msg todo add "call the bank"` |
| `system` | Print CPU, GPU, memory and swap use. | `yamato-msg system` |
| `tray` | List the tray items. Read-only. | `yamato-msg tray` |
| `game [on\|off\|toggle]` | Game mode under Hyprland: no animations, blur, gaps or live wallpaper. Without an argument: print the state. Fails on other compositors. | `yamato-msg game toggle` |
| `recording [start\|stop\|status]` | Set or print the bar's recording indicator. It does not record; `yamato-record` drives it. | `yamato-msg recording status` |
| `lock <on\|off>` | Hide the bar, the desktop layer, the overlay and open panels while a lock screen is up, keeping the wallpaper surfaces; panels do not open until `off`, which restores everything. Used by `yamato-lock`; it does not lock the session. | `yamato-msg lock on` |
| `osd <glyph> <text> [value]` | Show the on-screen display with a glyph, a text and an optional level from 0 to 1. | `yamato-msg osd 音 "Volume 40%" 0.4` |
| `quit` | Exit the shell. Under systemd the unit is not restarted after a clean exit. | `yamato-msg quit` |

## Debugging

| Command | Description | Example |
|---|---|---|
| `ping` | Print `pong`: the shell is alive. | `yamato-msg ping` |
| `help` | List every command with its arguments and one-line help. | `yamato-msg help` |
| `frames test` | Sample the frame timings of the workspace marker on the focused output for two seconds (frames ticked, presented and discarded, with interval percentiles). Prints `sampling`; the result is read with `frames`. | `yamato-msg frames test` |
| `frames spectrum` | The same for the audio-reactive wallpaper; needs one on screen and audio playing. | `yamato-msg frames spectrum` |
| `frames` | Print the report of the last measurement (`sampling` while one runs). | `yamato-msg frames` |
| `agenda fake` | Load sample calendar data. Works only in test mode (`YAMATO_TEST=1`). | `yamato-msg agenda fake` |

## Other subcommands of the main binary

These are not IPC; they run in the process that is started.

| Command | Description |
|---|---|
| `yamato` | Start the shell on the current Wayland display. |
| `yamato msg <cmd>…` | The same as `yamato-msg <cmd>…`. |
| `yamato google-login` | Sign in to Google Calendar for the agenda, see [integrations](integrations.md). |
| `yamato scene-frames DIR [COLS ROWS COUNT]` | Write the turning apple of a live scene as `COUNT` text frames of `COLS` x `ROWS` characters in Pango markup to `DIR/00.txt`, `01.txt`, … (defaults 40, 20, 48). For a style's lock screen. |
| `yamato scene-host <style>` | The live scene's own process. The shell starts it itself. |
| `yamato --help`, `yamato --version` | Usage and version. |
