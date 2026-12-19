# Optional integrations

Everything below is optional: yamato starts without any of it, and each section says what a feature needs and what happens when that is missing.

Conventions used here:

- `config.toml` is `~/.config/yamato/config.toml`; the full key reference is in [configuration.md](configuration.md).
- Cache files live in `~/.cache/yamato/`, state files in `$XDG_STATE_HOME/yamato/` (default `~/.local/state/yamato/`).
- `yamato-msg <command>` is the IPC client, see [ipc.md](ipc.md). Shortcuts are in [keybinds.md](keybinds.md), styles in [styles.md](styles.md).
- The helper scripts are `scripts/yamato-*.sh` in the repository; `scripts/install.sh` links them into `~/.local/bin` without the extension (`yamato-record`, `yamato-shot`, …) and `scripts/yamato-vless.py` as `yamato-vless`. The shell calls them by those names, so `~/.local/bin` must be in the session's `PATH`.
- Package names for the programs mentioned are in [dependencies.md](dependencies.md).

## Summary

| Integration | Needs | Configured in | Without it |
|---|---|---|---|
| [Weather](#weather) | network (Open-Meteo, no key) | `[weather]` | bar module hidden until there is a forecast or a cache |
| [Google Calendar](#google-calendar) | a Google account or service account | `google-token.json` or `google-service-account.json`, `[agenda] google_calendars` | events hidden, "Set up calendar" button |
| [Todoist](#todoist) | API token | `todoist-token`, keyring or `TODOIST_API_TOKEN` | local task list in `todo.json` |
| [Service links](#service-links) | nothing | `services.toml` | no links |
| [Quota and agent activity](#remaining-quota) | `codex`, `cswap` or Claude Code credentials; `python3`, `timeout` | none | "No connection", no row, or "—" |
| [VPN panel](#vpn-panel) | `nmcli`, `wg-quick` + `pkexec`, `xray`, or the `wifi-vpn` helper | `wg-meta/`, `vless/` | bar module hidden |
| [DNS switcher](#dns-switcher) | `yamato-dns`, `nmcli` | none | section hidden |
| [Network, Bluetooth](#network-and-bluetooth) | NetworkManager, BlueZ | none | module or toggle hidden |
| [Screen capture](#screen-capture) | `grim`, `slurp`, a recorder, `tesseract`, `songrec` | none | a notification from the script |
| [Clipboard, emoji, search](#clipboard-history-emoji-and-search-prefixes) | `cliphist`, `wl-clipboard`, `qalc`, `fuzzel`, `rofi` | session files | empty list, no result |
| [On-screen keyboard](#on-screen-keyboard) | `wvkbd` | none | a notification |
| [Currency rates](#currency-rates) | network (National Bank of Kazakhstan) | none | a note in the result rows |
| [System updates chip](#system-updates-chip) | an updater that writes a status file | `[bar] hide` | module empty |
| ["ii" style](#the-ii-style-and-illogical-impulse) | files of illogical-impulse | `styles/ii/meta.toml` | built-in palette, tiles marked unavailable |
| [Game mode](#game-mode) | Hyprland | none | "game mode needs Hyprland" |
| [Spectrum](#audio-spectrum-cava) | `cava`, a PulseAudio-compatible server | `[media] desktop_spectrum` | no spectrum, plain seek bar |
| [Lock and idle](#lock-screen-and-idle) | `hyprlock`, `hypridle` | `current/hyprlock.conf`, `hypridle.conf` | nothing locks |
| [Wallpaper](#wallpaper-awww) | `awww` | style `meta.toml`, wallpaper panel | yamato does not set a still wallpaper |
| [Terminal and launcher colours](#terminal-and-launcher-theming) | `kitty`, `fuzzel` | `kitty/kitty.conf`, `current/` | nothing is recoloured |
| [Smaller parts](#smaller-optional-parts) | `hyprsunset`, `ddcutil`, UPower, power-profiles-daemon, MPRIS, … | `[night]`, `[media]` | see the table |

## Weather

The `weather` bar module, its panel and the weather block of the agenda panel.

- **Provider:** [Open-Meteo](https://open-meteo.com/), `https://api.open-meteo.com/v1/forecast`. No key or account. The request carries the configured coordinates and nothing else.
- **Configuration:** `[weather]` in `config.toml`: `lat`, `lon` and `name` (the label shown; it is not sent anywhere). Defaults: 35.6895, 139.6917, `"Tokyo"`. A change is picked up on the next config reload and fetched at once.
- **Refresh:** every 20 minutes; after a failure it retries after 30 s and doubles the delay up to 30 minutes. Opening the panel refetches when the last attempt is older than 10 minutes. A right click on the bar module and the refresh button fetch immediately.
- **Cache:** `~/.cache/yamato/weather.json`, shown (marked as cached) until the first fetch succeeds. A cache saved for other coordinates is ignored. The lock screen's status line reads the same file.
- **IPC:** `yamato-msg weather` prints the current line, `yamato-msg weather refresh` fetches first.
- **Without it:** with no network and no cache the bar module stays hidden and the panel reads "No connection. Refresh the forecast."

## Google Calendar and Todoist

The agenda panel (`yamato-msg toggle agenda`), the `next_up` and `rank` bar modules. The two sources are independent.

### Google Calendar

Read-only use of the Google Calendar API v3 (`https://www.googleapis.com/calendar/v3`): the calendar list and the events of each calendar in the visible date range. Credentials are read from one of two files, checked in this order:

| File in `~/.config/yamato/` | What it is | Which calendars are shown |
|---|---|---|
| `google-service-account.json` | A service account key as downloaded from Google Cloud Console (`client_email`, `private_key`, optional `token_uri`), exchanged for an access token with scope `https://www.googleapis.com/auth/calendar`. | Those listed in `[agenda] google_calendars` (calendar ids). Each must be shared with the service account's address; on first use yamato adds it to the account's calendar list. |
| `google-token.json` | The token written by `yamato google-login` (`token`, `expiry`, `refresh_token`, `token_uri`, `client_id`, `client_secret`). | The calendars marked as selected in the signed-in account's calendar list. |

Signing in as a user:

1. Create an OAuth client of type "Desktop app" in Google Cloud Console and save its JSON as `~/.config/yamato/google-client.json` (yamato reads `installed.client_id`, `installed.client_secret` and optionally `installed.token_uri`).
2. Run `yamato google-login`. It listens on `127.0.0.1` on a free port, opens the consent page with `xdg-open` (the URL is also printed) and uses PKCE. Requested scopes: `calendar.readonly` and `calendar.events`. It gives up after 10 minutes.
3. The token is saved to `~/.config/yamato/google-token.json` (mode 600) and a running shell is told to refresh (`agenda refresh`).

- **Refresh:** every 10 minutes, with the same backoff as the weather. **Cache:** `~/.cache/yamato/agenda-google.json` (mode 600).
- **Without it:** with neither file the calendar part of the agenda is hidden, polling stops, and the panel shows a "Set up calendar" button that opens the Calendar page of the settings window. A service account with an empty `google_calendars` list fetches nothing; the log names the address to share a calendar with.

### Todoist

Tasks through the Todoist API v1 (`https://api.todoist.com/api/v1`): active tasks, today's completions, closing a task and adding one due today. The API token is taken from the first of:

1. the file `~/.config/yamato/todoist-token`;
2. the keyring: `secret-tool lookup yamato todoist`;
3. the environment variable `TODOIST_API_TOKEN`.

The lookup happens once per shell start; restart yamato after adding a token.

- **Refresh:** every 5 minutes. **Cache:** `~/.cache/yamato/agenda-todoist.json` (mode 600).
- **Without a token:** the task list is a local file, `$XDG_STATE_HOME/yamato/todo.json` (`[{"content": "...", "done": false}]`). If that file does not exist but illogical-impulse's `$XDG_STATE_HOME/quickshell/user/todo.json` does, that one is used and shared with it.
- **Other keys:** `[agenda] rank_thresholds` sets how many completed tasks earn each rank.
- **IPC:** `yamato-msg agenda` (status of both sources), `yamato-msg agenda refresh`, `yamato-msg todo add <text>`.

## Day panel: service links, quotas, agent activity

The `day` panel (`yamato-msg toggle day`, the button next to the style badge; `[bar] hide = ["day"]` removes the button) has three independent parts.

### Service links

Read from `~/.config/yamato/services.toml`:

```toml
[[services]]
name = "Grafana"                 # label
hint = "dashboards"              # second line
icon = "monitoring"              # Material Symbols name
url  = "https://grafana.example" # opened with xdg-open
```

All four keys are required in every entry. Entries with an empty `name` or a `url` that does not start with `http://` or `https://` are dropped. Without the file, or if it does not parse, the list is not shown. `yamato-msg day status` prints the number of links loaded.

### Remaining quota

| Row | How it is read | Without it |
|---|---|---|
| Codex | `codex app-server --stdio`, one `account/rateLimits/read` request | "No connection", or "Sign-in required" when the CLI says so |
| Claude | `cswap list --json` when it returns accounts; otherwise the access token in `~/.claude/.credentials.json` is used for one request to `https://api.anthropic.com/api/oauth/usage` | no row (with `cswap` installed: "No connection") |

Both CLIs keep their own sign-in state; yamato has no settings for them. Each call runs under `timeout` (coreutils).

### Agent activity

A seven-day chart of output tokens per coding agent. The shell runs `python3` with a collector that is compiled into the binary (`scripts/agent_usage.py`), under `timeout 30s`. It only reads local files:

| Agent | Source |
|---|---|
| Codex | `~/.codex/sessions/**/*.jsonl` |
| Claude Code | `~/.claude/projects/**/*.jsonl` |
| OpenCode | `~/.local/share/opencode/opencode.db` |
| Antigravity | `~/.gemini/{antigravity,antigravity-cli,antigravity-ide}/conversations/*.db`, else `conversation_summaries.db` in the same client directory (sessions instead of tokens) |
| Hermes | `~/.hermes/state.db` |

Counters are cached in `~/.cache/yamato/agent-usage-v1.json`. A missing source shows as "—" with its row disabled; without `python3` the chart is replaced by "Could not read the statistics".

## VPN panel

The `vpn` bar module and panel list tunnels from several backends and split them into global (full tunnel) and local (split tunnel) ones. IPC: `yamato-msg vpn [status|info <name>|up <name>|down <name>|toggle <name>|off]`.

| Backend | Detected by | Connect / disconnect | Add / delete from the panel |
|---|---|---|---|
| NetworkManager VPN and WireGuard profiles | `nmcli connection show` (types `vpn`, `wireguard`) | `nmcli connection up\|down id <name>` | delete only: `nmcli connection delete id <name>` |
| `wg-quick` units | enabled `wg-quick@<name>.service` links in `/etc/systemd/system/{multi-user,wg-quick}.target.wants`, and live WireGuard interfaces in `/sys/class/net` | `systemctl start\|stop wg-quick@<name>.service` | `yamato-wg-profile add\|delete` |
| VLESS | files in `~/.config/yamato/vless/` when `yamato-vless` is in `PATH` | `yamato-vless up\|down <name>` | `yamato-vless add\|delete` |
| `wifi-vpn` helper | `/usr/local/libexec/wifi-vpn/status.py` exists | `systemctl start wifi-vpn-select@<id>.service`, `wifi-vpn-power@on.service`, `/usr/local/bin/wifi-vpn-power-off` | `/usr/local/bin/wifi-vpn-profiles add\|edit\|delete` |

A WireGuard tunnel counts as global when its AllowedIPs contain `0.0.0.0/0` or `::/0`, when its interface holds the default route, or when its saved metadata says so. The bar module is highlighted only for active global tunnels. Without any of the backends (no profiles and no tool to add one) the module is hidden.

**WireGuard details.** Live endpoint, handshake and traffic come from `sudo -n wg show all dump` and `ip -br addr show type wireguard`. `sudo -n` never prompts: without a passwordless sudo rule for `wg` the panel shows only the metadata saved when the profile was added.

**`yamato-wg-profile`** (`scripts/yamato-wg-profile.sh`) needs `pkexec`, `wg-quick`, `python3` and systemd. `add <name> <conf> [--autostart]` checks the file, then re-runs itself as root through `pkexec` to install `/etc/wireguard/<name>.conf` (root, mode 600), verify it with `wg-quick strip` and either enable `wg-quick@<name>.service` or link it into `wg-quick.target.wants` so the panel can see it. Non-secret metadata (`scope`, `address`, `endpoint`, `allowed_ips`) is saved to `~/.config/yamato/wg-meta/<name>.json`. `delete <name>` disables the unit and removes the config, again through `pkexec`.

**`yamato-vless`** (`scripts/yamato-vless.py`) needs `xray`, NetworkManager (`nmcli`), `ip`, `python3` and a systemd user manager; it calls neither `sudo` nor `pkexec`. `add <name> <file>` takes a `vless://` link or an Xray JSON config, converts it to an Xray config with a TUN inbound and saves it to `~/.config/yamato/vless/<name>.json` (mode 600) after `xray run -test`. `up` starts a transient user unit `yamato-vless`, lets NetworkManager create an unsaved TUN connection `Yamato VLESS <name>` on the interface `yamato-vless` and hands the TUN descriptor to an unprivileged `xray`. Runtime state is in `$XDG_RUNTIME_DIR/yamato-vless/`. VLESS profiles are not listed while the `wifi-vpn` helper is installed.

**`wifi-vpn` helper.** An external, root-installed tool that is not part of this repository; only its profile front end is (`scripts/wifi-vpn/`, meant for `/usr/local/bin/wifi-vpn-profiles` and `/usr/local/libexec/wifi-vpn/profiles-askpass`, which asks for the password with `zenity` through `sudo -k -A`). The panel expects `status.py` to print JSON with `available`, `active`, `selectedId` and `profiles` (`[{"id", "name"}]`). The "ii" bar's own VPN pill uses the same helper and is hidden without it.

**WARP.** The quick settings get a WARP toggle (`warp-cli --accept-tos status|connect|disconnect`) only when `warp-cli` is in `PATH`.

### DNS switcher

The network panel can replace the DNS servers of the main Ethernet or Wi-Fi connection: Auto, the router, a preset (Cloudflare, Google, Quad9, AdGuard, Yandex) or typed addresses. It runs `yamato-dns` (`scripts/yamato-dns.sh`), which needs `nmcli` and `ip` and uses `resolvectl` when `/etc/resolv.conf` belongs to systemd-resolved. Changes go through `nmcli connection modify` and `nmcli device reapply`. The section is shown only when `~/.local/bin/yamato-dns` exists.

## Network and Bluetooth

| Part | Backend | Without it |
|---|---|---|
| Network state (bar module, panel, `yamato-msg network`) | NetworkManager on the system D-Bus (`org.freedesktop.NetworkManager`), read through properties and signals | bar module hidden; the command prints "NetworkManager is not available" |
| Wi-Fi switch in the quick settings | the same D-Bus service (`WirelessEnabled`) | toggle disabled |
| Wi-Fi list, connect, disconnect in the network panel | `nmcli` | section hidden when `nmcli` or a Wi-Fi device is missing |
| "Network settings" button | `nm-connection-editor` | nothing happens |
| Bluetooth (panel, quick toggle, `yamato-msg bluetooth [on\|off\|toggle]`) | BlueZ on the system D-Bus (`org.bluez`); yamato registers its own pairing agent, so `blueman` or `bluetoothctl` are not needed | toggle hidden, power switch disabled, the command answers "no bluetooth adapter" |

A Wi-Fi password typed in the panel is passed to `nmcli` through a mode-600 file in `$XDG_RUNTIME_DIR`, never on the command line. WEP and 802.1X networks cannot be joined from the panel; use `nm-connection-editor` for those.

## Screen capture

| Script | Does | Needs | Output |
|---|---|---|---|
| `yamato-shot region\|output\|edit` | screenshot of a region, the focused output, or a region opened in an editor | `grim`, `slurp`, `wl-copy`, `xdg-user-dir`, `notify-send`; `jq` and the compositor's CLI (`output`); `swappy` (`edit`); optional `hyprpicker` (freezes the screen while selecting) | `<Pictures>/Screenshots/screenshot_<date>.png` and the clipboard |
| `yamato-record {region\|full} [none\|system\|mic\|both]`, `stop`, `status` | starts or stops a recording | `gpu-screen-recorder`, else `wf-recorder`; `slurp` (region), `jq`, `pactl` (sound), `flock`, `notify-send`; optional `ffprobe`, `ffmpeg` (check and faststart repack) | `<Videos>/Recordings/recording_<date>.mp4` (region) or `.mkv` (full) |
| `yamato-ocr` | text of a region to the clipboard | `grim`, `slurp`, `tesseract` with language data, `wl-copy`, `notify-send`; optional `hyprpicker` | clipboard |
| `yamato-lens` | sends a region to Google Lens and opens the result | `grim`, `slurp`, `curl`, `xdg-open`; optional `hyprpicker`, `wl-copy` | browser tab; the image is uploaded to `lens.google.com` only |
| `yamato-songrec` | recognises the playing track from 16 s of the default output | `songrec`, `parec`, `pactl`, `ffmpeg`, `jq`, `timeout`, `notify-send` | notification with links |

`<Pictures>` and `<Videos>` are the XDG user directories; the recorder falls back to `~/Videos`. The scripts pick the compositor from `NIRI_SOCKET` or `HYPRLAND_INSTANCE_SIGNATURE`.

Recording state is kept in `$XDG_RUNTIME_DIR`: `yamato-record.pid`, `yamato-record.log`, `yamato-record.lock`. The script reports to the shell with `yamato-msg recording start|stop`, which drives the `recording` bar pill (a click on it stops the recording). The recorder panel (`yamato-msg recorder [full|region]`) is only a chooser for the script's arguments. The overview's search field has buttons for `yamato-lens` and `yamato-songrec`. When a tool is missing the scripts show a notification and exit; nothing in the shell is disabled.

## Clipboard history, emoji and search prefixes

The overview's search field (`yamato-msg overview search [prefix]`) picks its source by the first character:

| Prefix | Source | Needs |
|---|---|---|
| `>` | applications | nothing |
| `;` | clipboard history | `cliphist` (list, decode, delete), `wl-copy`; history is recorded by `wl-paste --watch cliphist store`, which the session files start (see [../session/README.md](../session/README.md)) |
| `:` | emoji, copied on Enter | `wl-copy`; the list is built in |
| `@` | open windows | the compositor's IPC only |
| `=` or a number | calculator | `qalc` (libqalculate) |
| `$` + number | currency converter, see [Currency rates](#currency-rates) | network |
| `$` + text | run a command with `bash -c`; a `sudo` command opens in `kitty -1` | `kitty` for `sudo` |
| `?` | web search (Google) | `xdg-open` |
| `/` | actions (`/lock`, `/wipeclipboard`, `/todo`, `/vpn`, …) | per action |

Without `cliphist` the `;` list is empty; without `qalc` the calculator has no result. The launch history is kept in `$XDG_STATE_HOME/yamato/launch-history.json`.

Stand-alone scripts for binding to a key:

| Script | Does | Needs |
|---|---|---|
| `yamato-launcher` | application launcher | `fuzzel` |
| `yamato-windows` | window switcher | `fuzzel`, `jq`, `niri msg` or `hyprctl` |
| `yamato-emoji` | emoji to the clipboard | `fuzzel`, `wl-copy` |
| `yamato-clipboard` | clipboard history with image thumbnails | `rofi`, `cliphist`, `wl-copy`, ImageMagick (`magick`) |
| `yamato-apps` | applications plus calculator | `rofi`, `gio`, `qalc`, `wl-copy` |
| `yamato-kill` | SIGKILL the focused window's process | `jq`, `niri msg` or `hyprctl`, `notify-send` |

A second press closes an open `fuzzel` picker.

## On-screen keyboard

`yamato-osk` starts `wvkbd-mobintl` and quits it on the next press. Without `wvkbd` it shows a notification and exits. Nothing in the shell or the session files calls it; bind it to a key or a touch gesture yourself.

## Currency rates

Typing `$` and a number in the overview (`$100`) shows the amount in USD, EUR and CNY converted to your home currency and back.

```toml
[search]
currency = "auto"                      # home currency: a code such as "EUR", or the locale's (LC_MONETARY)
currencies = ["USD", "EUR", "CNY"]     # the others shown, in this order
```

- **Provider:** the National Bank of Kazakhstan's daily feed, `https://nationalbank.kz/rss/get_rates.cfm?fdate=<dd.mm.yyyy>`. No key. It lists official rates of about fifty currencies against the tenge; a rate between two other currencies is computed through the tenge, so it is a reference rate, not a market quote.
- **Trigger:** fetched the first time such a query is typed on a given day; never in the background.
- **Cache:** `~/.cache/yamato/rates.json`, valid for the calendar day.
- **Without it:** the rows show a note that the bank did not respond; nothing else is affected. A currency the feed does not list (for example NZD or TWD) gets no row.

## System updates chip

The `updates` bar module shows the state of an unattended system updater. It is a passive reader: yamato never starts or controls the update. Any updater can feed it by writing files in `~/.local/share/afk-update/`:

- `status`: `key=value` lines.

  | Key | Value |
  |---|---|
  | `state` | `updating`, `failed`, `done`; any other non-empty value reads as "waiting for a check"; empty or missing hides the chip |
  | `since` | Unix time the run started |
  | `pending` | number of packages |
  | `message` | one line shown for `failed` and `done` |

- `update.log`: opened by the "Log" button in `kitty -1 less +G`.

While `state=updating`, progress is read every 2 s from `journalctl -u afk-pacman-update.service --since @<since>`: the `Packages (N)` line gives the total and each `upgrading|installing|reinstalling|downgrading|removing <pkg>...` line counts as one step (pacman's output format). An updater that runs under another unit name still gets the chip, without the package counter.

**Without it:** if the directory does not exist when the bar is built, the module stays empty. Hide it explicitly with `[bar] hide = ["updates"]`.

## The "ii" style and illogical-impulse

The `ii` style reproduces the look of illogical-impulse (end-4/dots-hyprland, quickshell "ii"). It works on its own; when that setup is installed, yamato reads a few of its files:

| File | Used for | Without it |
|---|---|---|
| `~/.local/state/quickshell/user/generated/colors.json` (the Material colours illogical-impulse generates with matugen) | named by `material` in `styles/ii/meta.toml`; every `"key": "#rrggbb"` becomes the CSS variable `--m3-<key>`, and the file is watched for changes. Any style can point `material` at such a file. `yamato-lock` reads the same file for the lock colours (needs `jq`). | a warning in the log; the style's built-in fallback colours are used |
| `~/.config/illogical-impulse/config.json` | `background.wallpaperPath` (the wallpaper for styles that bring none, and where `yamato-wallpaper` stores the picked one), `time.pomodoro` (timer lengths when `[pomodoro]` is not set), `sidebar.quickToggles.android` (tile layout of the right sidebar) | built-in defaults |
| `~/.config/quickshell/ii/scripts/colors/switchwall.sh` | the Dark mode tile and the `/dark`, `/light`, `/accentcolor` actions, and `yamato-wallpaper` under the `ii` style (it regenerates the colours) | the tile reads "No switchwall.sh"; the actions do nothing. Styles with a day/night twin (`kami`/`yoru`) switch natively |
| `~/.config/illogical-impulse/actions/` | executables listed as extra `/` actions in the overview | no extra actions |
| `$XDG_STATE_HOME/quickshell/user/todo.json` | the shared local task list, see [Todoist](#todoist) | yamato's own `todo.json` |

Yamato never starts quickshell and does not need it running. Style files and `meta.toml` keys are described in [styles.md](styles.md).

## Game mode

`yamato-msg game [on|off|toggle]`, the Game tile and the `/game` action. Hyprland only: on niri the command answers "game mode needs Hyprland" and the tile is hidden or marked "Hyprland only".

- **On:** yamato sends Hyprland a batch that turns off animations, shadows and blur, sets gaps and rounding to 0, the border to 1 and allows tearing (as keywords, or as one `hl.config` call when the Lua configuration is in use). **Off:** a `reload` request, which restores the configuration.
- The state is not stored: game mode is "on" whenever Hyprland reports `animations:enabled = 0`.
- While it is on, yamato disables its own animations and stops the style's live scene and the music-reactive wallpaper.
- **External trigger:** yamato watches `$XDG_RUNTIME_DIR/gamemode-hypr-state`. A hook of your own (for example one run by GameMode) that changes the Hyprland options itself can create or remove that file; yamato then re-reads the compositor state. No such hook ships with yamato.

## Audio spectrum (cava)

The spectrum of the player cards, the volume mixer's meter, the music-reactive wallpapers and `yamato-msg media spectrum` all read one shared `cava` process.

- **Needs:** `cava` in `PATH` and a PulseAudio-compatible server (PipeWire with `pipewire-pulse` works). Yamato writes its own config to `$XDG_RUNTIME_DIR/yamato-cava.conf` (`method = pulse`, `source = auto`, raw 8-bit output) and never touches `~/.config/cava`.
- **Runs:** only while some view needs it (for the player cards: while a track is playing); the process is stopped otherwise.
- **Configuration:** `[media] desktop_spectrum = false` turns off the spectrum of the desktop player.
- **Without it:** the spectrum widgets are hidden, the desktop player keeps a plain seek bar, and the music-reactive wallpaper layer is not created.
- On the lock screen `yamato-lock-info cava-run` starts a second `cava` for the lock's spectrum label.

## Lock screen and idle

`yamato-lock` (`scripts/yamato-lock.sh`) runs `hyprlock` with the current style's lock screen, `~/.config/yamato/current/hyprlock.conf`. A style without one, or a failed start, falls back to `~/.config/hypr/hyprlock.conf`.

- Before locking it calls `yamato-msg lock on` (hides the shell's chrome and popups) and `lock off` after unlocking.
- It writes `~/.cache/yamato/lock-colors.conf` and `lock-bg.conf`, which the styles' lock files `source`. The background is the current wallpaper as reported by `yamato-msg background`, else by `awww query`.
- On Hyprland with `misc:session_lock_xray = true` (needs `hyprctl` and `jq`) it moves every monitor to an empty workspace, verifies that no window is visible and only then lets a live wallpaper show through; otherwise the background is opaque.
- A style with paper sheets (`kami`, `yoru`) also ships `paperlock.conf`. While those sheets are the background, `yamato-lock` runs `~/.config/yamato/current/paperlock.conf` instead; `yamato-paperlock` (`scripts/yamato-paperlock.sh`) draws its clock, sky and cat and, when the live sheets cannot show through, puts a still sheet together with ImageMagick (`magick`; without it the background is blank paper). See [styles](styles.md#optional-extras).
- `yamato-lock-info` (`scripts/yamato-lock-info.sh`) fills the labels: player and buttons (`playerctl`), spectrum (`cava`), weather (`jq`, from the weather cache), battery, Caps Lock, and the style's `notes.txt`. A label whose tool is missing stays empty.

`hypridle` turns the session's lock signal into `yamato-lock`. The session files start it with `~/.config/yamato/hypridle.conf`, which `install.sh` copies once from `session/hypridle.conf` and never overwrites: lock after 300 s, lock before sleep; the display-off listeners are commented out. See [../session/README.md](../session/README.md).

**Without `hypridle`:** no idle lock; the session menu's Lock and `/lock` still work, because they start `yamato-lock` themselves when `hyprlock` has not appeared after a second. **Without `hyprlock`:** nothing locks. `yamato-suspend` locks first, then calls `systemctl suspend`.

## Wallpaper (awww)

Still wallpapers are shown by `awww`. The session starts `awww-daemon` (`yamato-awww.service` under Hyprland, `spawn-at-startup` under niri).

- On a style switch yamato runs `awww img <file>` with the transition named in the style's `meta.toml`. The file is the picture chosen for that style in the wallpaper panel (remembered in `$XDG_STATE_HOME/yamato/wallpapers/<style>`) or the style's own `wallpaper`. At startup a picture is set only when `awww` shows none.
- `yamato-wallpaper` sets a random picture from the style's `walls/` album, then the current folder, then `~/Pictures/Wallpapers`; `pick` chooses in `fuzzel`, `set <file>` applies a file. `konachan` downloads a random safe-rated picture from `konachan.net` into `~/Pictures/Wallpapers/konachan` (needs `curl`, `jq`, `md5sum`; the last 10 are kept).
- **IPC:** `yamato-msg background [still|live|selected STYLE FILE]`.
- **Without `awww`:** yamato sets no still wallpaper. `yamato-wallpaper` then records the path (with yamato and, when it exists, in illogical-impulse's config, or through `switchwall.sh`) and restarts a user unit named `live-wallpaper.service` if you have one, so another wallpaper program can follow.

After every confirmed style switch yamato also runs `~/.config/yamato/on-style <style>` if the file exists (not at startup). The copy `install.sh` puts there once reloads Hyprland and is yours to edit.

## Terminal and launcher theming

On every style switch yamato copies the style's files into `~/.config/yamato/current/`: `niri.kdl`, `kitty-colors.conf`, `fuzzel.ini`, `hyprlock.conf`, `paperlock.conf`, `hyprland.lua`. A file the style lacks is written empty.

- **kitty.** The session sets `KITTY_CONFIG_DIRECTORY=~/.config/yamato/kitty`. The `kitty.conf` there includes your own `~/.config/kitty/kitty.conf`, then `current/kitty-colors.conf`, and opens a remote-control socket `$XDG_RUNTIME_DIR/yamato-kitty-<pid>` (`allow_remote_control socket-only`). On a switch yamato runs `kitten @ set-colors --all --configured` on every such socket, or `load-config` when the style has no kitty colours. A kitty started without that config directory, or any other terminal, is not recoloured.
- **fuzzel.** `yamato-launcher`, `yamato-windows`, `yamato-emoji` and `yamato-wallpaper pick` pass `--config ~/.config/yamato/current/fuzzel.ini` when that file is not empty; otherwise fuzzel uses its own configuration.
- **Other applications** (GTK, Qt, icon themes) are not touched by yamato. The `kami` and `yoru` styles ship an `apps.sh` for that; it is wired in `on-style` and commented out by default.

## Smaller optional parts

| Part | Backend | Configuration, IPC | Without it |
|---|---|---|---|
| Night light | `hyprsunset --temperature <K>`, stopped with `pkill -x hyprsunset` | `[night] temperature` (2000–6500), `from`, `to` | no schedule; the toggle is disabled and reads "No hyprsunset" |
| Brightness, built-in panel | the first device in `/sys/class/backlight`, set through logind's `SetBrightness` (no root, no udev rule) | `yamato-msg brightness [+N\|-N\|N\|up\|down]` | "the focused screen has no brightness control" |
| Brightness, external monitor | `ddcutil` (DDC/CI, VCP 10) for the focused screen; `yamato-brightness up\|down` is a stand-alone script with the same tool | same command | same answer; the script shows a notification |
| Battery | UPower's display device on the system D-Bus; warnings at 20 % and 5 %, suspend through logind at 3 % | `yamato-msg battery` | bar module hidden; "no battery" |
| Power profile | power-profiles-daemon (`org.freedesktop.UPower.PowerProfiles`) | `yamato-msg profile [next\|power-saver\|balanced\|performance]` | "power-profiles-daemon is not running"; the tile reads "No power service" |
| Media | any MPRIS player on the session bus; covers given as `http(s)` URLs are downloaded to `~/.cache/yamato/art/` | `[media] max_chars`; `yamato-msg media [play-pause\|next\|prev\|status\|spectrum]` | bar module hidden; "no player" |
| Tray | StatusNotifierItem applications; yamato serves `org.kde.StatusNotifierWatcher` itself and is its host | `yamato-msg tray` | if another watcher takes the name, yamato follows it as a host |
| Notifications | yamato takes `org.freedesktop.Notifications` from a running server (the session units also stop `mako.service`); history in `$XDG_STATE_HOME/yamato/notifications.json` | `yamato-msg notifications [clear\|list]`, `dnd` | if another server takes the name back, popups stop and the history stays |
| GPU load | amdgpu's `gpu_busy_percent` in sysfs; NVIDIA through `libnvidia-ml.so.1`, else `nvidia-smi` | `yamato-msg system` | no GPU reading |
| Keep awake | a logind idle inhibitor held by yamato | quick settings tile | — |
| Colour picker | `hyprpicker -a` | quick settings button | — |
| FPS limit (game overlay) | writes `fps_limit` to `~/.config/MangoHud/MangoHud.conf` and signals `mangohud` | overlay widget | the file is still written |
| Session menu | `systemctl suspend\|hibernate\|poweroff\|reboot`, `loginctl lock-session`, `niri action quit` | `yamato-msg toggle session` | — |

## Environment variables

| Variable | Effect |
|---|---|
| `TODOIST_API_TOKEN` | last source of the Todoist token |
| `YAMATO_STYLES` | styles directory instead of `~/.config/yamato/styles` |
| `KITTY_CONFIG_DIRECTORY` | set by the session so that kitty follows the style |
| `NIRI_SOCKET`, `HYPRLAND_INSTANCE_SIGNATURE` | how the scripts tell the compositors apart |
| `YAMATO_TEST=1` | test mode: no lock, no suspend, no night-light schedule; the notification server and the tray watcher do not take their session D-Bus names unless `YAMATO_PRIVATE_BUS=1` says the bus is private (`scripts/nested.sh`) |
