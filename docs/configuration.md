# Configuration

Reference for `~/.config/yamato/config.toml` and the other files, directories and environment variables the shell reads or writes. Every key is optional: without a config file the shell runs on the defaults listed here.

Related: [IPC commands](ipc.md), [keybinds](keybinds.md), [styles](styles.md), [integrations](integrations.md), [dependencies](dependencies.md).

## Contents

- [How the file is read](#how-the-file-is-read)
- [Sections and keys](#sections-and-keys)
- [The settings window](#the-settings-window)
- [Other files in the config directory](#other-files-in-the-config-directory)
- [services.toml](#servicestoml)
- [The on-style hook](#the-on-style-hook)
- [State and cache files](#state-and-cache-files)
- [Environment variables](#environment-variables)
- [Example](#example)

## How the file is read

- Path: `config.toml` in the config directory, `$XDG_CONFIG_HOME/yamato` (`~/.config/yamato` by default).
- Format: TOML, one table per feature. Unknown tables and keys are ignored.
- A missing key takes its default. A table that does not deserialise (for example a key of the wrong type) is ignored as a whole, its keys fall back to the defaults, and a warning is logged.
- A file that does not parse at all is treated as empty, with a warning in the log.
- The file is read once, when a feature first asks for it, and then kept in memory. It is not watched: after editing it by hand, restart the shell (`systemctl --user restart yamato.service` under niri, `yamato-hyprland.service` under Hyprland, or the Restart button in the settings window). Saving from the [settings window](#the-settings-window) re-reads the file and applies the change live.
- Two keys are always read from disk: `[general] language` (once, at start) and `[agenda] google_calendars` (before every calendar fetch).

## Sections and keys

### `[general]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `language` | string | `"auto"` | Interface language: `"auto"`, `"en"` or `"ru"`. Chosen once at start. |

With `"auto"` (or an empty or missing value) the locale decides: the first non-empty of `LC_ALL`, `LC_MESSAGES`, `LANG`; if that locale is not empty, `C` or `POSIX`, the first entry of `LANGUAGE` takes precedence over it. Only the language part is used (`ru_RU.UTF-8` is `ru`). Russian is the only translation compiled in (`po/ru.po`); any other value gives the English source text. The helper scripts and `session/hyprland/yamato.lua` read the same key.

### `[search]`

The currency converter of the search (`$100`); see [integrations.md](integrations.md#currency-rates).

| Key | Type | Default | Meaning |
|---|---|---|---|
| `currency` | string | `"auto"` | Home currency, as an ISO 4217 code (`"EUR"`). `"auto"` takes the locale's (`locale int_curr_symbol`), US dollars when the locale names none. |
| `currencies` | array of strings | `["USD", "EUR", "CNY"]` | The currencies converted to the home one and back, in this order. The home currency itself is skipped. |

### `[bar]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `hide` | array of strings | `[]` | Bar modules to leave out, by name. |
| `desktop` | boolean | `true` | Show the desktop layer (clock and player on the desktop). It is never shown in styles with the ii bar or while a style's live wallpaper is active. |

Module names accepted by `hide`, in bar order: `day`, `style_badge`, `workspaces`, `title`, `clock`, `recording`, `updates`, `next_up`, `media`, `weather`, `tray`, `resources`, `keyboard`, `vpn`, `network`, `volume`, `battery`, `notifications`, `rank`, `sidebar`. Which of them exist depends on the bar layout of the active style (see [styles](styles.md#layouts)); the settings window only offers the switches the current layout uses. Other names are kept in the list and ignored.

Independently of `hide`, the default bar drops modules on narrow outputs (for example `next_up` below 1560 px of width, `title` and `weather` below 1120 px).

### `[audio]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `step` | integer | `2` | Volume change in percent per scroll notch or key press. Values below 1 count as 1. |
| `max_volume` | integer | `150` | Upper volume limit in percent for scrolling, sliders and the `volume` / `mic` commands. Values below 1 count as 1. |

### `[media]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `max_chars` | integer | `40` | Width of the track title in the bar, in characters, before it is ellipsised. Narrow outputs cap it further. |
| `desktop_spectrum` | boolean | `true` | Draw the audio spectrum under the cover in the player. Audio-reactive wallpapers are not affected. |

### `[weather]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `lat` | float | `35.6895` | Latitude of the forecast location, degrees. |
| `lon` | float | `139.6917` | Longitude of the forecast location, degrees. |
| `name` | string | `"Tokyo"` | Place name shown with the forecast. |

See [integrations: weather](integrations.md) for the provider.

### `[night]`

Night light through `hyprsunset`; the section has no effect when the program is not installed.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `temperature` | integer | `5023` | Colour temperature in kelvin while the night light is on; clamped to 2000–6500. |
| `from` | string `"HH:MM"` | `"19:00"` | Time the night light turns on. An unparsable value falls back to the default. |
| `to` | string `"HH:MM"` | `"06:30"` | Time it turns off. |

The schedule acts only at its two edges, so a manual toggle holds until the next one.

### `[pomodoro]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `focus_min` | integer | `25` | Length of a focus phase, minutes. |
| `break_min` | integer | `5` | Length of a short break, minutes. |
| `long_break_min` | integer | `15` | Length of the long break, minutes. |
| `cycles` | integer | `4` | Focus phases before the long break. |

A key that is missing or `0` is taken from `time.pomodoro` in `~/.config/illogical-impulse/config.json` when that file exists (`focus`, `breakTime`, `longBreak` in seconds, `cyclesBeforeLongBreak`), otherwise from the defaults above. New lengths apply from the next phase.

### `[agenda]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `google_calendars` | array of strings | `[]` | Calendar ids to show when Google Calendar is used through a service account (calendars shared with that account). Not used with the `yamato google-login` sign-in. |
| `rank_thresholds` | array of 7 integers | `[1, 2, 3, 4, 5, 6, 8]` | Tasks completed in a day needed for the ranks D, C, B, A, S, SS and SSS. Must be seven non-decreasing counts starting at 1 or more, otherwise the defaults are used. |

See [integrations: calendar and tasks](integrations.md).

### `[overlay]`

The widget overlay (`yamato-msg toggle overlay`).

| Key | Type | Default | Meaning |
|---|---|---|---|
| `floating_image` | string | `""` | Picture for the "floating image" widget: a file path or an `http(s)` URL. |
| `clickthrough_opacity` | float | `0.8` | Opacity of pinned, click-through widgets while the overlay is closed; clamped to 0–1. |
| `darken_screen` | boolean | `true` | Dim the screen while the overlay is open. |

### `[crosshair]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `code` | string | `"0;P;d;1;0l;10;0o;2;1b;0"` | Crosshair of the overlay's crosshair widget, as a Valorant crosshair code. |

## The settings window

`yamato-msg toggle settings` opens it. Its first page, Appearance, shows the current style and its wallpapers (style picker, live background, gallery); the other pages edit these keys:

| Page | Keys |
|---|---|
| Bar | `general.language`, `search.currency`, `bar.desktop`, `bar.hide` (as one switch per module) |
| Sound and music | `audio.step`, `audio.max_volume`, `media.max_chars`, `media.desktop_spectrum` |
| Weather | `weather.name`, `weather.lat`, `weather.lon` |
| Light and focus | `night.temperature`, `night.from`, `night.to`, `pomodoro.focus_min`, `pomodoro.break_min`, `pomodoro.long_break_min` |
| Calendar | `agenda.google_calendars`, `agenda.rank_thresholds` |
| Widgets | `overlay.floating_image`, `overlay.clickthrough_opacity`, `overlay.darken_screen`, `crosshair.code` |
| Advanced | opens `config.toml` in the default editor (creating it if missing); restarts the shell |

`pomodoro.cycles` and `search.currencies` have no control and are edited in the file.

How Save writes the file:

- The current file is parsed first. If it does not parse, nothing is written and the error is shown.
- Values are checked before writing: `audio.step` 1–25, `audio.max_volume` 50–200, `media.max_chars` 8–120, `overlay.clickthrough_opacity` 0–1, `weather.lat` -90–90, `weather.lon` -180–180, `night.temperature` 2000–6500, `night.from` / `night.to` as `HH:MM`, the pomodoro lengths 1–180 minutes, `agenda.rank_thresholds` seven ascending positive numbers.
- A key is written only if the file already has it or its value differs from the default, so an untouched form adds nothing. Tables and keys the window does not know are kept. Names in `bar.hide` that are not bar modules are kept.
- The file is serialised again as a whole: comments and the original layout are not preserved.
- The previous file is copied to `config.toml.bak`, then the new one replaces it atomically.
- After a successful save the configuration is reloaded and applied live; the bars are rebuilt when `[bar]` or `[media]` changed. `general.language` applies after a restart.

`Ctrl+S` saves, `Ctrl+Tab` / `Ctrl+Shift+Tab` switch pages.

## Other files in the config directory

All paths are relative to `~/.config/yamato/`.

| Path | Written by | Purpose |
|---|---|---|
| `config.toml` | you, the settings window | This reference. |
| `config.toml.bak` | the settings window | The file as it was before the last save. |
| `services.toml` | you | Links on the day panel, see [below](#servicestoml). |
| `styles/` | `scripts/install.sh` (a link to the repository's `styles/`) | The styles, see [styles](styles.md). `YAMATO_STYLES` overrides the location. |
| `current/` | the shell, on every style switch | The current style's files for other programs: `niri.kdl`, `hyprland.lua`, `kitty-colors.conf`, `fuzzel.ini`, `hyprlock.conf`, `paperlock.conf`. See [styles](styles.md#files-exported-to-other-programs). |
| `on-style` | `scripts/install.sh` (copied once), then you | Hook run after a style switch, see [below](#the-on-style-hook). |
| `hypridle.conf` | `scripts/install.sh` (copied once), then you | hypridle configuration for the session. |
| `kitty/kitty.conf` | `scripts/install.sh` (a link) | kitty configuration that adds the style's colours to your own. |
| `*.lua` | you | Read by the shortcuts sheet under Hyprland, see [keybinds](keybinds.md#the-shortcuts-sheet). |
| `google-client.json`, `google-token.json`, `google-service-account.json`, `todoist-token` | you, `yamato google-login` | Credentials for the agenda, see [integrations](integrations.md). |
| `wg-meta/`, `vless/` | the VPN panel and its helper scripts | Per-profile data of the VPN panel, see [integrations](integrations.md). |

The installed session files are described in [session/README.md](../session/README.md).

## services.toml

`~/.config/yamato/services.toml` lists the links shown on the day panel (`yamato-msg toggle day`). It is an array of `[[services]]` tables; all four keys are required strings.

| Key | Meaning |
|---|---|
| `name` | Label of the link. Entries with an empty name are dropped. |
| `hint` | Second line under the label. |
| `icon` | Material Symbols icon name (for example `"monitoring"`). |
| `url` | Address opened with `xdg-open`. Must start with `https://` or `http://`, otherwise the entry is dropped. |

```toml
[[services]]
name = "Mail"
hint = "Inbox"
icon = "mail"
url = "https://mail.example.org"
```

If the file is missing, or does not parse, the panel shows no links. `yamato-msg day status` prints how many were loaded.

## The on-style hook

After every style switch, except the one at start-up, the shell runs `~/.config/yamato/on-style <style-name>` if that file exists, detached from the shell. Its exit status is not checked. The hook is not run while a style is only previewed in the picker, and not in test mode.

`scripts/install.sh` copies `session/on-style` there once. The shipped hook reloads Hyprland (`hyprctl reload`) so that the style's `current/hyprland.lua` takes effect, and contains a commented-out block that calls the style's `apps.sh` (see [styles](styles.md#optional-extras)).

## State and cache files

State, in `$XDG_STATE_HOME/yamato` (`~/.local/state/yamato` by default):

| File | Content |
|---|---|
| `style` | Name of the current style; applied at start. |
| `wallpapers/<style>` | The wallpaper chosen for that style (an absolute path), or `@live` for its live scene. |
| `dnd` | `1` or `0`: do-not-disturb, restored at start. |
| `notifications.json`, `notification-icons/` | Notification history and the icons it refers to. |
| `todo.json` | The local task list, used when no Todoist token is configured. If it does not exist but `~/.local/state/quickshell/user/todo.json` does, that file is used instead. |
| `agenda-jackpot` | Date of the last day the top rank was reached, so the effect plays once a day. |
| `overlay.json` | Open, pinned and placed widgets of the overlay. |
| `notes.txt` | Text of the overlay's notes widget. |
| `sidebar-right.json` | What the right sidebar remembers between runs. |
| `launch-history.json` | Launch counts used to order launcher results. |
| `kami-apps/` | Saved application look, written by a style's `apps.sh` (not by the shell). |

Cache, in `$XDG_CACHE_HOME/yamato` (`~/.cache/yamato` by default):

| File | Content |
|---|---|
| `weather.json` | Last forecast. |
| `agenda-google.json`, `agenda-todoist.json` | Last calendar and task snapshots. Written with mode `0600`. |
| `rates.json` | Last currency rates for the launcher. |
| `art/` | Downloaded album covers, named by the SHA-256 of their URL. |
| `frequency/` | Precomputed layers of an audio-reactive wallpaper. |
| `overlay/` | Downloaded pictures for the floating image widget. |
| `style-previews/` | Downscaled copies of large wallpapers for the style picker, the gallery and the settings window. |
| `lock-colors.conf`, `lock-bg.conf` | Written by `yamato-lock` for hyprlock (not by the shell). |

The wallpaper gallery also reads and writes the shared freedesktop thumbnail cache, `~/.cache/thumbnails/`.

Runtime files, in `$XDG_RUNTIME_DIR`:

| File | Purpose |
|---|---|
| `yamato-<WAYLAND_DISPLAY>.sock` | The IPC socket, see [IPC](ipc.md). |
| `yamato-kitty-<pid>` | Remote-control sockets of kitty instances started with the session's kitty configuration; the shell recolours them on a style switch. |
| `yamato-cava.conf` | Configuration generated for the `cava` spectrum process. |
| `yamato-record.pid` | Written by `yamato-record`; the bar's recording indicator watches it. |

Files the shell writes itself are replaced atomically (temporary file, then rename) and new ones are created with mode `0600`.

## Environment variables

Read by the shell:

| Variable | Effect |
|---|---|
| `XDG_RUNTIME_DIR` | Required. Directory of the IPC socket and of the kitty sockets. |
| `WAYLAND_DISPLAY` | Part of the IPC socket name (`wayland-0` when unset), so every Wayland session has its own shell. |
| `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_CACHE_HOME` | Base directories of the config, state and cache directories above. |
| `NIRI_SOCKET` | When set and not empty, the shell talks to niri. |
| `HYPRLAND_INSTANCE_SIGNATURE` | Otherwise, when set, the shell talks to Hyprland. With neither, the shell starts but the workspace widgets stay empty. |
| `LC_ALL`, `LC_MESSAGES`, `LANG`, `LANGUAGE` | Interface language when `[general] language` is `"auto"`. |
| `YAMATO_STYLES` | Directory of the styles instead of `~/.config/yamato/styles`. Also honoured by `yamato-wallpaper`. |
| `TODOIST_API_TOKEN` | Todoist token, used when neither `~/.config/yamato/todoist-token` nor the keyring has one. |
| `NIRI_CONFIG` | niri configuration file the shortcuts sheet reads instead of `~/.config/niri/config.kdl`. |
| `SHELL` | Shell used by the launcher to run a `sudo …` command line in a terminal. |
| `RUST_LOG` | Log filter (`env_logger` syntax). The default is `yamato=info`. Logs go to standard error, that is to the journal of the systemd unit. |
| `GSK_RENDERER` | GTK renderer. When it is `gl`, `ngl` or `cairo` and `GDK_DISABLE` is unset, the shell sets `GDK_DISABLE=vulkan`. |
| `YAMATO_TEST` | `1` marks a nested test session (`scripts/nested.sh`): the shell does not take the notification and tray names on the session bus, does not launch applications or open links, and does not save the style, the exported files or do-not-disturb. |
| `YAMATO_PRIVATE_BUS` | `1` together with `YAMATO_TEST=1`: the session bus is private to the test, so the shell may own its names there. |
| `YAMATO_TEST_CURRENT` | In test mode, the directory that receives the style's exported files instead of `~/.config/yamato/current`. |
| `YAMATO_SCENE_DECODE` | `software` makes a live scene's process decode its clips on the CPU. The shell sets it itself after a hardware decoding failure. |

Set by the shell for itself, only where the variable is not already set: `GTK_A11Y=none`, `GDK_DEBUG=no-portals`, `DISABLE_LSFGVK=1`, `MANGOHUD=0`, `ENABLE_VKBASALT=0`, and, on machines whose only GPUs are NVIDIA, `__EGL_VENDOR_LIBRARY_FILENAMES` pointing at NVIDIA's EGL vendor file. Because the portal is switched off for GTK, the icon theme, fonts, cursor and font rendering are read from the `org.gnome.desktop.interface` GSettings schema.

The systemd units and the Hyprland session file additionally set `PATH` (with `~/.local/bin` first) and `KITTY_CONFIG_DIRECTORY=~/.config/yamato/kitty`; see [session/README.md](../session/README.md).

## Example

A complete `config.toml` that uses every section. All values are examples; delete what you do not need.

```toml
[general]
language = "auto"

[search]
currency = "EUR"
currencies = ["USD", "GBP", "JPY"]

[bar]
hide = ["rank", "next_up"]
desktop = true

[audio]
step = 5
max_volume = 100

[media]
max_chars = 32
desktop_spectrum = true

[weather]
name = "Berlin"
lat = 52.52
lon = 13.405

[night]
temperature = 4500
from = "20:30"
to = "07:00"

[pomodoro]
focus_min = 50
break_min = 10
long_break_min = 20
cycles = 3

[agenda]
google_calendars = ["team@group.calendar.google.com"]
rank_thresholds = [1, 2, 3, 5, 7, 9, 12]

[overlay]
floating_image = "~/Pictures/cat.gif"
clickthrough_opacity = 0.6
darken_screen = false

[crosshair]
code = "0;P;d;1;0l;10;0o;2;1b;0"
```
