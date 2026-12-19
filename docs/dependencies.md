# Dependencies

What yamato needs to build, what it needs to start, and which programs, services and fonts single features use.

Conventions:

- Arch Linux package names are given where they are certain; an empty cell means the name was not confirmed.
- In the "Called from" columns `features/…` is short for `src/features/…`, and `yamato-*.sh` for `scripts/yamato-*.sh`.
- What each feature does with these programs is described in [integrations.md](integrations.md); settings are in [configuration.md](configuration.md), style files in [styles.md](styles.md), the installed session files in [../session/README.md](../session/README.md).

## Build

| Fact | Source |
|---|---|
| Rust edition 2024; no `rust-version` key and no `rust-toolchain` file | `Cargo.toml`, repository root |
| Two binaries: `yamato` (`default-run`) and `yamato-msg` (`src/bin/yamato-msg.rs`, links no GTK) | `Cargo.toml` |
| No top-level `build.rs`; code generation happens in dependency build scripts and macros | repository root |
| Release profile: fat LTO, one codegen unit, stripped, `panic = "abort"` | `Cargo.toml` |

```sh
cargo build --release
```

No minimum compiler version is pinned. Edition 2024 needs Rust 1.85, and the sources use `let` chains, which need Rust 1.88; the dependencies may ask for a newer compiler (Arch: `rust` or `rustup`).

### System libraries

The `*-sys` crates in `Cargo.lock` locate their libraries with `pkg-config` (crates `system-deps` and `pkg-config`; Arch: `pkgconf`), so the development files of each library must be installed.

| Crate (`Cargo.lock`) | Library | Arch package |
|---|---|---|
| `glib-sys`, `gobject-sys`, `gio-sys`, `glib-unix-sys` 0.22 | GLib, GObject, GIO | `glib2` |
| `gtk4-sys`, `gdk4-sys`, `gsk4-sys` 0.11 | GTK 4 (`gtk4`) | `gtk4` |
| `gdk4-wayland-sys` 0.11 | GTK 4 Wayland backend (`gtk4-wayland`) | `gtk4`, `wayland` |
| `gtk4-layer-shell-sys` 0.6 | gtk4-layer-shell (`gtk4-layer-shell-0`) | `gtk4-layer-shell` |
| `cairo-sys-rs` 0.22 | cairo, cairo-gobject | `cairo` |
| `pango-sys` 0.22 | Pango | `pango` |
| `gdk-pixbuf-sys` 0.22 | gdk-pixbuf | `gdk-pixbuf2` |
| `graphene-sys` 0.22 | Graphene (`graphene-gobject-1.0`) | `graphene` |
| `libpulse-sys` 1.23 | `libpulse` | `libpulse` |
| `libpulse-mainloop-glib-sys` 1.22 | `libpulse-mainloop-glib` | `libpulse` |
| `wayland-sys` 0.31 (feature `dlopen`) | `libwayland-client`, opened at run time instead of linked | `wayland` |
| `ring` 0.17 | none; its C and assembly sources are compiled through the `cc` crate, so a C compiler is needed | `gcc` |

Notes:

- The `gtk4` crate is built with its `v4_24` feature (it is also on for `gtk4-sys` and `gdk4-sys`), so the GTK 4.24 API is bound at build time and GTK 4.24 or newer is needed.
- `wayland-sys` uses `dlopen` on purpose: linking `libwayland-client` directly would put it before gtk4-layer-shell (comment in `Cargo.toml`).
- The HTTP client (`ureq`) uses `rustls` with `ring` and the bundled `webpki-roots`; OpenSSL is not used.
- `po/ru.po` and the feature style sheets are compiled into the binary with `include_str!`; gettext tools are not needed.

### Wayland protocols

Two protocol descriptions in `protocols/` are turned into Rust at compile time by the `wayland_scanner::generate_interfaces!` and `generate_client_code!` macros (crate `wayland-scanner`). The `wayland-scanner` program is not needed to build yamato.

| File | Used by |
|---|---|
| `protocols/hyprland-focus-grab-v1.xml` | `src/focus_grab.rs` |
| `protocols/hyprland-global-shortcuts-v1.xml` | `src/global_shortcuts.rs` |

