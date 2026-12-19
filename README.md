<div align="center">

<img src="assets/readme/banner.jpg" alt="yamato" width="100%">

# yamato

**A native Wayland desktop shell for niri and Hyprland, written in Rust and GTK 4.**<br>
Bar, panels, launcher, notifications, lock screens and eleven switchable styles in one binary.

[![Rust](https://img.shields.io/badge/Rust-2024-b7410e?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![GTK 4](https://img.shields.io/badge/GTK-4.24-4a86cf?logo=gtk&logoColor=white)](https://gtk.org)
[![Wayland](https://img.shields.io/badge/Wayland-layer--shell-ffbc00?logo=wayland&logoColor=black)](https://wayland.freedesktop.org)
[![niri](https://img.shields.io/badge/niri-26.04+-d75f5f)](https://github.com/YaLTeR/niri)
[![Hyprland](https://img.shields.io/badge/Hyprland-Lua_config-58e1ff?logo=hyprland&logoColor=black)](https://hyprland.org)
[![License](https://img.shields.io/badge/license-GPL--3.0--or--later-3da639?logo=gnu&logoColor=white)](LICENSE)

**English** · [Русский](README.ru.md)

</div>

<p align="center">
  <img src="assets/readme/hero.jpg" alt="The Miku style: split bar, desktop clock and player over a live wallpaper" width="100%">
</p>

## Contents

- [What it is](#what-it-is)
- [Features](#features)
- [Styles](#styles)
- [Screenshots](#screenshots)
- [Install](#install)
- [First steps](#first-steps)
- [Configuration](#configuration)
- [Documentation](#documentation)
- [Credits](#credits)
- [License](#license)

## What it is

yamato draws everything around your windows: the bar, the side panels, the
launcher, notifications, the on-screen display, the session menu, the wallpaper
and the lock screen. It is a single GTK 4 program that talks to the compositor
directly (niri's socket or Hyprland's), with no QML, no JavaScript and no
widget configuration language to learn.

A **style** changes all of it at once: colours, fonts, the layout of the bar,
motion, the wallpaper album, the terminal and launcher colours, the compositor's
borders and the lock screen. Eleven styles are bundled, and a new one is a
folder with a `meta.toml` and a CSS file.

The interface is in English and Russian.

## Features

| | |
|---|---|
| 🧭 **Bar in four layouts** | A classic top bar, an island bar, a split bar of floating groups and a vertical rail. The style picks the layout; modules can be hidden in the settings. |
| 🔎 **Launcher and search** | Applications by category, open windows, calculator, currency converter, shell commands, clipboard history, emoji and actions, all from one field (`Super+D`). |
| 🔔 **Notifications** | A full notification server: popups with actions, a history panel, do not disturb. |
| 🎛 **Quick settings** | Volume and microphone, brightness (backlight and DDC/CI), night light, keep awake, focus timer, Wi-Fi, Bluetooth and VPN. |
| 📅 **Calendar, tasks, weather** | A month view with optional Google Calendar, a task list (local or Todoist) and an Open-Meteo forecast with a drawn sky. |
| 🎵 **Media** | A player card for any MPRIS player, a desktop player, and a `cava` spectrum shared by every widget. |
| 🖼 **Live wallpapers** | Each of the 44 bundled pictures has its own arrangement of light that follows the music: neon, candles, stars, headlights. Styles can also ship parallax sheets or a video scene. |
| 🎨 **Style picker** | A carousel with a live preview of each style on your desktop; `Enter` applies, `Esc` puts everything back. |
| 🗂 **Wallpaper gallery** | Albums of every style, your own folders, search, dark and light mode, random pictures from Konachan. |
| 🖥 **System monitor** | Load history, CPU, GPU, memory, temperatures, disks and the heaviest processes. |
| 🎮 **Widget overlay** | Recorder, volume mixer, crosshair, notes, FPS and load graphs over a running game (`Super+G`). |
| 📸 **Capture** | Region and screen recording with or without sound, screenshots, text recognition, Google Lens, song recognition. |
| 🌐 **Network** | Wi-Fi, wired details and DNS switching, WireGuard, NetworkManager and VLESS profiles in one VPN panel. |
| 🔒 **Lock screens** | Every style has its own `hyprlock` screen with the same clock, colours and typed-out lines. |
| ⌨️ **Shortcut sheet** | Reads your compositor config and shows what is really bound (`Super+/`). |
| ⚙️ **Settings window** | The everyday keys of `config.toml` can also be changed with the mouse (`Super+I`). |
| 🧩 **Scriptable** | `yamato-msg` opens panels, switches styles and reads state from your own scripts and binds. |

More in [docs/integrations.md](docs/integrations.md): what each feature needs
and what happens when it is absent. Nothing optional is required to start.

## Styles

Switch with `Super+Alt+W` or `yamato-msg style <name>`.

<table>
  <tr>
    <td align="center" width="33%"><img src="assets/readme/style-yuki.jpg" alt="Yuki"><br><b>雪 Yuki</b><br><sub>Winter night, ice blue and lantern amber. The default.</sub></td>
    <td align="center" width="33%"><img src="assets/readme/style-fuyu.jpg" alt="Fuyu"><br><b>冬 Fuyu</b><br><sub>A warm room in winter: garland, candle, snow outside.</sub></td>
    <td align="center" width="33%"><img src="assets/readme/style-miku.jpg" alt="Miku"><br><b>初音ミク Miku</b><br><sub>Teal and coral, a split bar, clock and player on the desktop.</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="assets/readme/style-akane.jpg" alt="Akane"><br><b>茜 Akane</b><br><sub>Sunset red on dark ink with a vertical rail.</sub></td>
    <td align="center"><img src="assets/readme/style-nagi.jpg" alt="Nagi"><br><b>凪 Nagi</b><br><sub>Pine ink, jade water and a vermilion seal.</sub></td>
    <td align="center"><img src="assets/readme/style-ii.jpg" alt="ii"><br><b>✦ ii</b><br><sub>Material 3 islands, after illogical-impulse.</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="assets/readme/style-kami.jpg" alt="Kami"><br><b>紙 Kami</b><br><sub>Ink on paper, with ASCII landscapes on parallax sheets.</sub></td>
    <td align="center"><img src="assets/readme/style-yoru.jpg" alt="Yoru"><br><b>夜 Yoru</b><br><sub>Chalk on slate, the night twin of Kami.</sub></td>
    <td align="center"><img src="assets/readme/style-sumi.jpg" alt="Sumi"><br><b>墨 Sumi</b><br><sub>Monochrome, flat and quiet. The smallest style.</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="assets/readme/style-dmc.jpg" alt="DMC"><br><b>魔 DMC</b><br><sub>Graphite, bone and one crimson. Square and loud.</sub></td>
    <td align="center"><img src="assets/readme/style-shinigami.jpg" alt="Shinigami"><br><b>死神 Shinigami</b><br><sub>Black glass, notebook white and apple red.</sub></td>
    <td align="center"><sub>Yours goes here:<br><a href="docs/styles.md#make-your-own-style">make your own style</a></sub></td>
  </tr>
</table>

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="assets/readme/panel-overview.jpg" alt="Launcher and search"><br><sub><b>Launcher and search</b></sub></td>
    <td width="50%"><img src="assets/readme/panel-styles.jpg" alt="Style picker"><br><sub><b>Style picker</b> with a live preview</sub></td>
  </tr>
  <tr>
    <td><img src="assets/readme/panel-agenda.jpg" alt="Calendar, tasks and weather"><br><sub><b>Calendar, tasks and weather</b></sub></td>
    <td><img src="assets/readme/panel-wallpaper.jpg" alt="Wallpaper gallery"><br><sub><b>Wallpaper gallery</b></sub></td>
  </tr>
  <tr>
    <td><img src="assets/readme/panel-notifications.jpg" alt="Notifications"><br><sub><b>Notifications</b></sub></td>
    <td><img src="assets/readme/panel-settings.jpg" alt="Settings"><br><sub><b>Settings</b></sub></td>
  </tr>
  <tr>
    <td><img src="assets/readme/panel-session.jpg" alt="Session menu"><br><sub><b>Session menu</b></sub></td>
    <td><img src="assets/readme/panel-keys.jpg" alt="Shortcut sheet"><br><sub><b>Shortcut sheet</b>, read from your compositor config</sub></td>
  </tr>
</table>

### Live wallpapers

A picture from a style's album is not left still: the shell draws its own light over it, and that light follows the music. Some styles add a scene of their own.

<table>
  <tr>
    <td width="50%"><img src="assets/readme/live-miku.webp" alt="Miku: the Frequency wallpaper moving with the music"><br><sub><b>Miku</b>: wind in the hair, breath and a spectrum along the horizon</sub></td>
    <td width="50%"><img src="assets/readme/live-dmc.webp" alt="DMC: a wave of light running along the wings"><br><sub><b>DMC</b>: a wave from the center to the wing tips</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="assets/readme/live-fuyu.webp" alt="Fuyu: a garland, snow and a candle"><br><sub><b>Fuyu</b>: a garland under the bar, snow, a candle and soft lights</sub></td>
    <td width="50%"><img src="assets/readme/live-kami.webp" alt="Kami: paper sheets sliding as the workspace changes"><br><sub><b>Kami</b>: paper sheets that slide as you change workspace, with tasks pinned as notes</sub></td>
  </tr>
</table>

<sub>Recorded with a made-up spectrum; on a desktop the light follows whatever is playing.</sub>

### Lock screens

<table>
  <tr>
    <td width="50%"><img src="assets/readme/lock-yuki.jpg" alt="Yuki lock screen"><br><sub><b>Yuki</b>: clock, weather, player and a line that types itself</sub></td>
    <td width="50%"><img src="assets/readme/lock-shinigami.jpg" alt="Shinigami lock screen"><br><sub><b>Shinigami</b>: a notebook with its rules</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="assets/readme/lock-dmc.jpg" alt="DMC lock screen"><br><sub><b>DMC</b></sub></td>
    <td width="50%"><img src="assets/readme/lock-miku.jpg" alt="Miku lock screen"><br><sub><b>Miku</b></sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="assets/readme/lock-kami.jpg" alt="Kami lock screen: Paperlock"><br><sub><b>Kami</b>: Paperlock, a typewriter clock, a cat on the password line and ASCII sheets that change by themselves</sub></td>
    <td width="50%"><img src="assets/readme/lock-yoru.jpg" alt="Yoru lock screen: Paperlock in the dark"><br><sub><b>Yoru</b>: the same lock in chalk on slate</sub></td>
  </tr>
</table>

## Install

yamato is built from source. It needs **niri 26.04 or newer**, or **Hyprland
with the Lua configuration** (developed on 0.57), and a systemd user session.

### 1. Dependencies

On Arch Linux:

```sh
# to build and start
sudo pacman -S --needed rust gtk4 gtk4-layer-shell libpulse

# what the session files and the bundled styles expect
sudo pacman -S --needed awww hyprlock hypridle kitty fuzzel cava jq libnotify \
    wl-clipboard cliphist grim slurp playerctl \
    noto-fonts noto-fonts-cjk ttf-jetbrains-mono-nerd ttf-ibm-plex ttf-material-symbols-variable
```

On other distributions install the same programs under their own names; GTK
4.24 and Rust 1.88 are the oldest versions that work. Everything else (screen
recording, OCR, VPN helpers, DDC brightness and so on) is optional and listed in
[docs/dependencies.md](docs/dependencies.md) with the feature it serves.

### 2. Build

```sh
git clone https://github.com/mansur54321/yamato.git
cd yamato
cargo build --release
```

### 3. Install for your user

```sh
scripts/install.sh --dry-run   # shows every action, changes nothing
scripts/install.sh             # or --niri / --hyprland to choose explicitly
```

The installer never asks for root and never edits your compositor config. It
links the binaries and helper scripts into `~/.local/bin`, the styles into
`~/.config/yamato/styles`, the systemd user unit and one compositor file with
the shell's rules and shortcuts. Anything it would replace is kept as
`<file>.bak-<date>`, and `scripts/install.sh --uninstall` takes it all out
again. Because the files are links, `git pull && cargo build --release` updates
the install.

### 4. Hook it into the compositor

**niri**: add one line to `~/.config/niri/config.kdl` (a starting config is
copied for you if you have none):

```kdl
include "yamato.kdl"
```

**Hyprland**: add one line at the end of `~/.config/hypr/hyprland.lua`:

```lua
dofile(os.getenv("HOME") .. "/.config/hypr/yamato.lua")
```

Log out and back in. The shell starts as a systemd user service
(`yamato.service` under niri, `yamato-hyprland.service` under Hyprland) and
restarts if it ever crashes. What each installed file does is described in
[session/README.md](session/README.md).

## First steps

| Keys | |
|---|---|
| `Super+D` | Launcher and search |
| `Super+Alt+W` | Style picker |
| `Ctrl+Super+T` | Wallpaper gallery |
| `Super+N` | Notifications |
| `Super+O` | Calendar and tasks |
| `Super+M` | Media player |
| `Super+B` | System monitor |
| `Super+G` | Widget overlay |
| `Super+I` | Settings |
| `Super+L` | Lock |
| `Ctrl+Alt+Delete` | Session menu |
| `Super+/` | Every shortcut |

The full list for both compositors, and how to change it, is in
[docs/keybinds.md](docs/keybinds.md). Everything a key does can also be done
from a terminal:

```sh
yamato-msg style miku          # switch the style
yamato-msg toggle agenda       # open or close a panel
yamato-msg overview search ";" # open the search on the clipboard history
```

## Configuration

Settings live in `~/.config/yamato/config.toml`. The file is optional, is
reloaded when it changes, and the settings window writes the same keys.

```toml
[general]
language = "auto"      # "en", "ru", or "auto" to follow the locale

[weather]
lat = 52.52
lon = 13.405
name = "Berlin"

[bar]
desktop = true         # the clock and player on the desktop
```

Every section and key: [docs/configuration.md](docs/configuration.md).

## Documentation

| | |
|---|---|
| [docs/configuration.md](docs/configuration.md) | `config.toml`, state and cache files, environment variables |
| [docs/keybinds.md](docs/keybinds.md) | Default shortcuts for niri and Hyprland |
| [docs/styles.md](docs/styles.md) | How styles work and how to write one |
| [docs/ipc.md](docs/ipc.md) | Every `yamato-msg` command |
| [docs/integrations.md](docs/integrations.md) | Optional services and tools: calendar, VPN, capture, lock |
| [docs/dependencies.md](docs/dependencies.md) | Build and runtime dependencies, fonts |
| [session/README.md](session/README.md) | The files the installer puts in place |

For development there is a test stand, `scripts/nested.sh`, that runs the shell
inside a nested niri with its own D-Bus session, so it never touches the
running desktop. `cargo test` runs the unit tests, including a check that every
text of the interface has a translation in `po/ru.po`.

## Credits

- **[illogical-impulse](https://github.com/end-4/dots-hyprland)** by end-4. The
  `ii` style, the island bar, both sidebars, the overview and the overlay follow
  its design, and the `ii` style reads its generated Material palette when it is
  installed. The spark icon comes from it.
- **[niri](https://github.com/YaLTeR/niri)** and
  **[Hyprland](https://github.com/hyprwm/Hyprland)**, with `hyprlock`,
  `hypridle` and `hyprsunset`; **[awww](https://codeberg.org/LGFae/awww)** for
  wallpapers; **[cava](https://github.com/karlstav/cava)** for the spectrum;
  **[gtk4-layer-shell](https://github.com/wmww/gtk4-layer-shell)**.
- **Wallpapers.** The bundled illustrations belong to their artists. Each
  style's `ART.md` (for example [styles/yuki/ART.md](styles/yuki/ART.md)) lists
  every picture with its source. If one of them is yours and you want it
  credited differently or removed, open an issue.
- **Fonts and icons.** Material Symbols, Noto, JetBrains Mono, IBM Plex and the
  other families named in [docs/dependencies.md](docs/dependencies.md#fonts);
  UnifrakturCook is bundled under the SIL Open Font License.
- **Characters.** Hatsune Miku is © Crypton Future Media, INC.; Devil May Cry
  is © CAPCOM; DEATH NOTE is © Tsugumi Ohba, Takeshi Obata / Shueisha. The
  styles named after them are fan works. This project is not affiliated with or
  endorsed by any of these companies.

## License

The code is free software under the **GNU General Public License, version 3 or
later**; see [LICENSE](LICENSE). The bundled illustrations are not covered by
it and remain the property of their authors.