### `scripts/install.sh`

The script compiles nothing: it expects `target/release/yamato` and `target/release/yamato-msg` and prints a note when they are missing. It is a bash script that must not run as root and uses coreutils, `awk`, `sed`, `grep` and `systemctl --user` (`daemon-reload`, and `add-wants niri.service yamato.service` under niri). What it links and copies is listed in [../session/README.md](../session/README.md); it also links `styles/YamatoDial.ttf` into `~/.local/share/fonts/yamato/`.

At the end it looks for these commands and prints a note for each one that is missing:

| Reported as | Commands |
|---|---|
| needed | `awww-daemon`, `hyprlock`, `hypridle` |
| optional | `cava`, `cliphist`, `wl-copy`, `grim`, `slurp`, `jq`, `playerctl`, `nmcli` |

### Development tools

| Script | Purpose | Needs |
|---|---|---|
| `scripts/nested.sh` | Runs a debug build inside a nested niri, opened as a window of a host Hyprland session | `niri`, `hyprctl`, `systemd-run`, `systemctl`, `journalctl`, `awww-daemon`, `awww`, `flock`; per subcommand: `dbus-daemon` (private bus), `wtype` (keys), `grim` and `magick` (shot), `jq` (pointer) |
| `scripts/vptr.c` | Virtual pointer for `nested.sh pointer`, built on first use | `wayland-scanner` (on `scripts/wlr-virtual-pointer-unstable-v1.xml`), `cc`, `libwayland-client` |
| `scripts/tests/test_agent_usage.py` | Tests of `scripts/agent_usage.py` | Python standard library (`unittest`) |
| `scripts/yamato-clock-font.py` | Rebuilds `styles/YamatoDial.ttf` from the digit outlines in `src/features/miku/face.rs` | Python module `fontTools` (`python-fonttools`) |
| `styles/kami/gen_wall.py` | Redraws the sheets of kami and yoru | Python modules `numpy`, `PIL` (`python-numpy`, `python-pillow`), a font file as argument |
| `styles/kami/icons.py` | Builds the grey icon themes `Kami` and `Yoru` in `~/.local/share/icons` | Papirus in `/usr/share/icons` (`papirus-icon-theme`), `gtk-update-icon-cache` |
| `styles/shinigami/lock/book.py` | Redraws `lock/book.png` | Python module `PIL`, the bundled UnifrakturCook font |
| `styles/shinigami/clips/make.sh` | Makes `clips/opening.mp4`, which is not in the repository | `yt-dlp`, `ffmpeg`, `ffprobe`, `awk` |
| `styles/fuyu/gen/*.py` | How fuyu's wallpapers were made | Python standard library, an online image API and its key in the environment (see the scripts) |

None of these is needed to run the shell.

## Required at runtime

Needed for the binary to start:

| Dependency | Arch package | Why |
|---|---|---|
| GTK 4.24 or newer with the Wayland backend | `gtk4` | The whole interface. Without a display the shell exits (`src/app.rs`). |
| gtk4-layer-shell | `gtk4-layer-shell` | Bar, panels, OSD, notification popups and overlays are layer-shell surfaces. |
| `libpulse`, `libpulse-mainloop-glib` | `libpulse` | Linked into the binary, so they must be present for it to load. A running sound server is optional (see Media). |
| `libwayland-client` | `wayland` | Opened at run time by `wayland-sys`. |
| `XDG_RUNTIME_DIR` | | The IPC socket `yamato-<display>.sock` is created there; the shell does not start without it (`src/msg.rs`, `src/ipc.rs`). |
| A style | | Read from `~/.config/yamato/styles` (or `YAMATO_STYLES`); `install.sh` links that directory to `styles/`. With no loadable style an error is logged and only the built-in copy of `styles/base.css` applies (`src/style.rs`). |

What the shell and the installed session files are written for:

| Dependency | Arch package | Why | Without it |
|---|---|---|---|
| niri or Hyprland | `niri`, `hyprland` | Workspaces, windows, keyboard layout, starting programs and logging out go through niri's socket (`NIRI_SOCKET`) or Hyprland's (`HYPRLAND_INSTANCE_SIGNATURE`); `src/niri.rs`, `src/hypr.rs`. The session files target niri 26.04 or newer (`session/niri/yamato.kdl`) and a Hyprland with a Lua config, 0.57 or newer (`session/hyprland/yamato.lua`). | The shell starts, logs a warning and leaves the workspace widgets empty. |
| D-Bus session bus | `dbus` | Notification server, tray, media players. | The shell starts; notifications are not served, tray and players stay empty. |
| systemd user manager | `systemd` | The shell runs as `yamato.service` or `yamato-hyprland.service` (`session/systemd/`), restarts itself with `systemctl --user restart`, and starts programs in their own scope with `systemd-run --user --scope`, so they outlive a restart of the shell (`src/util.rs`). | When `systemd-run` is not found programs are started directly; `install.sh` cannot set the session up. |
| `awww`, `awww-daemon` | `awww` | Wallpaper of the styles and of the gallery (`src/style.rs`); started by `session/niri/yamato.kdl` and `session/systemd/yamato-awww.service`. | The style's wallpaper is not set. |
| `hyprlock` | `hyprlock` | Lock screen, started by `yamato-lock.sh` with the current style's `hyprlock.conf`. | Nothing locks. |
| `hypridle` | `hypridle` | Idle lock and the handler of `loginctl lock-session` (`session/hypridle.conf`). | No idle lock; the lock shortcuts start `yamato-lock` themselves. |

## Optional at runtime

Every program below is looked up when its feature is used. The helper scripts are bash scripts that source `scripts/i18n.sh` (bash, `sed`, coreutils); `install.sh` links them into `~/.local/bin` without the `.sh`. The shell calls them by those names, and `yamato-dns` and `yamato-wallpaper` by the full path `~/.local/bin/…`.

### Session and compositor

| Command or service | Arch package | Feature | Called from |
|---|---|---|---|
| `niri msg`, `hyprctl` | `niri`, `hyprland` | Focused output, window list and dispatchers in the scripts (the shell itself uses the sockets) | `yamato-kill.sh`, `yamato-shot.sh`, `yamato-record.sh`, `yamato-windows.sh`, `yamato-wallpaper.sh`, `yamato-lock.sh`, `session/on-style` |
| `systemctl`, `systemd-run`, `loginctl` | `systemd` | Session menu (suspend, hibernate, power off, reboot, firmware setup), lock (`loginctl lock-session`), restart of the shell, scopes | `src/util.rs`, `features/session/power.rs`, `features/overview/mod.rs`, `features/quick/controls.rs`, `yamato-suspend.sh`, `session/niri/yamato.kdl`, `session/hyprland/yamato.lua` |
| `kitty`, `kitten` | `kitty` | Terminal for terminal applications and `sudo` commands from the search (`kitty -1`, fixed in the code); recolouring open terminals on a style switch (`kitten @`); log viewer of the updates chip | `features/overview/search.rs`, `features/overview/mod.rs`, `src/style.rs`, `features/ii_bar/afk.rs`, `session/kitty/kitty.conf`, `session/niri/config.kdl` |
| `xdg-open` | `xdg-utils` | Links, folders, the settings file, sign-in pages | `src/util.rs`, `features/agenda/login.rs`, `features/overlay/recorder.rs`, `features/settings/mod.rs`, `yamato-lens.sh`, `session/niri/config.kdl` |
| `gio launch` | `glib2` | Starts desktop applications in their own scope; falls back to the entry's command line | `src/util.rs`, `yamato-apps.sh` |
| `sh`, `bash` | `bash` | Shell lines and `$` commands of the search | `src/util.rs`, `features/overview/mod.rs`, every script |
| `fish` or `$SHELL` | `fish` | `sudo …` typed in the search runs in a terminal with the login shell | `features/overview/search.rs` |
| `notify-send` | `libnotify` | Messages of the scripts | `yamato-brightness.sh`, `-kill`, `-lens`, `-ocr`, `-osk`, `-record`, `-shot`, `-songrec`, `-wallpaper` |
| `jq` | `jq` | JSON in the scripts | `yamato-kill.sh`, `-shot`, `-record`, `-windows`, `-wallpaper`, `-lock`, `-lock-info`, `-songrec`, `styles/kami/apps.sh` |
| `pidof`, `pkill`, `pgrep` | `procps-ng` | Single-instance checks, stopping `hyprsunset`, signalling MangoHud | scripts, `features/quick/night.rs`, `features/overlay/fps.rs`, session files |
| `timeout`, `flock`, `setsid` | `coreutils`, `util-linux` | Time limits and locks around other commands | `features/day.rs`, `features/day/limits.rs`, `features/overview/grid.rs`, scripts |
| `python3` 3.11 or newer | `python` | `yamato-vless`, metadata in `yamato-wg-profile`, the activity chart of the day panel; standard library only | `scripts/yamato-vless.py`, `yamato-wg-profile.sh`, `features/day.rs` (`scripts/agent_usage.py`) |
| GSettings schema `org.gnome.desktop.interface` | `gsettings-desktop-schemas`, `dconf` | Icon theme, font, cursor and hinting; skipped when the schema is not installed | `src/app.rs` |
| `playerctl`, `wpctl` | `playerctl`, `wireplumber` | Media and volume keys of the starting niri config | `session/niri/config.kdl` |

### Wallpaper and lock

| Command or service | Arch package | Feature | Called from |
|---|---|---|---|
| `awww` | `awww` | Sets and reads the wallpaper (`awww img`, `awww query`), only when the command is installed | `src/style.rs`, `yamato-wallpaper.sh`, `yamato-lock.sh` |
| `hyprlock` | `hyprlock` | Lock screens of the styles | `yamato-lock.sh`, `yamato-suspend.sh`, `styles/*/hyprlock.conf`, `styles/*/paperlock.conf`, `styles/lock-*.conf` |
| `magick` | `imagemagick` | Paperlock's still sheet (kami, yoru) when the live sheets do not show through the lock; without it the sheet is blank | `yamato-paperlock.sh` |
| `playerctl` | `playerctl` | Track line and player buttons on the lock screen | `yamato-lock-info.sh` |
| `cava` | `cava` | Spectrum on the lock screen | `yamato-lock-info.sh` (`cava-run`) |
| `curl`, `md5sum`, `find` | `curl`, `coreutils`, `findutils` | `yamato-wallpaper konachan`: a random picture from konachan.net | `yamato-wallpaper.sh`, `features/wallpaper/mod.rs` |
| GStreamer decoder for H.264 | `gst-libav` | Clips of a style's `[scene]` (shinigami) are played with `gtk::MediaFile`, GTK's media backend; a clip that cannot be played leaves the still wallpaper | `features/scene/mod.rs` |
| gdk-pixbuf loaders | `librsvg`, `webp-pixbuf-loader`, `libavif` | The gallery lists `jpg`, `jpeg`, `png`, `webp`, `avif`, `bmp`, `svg`; SVG, WebP and AVIF need their loader | `features/wallpaper/mod.rs`, `features/wallpaper/thumbs.rs`, `features/paper/mod.rs` |
| `gsettings`, `kreadconfig6`, `kwriteconfig6`, `plasma-apply-colorscheme` | `glib2`, `kconfig`, `plasma-workspace` | `apps.sh` of kami and yoru: GTK theme `adw-gtk3` (`adw-gtk-theme`), Qt colour scheme, icon theme (`papirus-icon-theme` as fallback). Off until enabled in `on-style` | `styles/kami/apps.sh`, `session/on-style` |

### Network

| Command or service | Arch package | Feature | Called from |
|---|---|---|---|
| `nmcli` | `networkmanager` | Wi-Fi list, connect and disconnect, VPN profiles, DNS switcher | `features/network/wifi.rs`, `features/network/panel.rs`, `features/network/vpn.rs`, `yamato-dns.sh`, `scripts/yamato-vless.py` |
| `nm-connection-editor` | `nm-connection-editor` | Settings button of the network panel | `features/network/panel.rs` |
| `wg`, `wg-quick` | `wireguard-tools` | Live WireGuard details (`sudo -n wg show all dump`), adding `wg-quick@` profiles | `features/network/vpn.rs`, `yamato-wg-profile.sh` |
| `sudo` | `sudo` | `sudo -n wg show`; never prompts | `features/network/vpn.rs` |
| `pkexec` | `polkit` | Root part of `yamato-wg-profile` | `yamato-wg-profile.sh` |
| `ip` | `iproute2` | WireGuard addresses, routes | `features/network/vpn.rs`, `yamato-dns.sh`, `scripts/yamato-vless.py` |
| `resolvectl` | `systemd` | DNS switcher when `/etc/resolv.conf` belongs to systemd-resolved | `yamato-dns.sh` |
| `xray` | | VLESS profiles | `scripts/yamato-vless.py` |
| `warp-cli` | | WARP toggle, shown only when the command exists | `features/quick/mod.rs`, `features/quick/controls.rs`, `features/sidebar_right/toggles.rs` |
| `zenity` | `zenity` | Password prompt of the `wifi-vpn` profile front end | `scripts/wifi-vpn/profiles-askpass` |

### Capture tools

| Command or service | Arch package | Feature | Called from |
|---|---|---|---|
| `grim` | `grim` | Screenshots, OCR, Lens; window pictures of the workspace overview (`grim -T`) | `yamato-shot.sh`, `yamato-ocr.sh`, `yamato-lens.sh`, `features/overview/grid.rs` |
| `slurp` | `slurp` | Region selection | `yamato-shot.sh`, `yamato-ocr.sh`, `yamato-lens.sh`, `yamato-record.sh` |
| `hyprpicker` | `hyprpicker` | Colour picker (`hyprpicker -a`); freezes the screen during a region selection when installed | `features/quick/controls.rs`, `yamato-shot.sh`, `yamato-ocr.sh`, `yamato-lens.sh` |
| `swappy` | `swappy` | `yamato-shot edit` | `yamato-shot.sh` |
| `tesseract` and language data | `tesseract`, `tesseract-data-eng` | Text recognition, with every installed language | `yamato-ocr.sh` |
| `gpu-screen-recorder` or `wf-recorder` | `gpu-screen-recorder`, `wf-recorder` | Screen recording; the first one is preferred when installed | `yamato-record.sh` |
| `ffmpeg`, `ffprobe` | `ffmpeg` | Check and remux of a finished recording; MP3 for track recognition | `yamato-record.sh`, `yamato-songrec.sh` |
| `pactl`, `parec` | `libpulse` | Sound sources of a recording, capture for track recognition | `yamato-record.sh`, `yamato-songrec.sh` |
| `songrec` | `songrec` | Track recognition from the search panel | `yamato-songrec.sh`, `features/overview/mod.rs` |
| `curl` | `curl` | Upload to Google Lens; download of an overlay image given as URL | `yamato-lens.sh`, `features/overlay/image.rs` |
| `xdg-user-dir` | `xdg-user-dirs` | Pictures and Videos folders | `yamato-shot.sh`, `yamato-record.sh` |

### Launcher and clipboard

| Command or service | Arch package | Feature | Called from |
|---|---|---|---|
| `cliphist` | `cliphist` | Clipboard history in the search; filled by `wl-paste --watch cliphist store` | `features/overview/mod.rs`, `yamato-clipboard.sh`, `session/niri/yamato.kdl`, `session/hyprland/yamato.lua` |
| `wl-copy`, `wl-paste` | `wl-clipboard` | Copying from panels and scripts | `features/overview/mod.rs`, `features/notifications/card.rs`, `features/network/panel.rs`, `features/network/vpn.rs`, `features/system/panel.rs`, scripts |
| `qalc` | `libqalculate` | Calculator in the search | `features/overview/mod.rs`, `yamato-apps.sh` |
| `fuzzel` | `fuzzel` | Standalone launcher, window switcher, emoji picker, `yamato-wallpaper pick`; each style ships a `fuzzel.ini` | `yamato-launcher.sh`, `yamato-windows.sh`, `yamato-emoji.sh`, `yamato-wallpaper.sh` |
| `rofi` | `rofi` | Standalone application menu and clipboard picker | `yamato-apps.sh`, `yamato-clipboard.sh` |
| `magick` | `imagemagick` | Thumbnails in the clipboard picker | `yamato-clipboard.sh` |
| `wvkbd-mobintl` | | On-screen keyboard | `yamato-osk.sh` |

### Media

| Command or service | Arch package | Feature | Called from |
|---|---|---|---|
| PulseAudio-compatible server | `pipewire-pulse` | Volume, devices and application streams; the client reconnects with a backoff while no server answers | `features/audio/pulse.rs` |
| `cava` | `cava` | Spectrum in the media panel and on the desktop; hidden without it | `features/media/cava.rs`, `features/media/mod.rs`, `features/media/frequency.rs` |
| MPRIS players | | Media panel and bar module, see D-Bus services | `features/media/mpris.rs` |

### System

| Command or service | Arch package | Feature | Called from |
|---|---|---|---|
| `ddcutil` | `ddcutil` | Brightness of external monitors over DDC/CI | `features/power/screens.rs`, `yamato-brightness.sh` |
| `hyprsunset` | `hyprsunset` | Night light; the toggle is disabled without it | `features/quick/night.rs`, `features/sidebar_right/toggles.rs` |
| `libnvidia-ml.so.1`, `nvidia-smi` | `nvidia-utils` | GPU load when no card reports `gpu_busy_percent` in sysfs | `features/system/stats.rs` |
| `missioncenter` | `mission-center` | "Processes" in the session menu; opens the system panel instead when missing | `features/session/power.rs` |
| MangoHud | `mangohud` | FPS limit of the overlay: writes `~/.config/MangoHud/MangoHud.conf` and signals `mangohud` | `features/overlay/fps.rs` |
| `secret-tool` | `libsecret` | Todoist token from the keyring | `features/agenda/todoist.rs` |
| `codex`, `cswap` | | Quota rows of the day panel | `features/day/limits.rs` |
| `journalctl` | `systemd` | Output of a running system update in the updates chip | `features/ii_bar/afk.rs` |

### Helpers that are not in this repository

Some features only appear when a file of another project exists. They are described in [integrations.md](integrations.md).

| Looked for | Feature | Called from |
|---|---|---|
| `/usr/local/libexec/wifi-vpn/status.py`, `/usr/local/bin/wifi-vpn-power-off`, `/usr/local/bin/wifi-vpn-profiles` | `wifi-vpn` backend of the VPN panel | `features/network/vpn.rs`, `features/ii_bar/vpn.rs`, `scripts/wifi-vpn/` |
| `~/.local/share/afk-update/` and the unit `afk-pacman-update.service` | Updates chip | `features/ii_bar/afk.rs` |
| `~/.config/quickshell/ii/scripts/colors/switchwall.sh`, `~/.config/illogical-impulse/`, `~/.local/state/quickshell/user/` | Dark mode and accent colour outside kami and yoru, user actions of the search, the quick-toggle layout and the wallpaper path kept in that project's config; its generated colours and its local to-do list are read when the files exist | `features/sidebar_right/toggles.rs`, `features/overview/mod.rs`, `features/wallpaper/mod.rs`, `features/agenda/todoist.rs`, `src/style.rs`, `yamato-wallpaper.sh`, `yamato-lock.sh` |
| `live-wallpaper.service` | Restart of a wallpaper service | `yamato-wallpaper.sh` |

## D-Bus services

| Name | Bus | Arch package | Feature | Code |
|---|---|---|---|---|
| `org.freedesktop.Notifications` | session | served by yamato | Notification popups and centre. The systemd units stop `mako.service` first, because it does not give the name up. | `features/notifications/server.rs` |
| `org.kde.StatusNotifierWatcher` | session | served by yamato when the name is free | Tray: `org.kde.StatusNotifierItem` items and their `com.canonical.dbusmenu` menus. Under niri `install.sh` hides the autostart of `xapp-sn-watcher`, which takes the same name. | `features/tray/` |
| `org.mpris.MediaPlayer2.*` | session | any MPRIS player | Media panel, bar module, desktop player | `features/media/mpris.rs` |
| `org.freedesktop.NetworkManager` | system | `networkmanager` | Connection state, devices, access points, addresses (read-only) | `features/network/nm.rs` |
| `org.bluez` | system | `bluez` | Bluetooth panel: adapter, devices, battery, pairing agent | `features/bluetooth/` |
| `org.freedesktop.UPower` | system | `upower` | Battery module and low-battery warnings | `features/power/mod.rs` |
| `org.freedesktop.UPower.PowerProfiles` | system | `power-profiles-daemon` | Power profile switch | `features/power/mod.rs` |
| `org.freedesktop.login1` | system | `systemd` | Backlight (`Session.SetBrightness`), Keep Awake (`Manager.Inhibit`), suspend on an empty battery (`Manager.Suspend`) | `features/power/backlight.rs`, `features/power/mod.rs`, `features/sidebar_right/toggles.rs` |

For a service that is not on the bus the watching code simply never runs (`src/dbus.rs`). Unless the variables are already set, the shell starts GTK with `GDK_DEBUG=no-portals` and `GTK_A11Y=none`, so xdg-desktop-portal and the accessibility bus are not used (`src/app.rs`).

## Fonts

Families are named in CSS, where most declarations list fallbacks (for example `"Noto Sans", "Noto Sans CJK JP", sans-serif`), and in the lock-screen and `fuzzel.ini` files, which name a single family.

| Font family | Where used | Bundled file or Arch package |
|---|---|---|
| Noto Sans | Default text font (`--font` in `styles/base.css`); most panels in `src/features/*.css`; `fuzzel.ini` and lock screens of several styles | `noto-fonts` |
| Noto Sans CJK JP | Second family of `--font`; `session.css`, `settings.css`, `desktop.css`; lock screens of fuyu, nagi, shinigami, yuki; `fuzzel.ini` of fuyu, shinigami, yuki; `yamato-apps.sh`, `yamato-clipboard.sh` | `noto-fonts-cjk` |
| Noto Serif CJK JP | Default display font (`--font-display` in `styles/base.css`); `session.css`; lock screens of dmc, fuyu, nagi, shinigami, sumi, yuki | `noto-fonts-cjk` |
| Noto Serif | Fallback display font of akane and nagi; shinigami's lock screen (Italic) | `noto-fonts` |
| JetBrainsMono Nerd Font | Default monospace font (`--font-mono`); characters of the scene (`features/scene/glyphs.rs`); `$lk_mono` of most lock screens | `ttf-jetbrains-mono-nerd` |
| IBM Plex Mono | All text of kami and yoru; monospace font of akane, miku, nagi; `paper.css`, `settings.css`, `overlay.css`, `desktop.css`; `styles/lock-glass.conf`, `styles/lock-paper.conf` | `ttf-ibm-plex` |
| Material Symbols Rounded | Every icon of the shell (`--font-icon`); player buttons of the lock screens (`styles/lock-player.conf`, `styles/lock-glass.conf`) | `ttf-material-symbols-variable` |
| Material Symbols Sharp | `--font-icon` of dmc, kami, yoru | `ttf-material-symbols-variable` |
| PixelMplus12 | `--font-pixel` (class `.pixel`) in `styles/base.css` | |
| Google Sans Flex | Text and display font of ii and miku; ii's lock screen | |
| Fira Sans Condensed | Text, lock screen and `fuzzel.ini` of dmc | `ttf-fira-sans` |
| League Gothic | akane: `style.css`, `panels.css`, the clock of its lock screen | |
| Roboto Condensed | akane: `style.css`, `panels.css` | `ttf-roboto` |
| Space Grotesk | `agenda.css`, `session.css`, `settings.css`, `system.css`, `weather.css` in `src/features/`; `styles/ii/overview.css` | |
| Caveat | shinigami's lock screen | |
| Yamato Dial | Clock of the session menu and the overlay (`session.css`, `overlay.css`); lock clock of miku, kami and yoru (`styles/lock-glass.conf`) | `styles/YamatoDial.ttf`, linked by `install.sh` into `~/.local/share/fonts/yamato/`; rebuilt by `scripts/yamato-clock-font.py` |
| UnifrakturCook Bold | Only by `styles/shinigami/lock/book.py` to draw `book.png`; not needed at runtime | `styles/shinigami/lock/UnifrakturCook-Bold.ttf`, licence in `UnifrakturCook-OFL.txt` next to it |

The styles' `kitty.conf` files set colours only; the terminal font comes from the user's own kitty configuration.
