# Styles

How styles work, what a style directory may contain, and how to write one.

Related: [configuration](configuration.md), [IPC commands](ipc.md), [keybinds](keybinds.md), [integrations](integrations.md), [dependencies](dependencies.md) (fonts).

## Contents

- [Overview](#overview)
- [Bundled styles](#bundled-styles)
- [Files of a style](#files-of-a-style)
- [meta.toml](#metatoml)
- [CSS](#css)
- [Files exported to other programs](#files-exported-to-other-programs)
- [Template tokens](#template-tokens)
- [Wallpapers](#wallpapers)
- [Optional extras](#optional-extras)
- [Switching styles](#switching-styles)
- [Make your own style](#make-your-own-style)

## Overview

A style is a directory `styles/<name>/` with at least a `style.css`. The shell looks for styles in `~/.config/yamato/styles`, which `scripts/install.sh` links to the repository's `styles/` directory; the environment variable `YAMATO_STYLES` names another directory.

A style changes the shell's CSS, a few values from its `meta.toml` (bar layout, corner radii, animation springs, wallpaper, live effects), and, through exported files, the look of the compositor, kitty, fuzzel and hyprlock. Switching swaps CSS providers in place; widgets are rebuilt only when the bar layout changes.

Rules for names: the directory name is the style's name. It must not be empty, start with a dot or contain `/`. A directory without `style.css` is not listed.

At start the shell applies the style saved in `~/.local/state/yamato/style`, else `yuki`, else the first style that loads.

Next to the style directories, `styles/` holds shared files: `base.css` (the base stylesheet, see [CSS](#css)), `lock-caps.conf`, `lock-extras.conf`, `lock-glass.conf`, `lock-paper.conf` and `lock-player.conf` (hyprlock fragments that the styles' lock files source), and `YamatoDial.ttf` (the clock font, installed by `scripts/install.sh`).

## Bundled styles

| Name | Title | Emblem | Layout | Character | Ships |
|---|---|---|---|---|---|
| `akane` | 茜 Akane | 茜 | rail | Brush red on dark ink; a vertical bar on the left edge with launch, workspace and device groups, and a desktop layer. | niri, hyprland, kitty, fuzzel, hyprlock |
| `dmc` | DMC | 魔 | bar | Graphite, bone and one muted crimson; square corners, capitals and red rules. | fuzzel, hyprlock |
| `fuyu` | 冬 Fuyu | 冬 | bar | A winter evening indoors: cocoa glass, cream text and candle amber, with a garland under the bar, snow and drifting lights. Pair of `yuki`. | hyprland, kitty, fuzzel, hyprlock |
| `ii` | ii | ✦ | ii bar | The look of quickshell illogical-impulse: Material 3 colours, read from its generated palette when present. | fuzzel, hyprlock |
| `kami` | 紙 Kami | 紙 | ii bar | Ink on paper: square corners, one ink; a live wallpaper of ASCII landscapes on parallax sheets and a small ASCII cat in the bar. Pair of `yoru`. | hyprland, kitty, fuzzel, hyprlock, paperlock, `apps.sh` |
| `miku` | 初音ミク Miku | 初音ミク | split | Teal, night blue and coral taken from the wallpaper; three floating groups at the top with a clock and player on the desktop, glass transitions. | niri, hyprland, kitty, fuzzel, hyprlock |
| `nagi` | 凪 Nagi | 凪 | bar | Pine ink, jade water, warm paper and a vermilion seal; nearly opaque surfaces. | niri, hyprland, kitty, fuzzel, hyprlock |
| `shinigami` | 死神 Shinigami | 死 | bar | Black glass, notebook white, apple red and gold; a live scene of video slides with a turning ASCII apple and falling feathers. | hyprland, kitty, fuzzel, hyprlock |
| `sumi` | 墨 Sumi | 墨 | bar | Monochrome ink: opaque, flat surfaces, no blur and no shadows, restrained motion. The smallest style. | fuzzel, hyprlock |
| `yoru` | 夜 Yoru | 夜 | ii bar | Chalk on slate, the night twin of `kami`; shares its sheets and most of its CSS through links. Pair of `kami`. | hyprland, kitty, fuzzel, hyprlock, paperlock, `apps.sh` |
| `yuki` | 雪 Yuki | 雪 | bar | Winter night: ice blue and lantern amber on frosted glass. The default style. | niri, hyprland, kitty, fuzzel, hyprlock |

"Ships" lists the optional files for other programs (`niri.kdl`, `hyprland.lua`, `kitty.conf`, `fuzzel.ini`, `hyprlock.conf`, `paperlock.conf`). Every bundled style also has a `walls/` album of four pictures, lock-screen lines (`notes.txt`, `rules.txt` for `shinigami`) and an `ART.md` with the sources of its pictures.

## Files of a style

| File | Required | Purpose |
|---|---|---|
| `style.css` | yes | The style's GTK CSS. |
| other `*.css` | no | Appended after `style.css` in name order. `gtk.css` is the exception: it is never loaded by the shell. |
| `meta.toml` | no | Title, emblem, layout, radii, springs, wallpaper and live effects, see [meta.toml](#metatoml). |
| `niri.kdl` | no | The look of niri (layout, focus ring, shadows, blur, animations). Exported. |
| `hyprland.lua` | no | The look of Hyprland. Exported. |
| `kitty.conf` | no | kitty colours. Exported as `kitty-colors.conf`. |
| `fuzzel.ini` | no | fuzzel look, for the pickers of the helper scripts. Exported. |
| `hyprlock.conf` | no | The lock screen. Exported. |
| `paperlock.conf` | no | A second lock screen for a style with paper sheets, used while they are the background, see [Optional extras](#optional-extras). Exported. |
| `walls/` | no | The style's wallpaper album, see [Wallpapers](#wallpapers). |
| `notes.txt`, `notes.<lang>.txt` | no | Lines the lock screen types out, see [Optional extras](#optional-extras). |
| `rules.txt`, `rules.<lang>.txt` | no | The same, used when there is no `notes.txt`. |
| a `sheets` directory | no | Parallax sheets for the paper live wallpaper, named by `sheets` in `meta.toml`. |
| pictures and clips | no | Whatever `wallpaper`, `[scene]` or the CSS refer to. |
| `apps.sh`, `apps.env`, `gtk.css`, `*.colors` | no | Dress other applications, see [Optional extras](#optional-extras). Not read by the shell. |

Other files (`ART.md`, `README.md`, generator scripts) are ignored by the shell.

## meta.toml

All keys are optional, and so is the file. Unknown keys are an error: the style then fails to load and the previous style stays. Paths are relative to the style directory, or start with `~/`, or are absolute.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `title` | string | `""` | Name shown in the picker and in the badge's tooltip; the directory name when empty. |
| `emblem` | string | `""` | Glyph of the bar's style badge; `様` when empty. |
| `wallpaper` | path | none | The style's wallpaper. |
| `transition` | string | `"fade"` | `awww` transition type used when the wallpaper changes with the style (`fade`, `wipe`, `grow`, `wave`, …). |
| `transition_duration` | float | `0.8` | Length of that transition, seconds. |
| `radius` | float | `12.0` | Corner radius of panels and the OSD, px. Exported to CSS as `--radius`. `0` or less also switches the shell's drawn shapes to square corners. |
| `bar_radius` | float | `0.0` | Corner radius of the bar, px. Exported to CSS as `--bar-radius`. |
| `material` | path | none | A JSON object of colour names and `#rrggbb` values (the format of illogical-impulse's `generated/colors.json`). Each entry becomes a CSS variable `--m3-<name>` with `_` turned into `-`, and the file is watched: the colours follow it without a style switch. |
| `rail` | boolean | `false` | Layout: a vertical bar on the left edge with a desktop layer. |
| `split` | boolean | `false` | Layout: three floating groups across the top, clock and player on the desktop. |
| `ii_bar` | boolean | `false` | Layout: the widget groups and panels of the ii bar. |
| `cat` | boolean | `false` | A small ASCII cat in the ii bar. |
| `garland` | boolean | `false` | A string of twinkling bulbs under the bar. |
| `snow` | boolean | `false` | Light snow over the wallpaper, under the windows. |
| `bokeh` | boolean | `false` | Soft out-of-focus lights over the wallpaper that drift with the pointer. |
| `sheets` | path | none | Directory of parallax sheets for the paper live wallpaper. |
| `pair` | string | none | Name of the style's day or night twin. Middle click on the style badge switches to it. |
| `[motion]` | table | see below | Animation springs. |
| `[scene]` | table | none | A live wallpaper of slides, see below. |

### Layouts

The layout is chosen by the first of `split`, `rail`, `ii_bar` that is `true`; with none, the default horizontal bar is used.

| Layout | Key | Bar |
|---|---|---|
| bar | none | One horizontal bar at the top: left, centre and right groups. |
| ii bar | `ii_bar` | The same bar filled with the ii widget groups; `sidebar_left` and `sidebar_right` panels, grouped notifications. No desktop layer. |
| rail | `rail` | A vertical bar on the left edge. |
| split | `split` | Three floating groups across the top. |

A desktop layer (clock and player on the desktop) is shown in every layout except the ii bar, unless the style's live wallpaper is active or `[bar] desktop = false` is set in [`config.toml`](configuration.md#bar).

### `[motion]`

Four springs and two switches. Each spring is a table with both `stiffness` and `damping` (the damping ratio: `1.0` is critical, lower values overshoot). A spring whose values are not finite and positive is replaced by its default.

| Key | Default | Used for |
|---|---|---|
| `quick` | `{ stiffness = 900.0, damping = 1.0 }` | Small feedback: hover, indicators, counters. |
| `panel` | `{ stiffness = 520.0, damping = 0.86 }` | Panels and drawers opening and closing. |
| `pop` | `{ stiffness = 700.0, damping = 0.55 }` | Playful arrivals: notification pop-in, the rank letter. |
| `calm` | `{ stiffness = 160.0, damping = 1.0 }` | Slow ambient change: progress, colour fades. |
| `enabled` | `true` | `false` makes every animation jump to its target and turns GTK's animations off. |
| `glass` | `false` | The surface transitions of the `miku` style. It has an effect only in the style named `miku`. |

### `[scene]`

A live wallpaper drawn by the shell in a process of its own: slides that follow one another, optionally with a turning apple made of characters. It needs at least one slide to count as live.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `every` | float | `45.0` | Seconds a picture stays; a clip stays for its own length. |
| `cell` | float | `10.0` | Height of the characters, px. |
| `apple` | boolean | `true` | The apple of characters turning over the slides. |
| `feathers` | boolean | `true` | Black feathers drifting down. |
| `[[scene.slides]]` | array of tables | `[]` | The slides, in order. |

Keys of a slide:

| Key | Type | Default | Meaning |
|---|---|---|---|
| `image` | path | none | A picture. |
| `video` | path | none | A clip, played once through without sound. |
| `from` | float | `0.0` | Where this slide starts in the clip, seconds. Slides that share a clip and follow one another in it play through without a break. |
| `to` | float | end of the clip | Where it ends. A slide whose `to` is not after `from` is left out. |
| `ascii` | boolean | `false` | Draw the slide in characters instead of pixels. |
| `sweep` | boolean | `false` | Start in pixels and rewrite the slide into characters partway through. |
| `focus` | float | `0.5` | Which part stays when the screen is wider than the slide: `0` the top, `1` the bottom. |
| `bitten` | boolean | `false` | The apple over this slide has a bite out of it. |
| `apple` | boolean | the scene's `apple` | The apple for this slide alone. |
| `apple_at` | `[x, y]` | `[0.5, 0.5]` | Where the apple rests, as parts of the screen across and down (0–1). |
| `apple_size` | float | `1.0` | Size of the apple next to its usual size; clamped to 0.25–1.5. |
| `through` | boolean | `false` | The slide arrives through the apple, which grows over the whole screen. |

Unknown keys in `[scene]` and in a slide are errors too.

## CSS

The shell's CSS is assembled from four layers, later ones overriding earlier ones:

1. `styles/base.css`: structure and variables shared by every style. A copy is compiled into the binary; a `base.css` in the styles directory replaces it and is re-read on every style switch and on `yamato-msg reload`.
2. The stylesheets of the features (`src/features/*.css`), compiled into the binary.
3. Variables from `meta.toml`, set on `window`: `--radius`, `--bar-radius` and the `--m3-*` colours of `material`.
4. The style: `style.css`, followed by the style's other `*.css` files in name order (except `gtk.css`).

Base starts with `* { all: unset; }`, so no GTK theme shows through: everything visible is styled by these layers.

`yamato-msg reload` re-reads the current style from disk, which makes editing a style a save-and-reload loop. CSS parsing errors are logged as warnings with file and position and do not stop the style from loading.

### Variables

Set on `window` in `base.css`; a style normally overrides some of them and adds its accents.

| Variable | Default | Meaning |
|---|---|---|
| `--font` | `"Noto Sans", "Noto Sans CJK JP", sans-serif` | Text. |
| `--font-display` | `"Noto Serif CJK JP", serif` | Titles and kanji glyphs (`.display`). |
| `--font-mono` | `"JetBrainsMono Nerd Font", monospace` | Fixed-width text (`.mono`). |
| `--font-pixel` | `"PixelMplus12", monospace` | Numbers and counters (`.pixel`). |
| `--font-icon` | `"Material Symbols Rounded"` | Icons (`.icon`), written as ligature names. |
| `--icon-size` | `20px` | Icon size. |
| `--font-size` | `10.5pt` | Base text size. |
| `--fg`, `--fg-dim` | `#e6edf3`, 60 % of it | Text and secondary text. |
| `--bar-bg` | `rgba(14, 18, 26, 0.42)` | Bar background. |
| `--card-bg` | `rgba(18, 24, 34, 0.58)` | Panels, OSD, tooltips. |
| `--line` | `rgba(255, 255, 255, 0.09)` | Borders and rules. |
| `--hover` | `rgba(255, 255, 255, 0.07)` | Hover background. |
| `--accent`, `--accent-fg` | `#a8cbe8`, `#0d1520` | Accent and the text on it. |
| `--urgent` | `#e0596d` | Warnings and urgent states. |
| `--shadow` | `rgba(0, 0, 0, 0.32)` | Shadows. |
| `--bar-height` | `28px` | Minimum bar height. |
| `--bar-pad` | `0 10px` | Bar padding. |
| `--gap` | `8px` | Spacing between elements. |
| `--card-pad` | `14px` | Panel padding. |
| `--radius-small` | `6px` | Radius of small elements. |
| `--radius`, `--bar-radius` | from `meta.toml` | Radius of panels and of the bar. |

### Main hooks

Not a full list; the feature stylesheets in `src/features/*.css` define many more classes, all of which a style may override.

| Selector | What it is |
|---|---|
| `window` | Every shell window; the place for variables. |
| `.bar` | The bar; `.bar-left`, `.bar-center`, `.bar-right` are its groups. |
| `.module` | A bar module. Each also has a class of its own, for example `.module.media`, `.module.volume`, `.module.battery`, `.module.style_badge`. `.panel-open` is added while the module's panel is open. |
| `.panel-card` | The card of a panel. Each also has the panel's name as a class (`.panel-card.agenda`, `.panel-card.media`, …). Full-screen panels use `.panel-stage` instead. |
| `.panel-title`, `.panel-section`, `.section-title` | Headings and sections inside panels. |
| `.row`, `.row.selected` | List rows. |
| `.icon-button`, `.toggle`, `.toggle.on`, `.chip`, `.badge` | Shared controls. |
| `.osd-card`, `.osd-glyph`, `.osd-text`, `meter` | The on-screen display and level bars. |
| `.notif-card` | A notification popup (`.notif-entry` is its row in the history). |
| `.overlay-taskbar`, `.overlay-card` | The widget overlay. |
| `.sbr-toggle`, `.sbr-toggle.on` | Quick toggles of the right sidebar. |
| `popover.tray-menu > contents` | Tray menus. |
| `tooltip` | Tooltips. |
| `.icon`, `.icon.fill` | Material Symbols icons, outlined and filled. |
| `.dim`, `.mono`, `.pixel`, `.display` | Text roles: secondary, fixed-width, pixel digits, display face. |
| `.active`, `.urgent` | State colours. |

`backdrop-filter: blur(...)` of 10 px or more on a shell surface makes GTK ask the compositor for a blur region of that shape; a style that wants flat surfaces sets `backdrop-filter: none`, as `sumi` does.

The shell's layer-shell namespaces, for layer rules in a style's `niri.kdl` or `hyprland.lua`: `yamato-bar` (`yamato-rail` for the rail layout), `yamato-<panel>` for each panel (`yamato-media`, `yamato-notifications`, …), `yamato-osd`, `yamato-popups`, `yamato-flash`, `yamato-overlay`, `yamato-desktop`, and for the live layers `yamato-paper`, `yamato-scene`, `yamato-frequency`, `yamato-snow`, `yamato-garland`.

## Files exported to other programs

On every switch the shell rewrites `~/.config/yamato/current/` from the style. A file the style does not ship is written empty, so nothing of the previous style lingers.

| File in the style | Written as | Who reads it |
|---|---|---|
| `niri.kdl` | `current/niri.kdl` | niri, through `include optional=true` in `~/.config/niri/yamato.kdl`; niri reloads it by itself. |
| `hyprland.lua` | `current/hyprland.lua` | Hyprland, loaded at the end of `~/.config/hypr/yamato.lua`. It takes effect on a reload, which the shipped [`on-style` hook](configuration.md#the-on-style-hook) triggers. |
| `kitty.conf` | `current/kitty-colors.conf` | kitty, through the include in `~/.config/yamato/kitty/kitty.conf`. Running kitty windows that were started with that configuration are recoloured at once; with an empty file they reload their own configuration instead. |
| `fuzzel.ini` | `current/fuzzel.ini` | The helper scripts that open fuzzel (`yamato-launcher`, `yamato-emoji`, `yamato-windows`, `yamato-wallpaper pick`) pass it to fuzzel with `--config`. |
| `hyprlock.conf` | `current/hyprlock.conf` | `yamato-lock`, which falls back to `~/.config/hypr/hyprlock.conf` when it is empty. |
| `paperlock.conf` | `current/paperlock.conf` | `yamato-lock`, which takes it instead of `hyprlock.conf` while the style's live sheets are the background. |

These files should describe the look only (colours, gaps, borders, blur, animations): input, outputs, binds and autostart belong to your own compositor configuration.

## Template tokens

| Token | Where | Replaced with |
|---|---|---|
| `@STYLE_DIR@` | the exported files | The absolute path of the style directory. Use it to refer to the style's pictures and fonts, or to the shared files next to it: `source = @STYLE_DIR@/../lock-extras.conf`. |
| `@[English\|Русский]@` | the exported files | The first part is used for English, the second for Russian (the [interface language](configuration.md#general)). The pair is split at the first `\|` and must be on one line; anything that is not such a closed pair is left as written. |
| `@STYLE_URI@` | the style's CSS | The `file://` URI of the style directory, for `url()`: `background: url("@STYLE_URI@/mark.png")`. |

Example from a `hyprlock.conf`:

```ini
placeholder_text = @[password|пароль]@
path = @STYLE_DIR@/wallpaper.jpg
```

## Wallpapers

- `wallpaper` in `meta.toml` is the style's own picture. When the style is switched to, the shell sets it with `awww img` using the style's `transition` and `transition_duration`. Without `awww` in `PATH` the shell sets no wallpaper.
- A picture chosen for a style (in the wallpaper gallery, the settings window, or with `yamato-wallpaper`) is remembered per style in `~/.local/state/yamato/wallpapers/<style>` and wins over `wallpaper` the next time the style is applied.
- `walls/` is the style's album. If `wallpaper` points into a directory named `walls`, the wallpaper gallery opens there; otherwise it opens in `~/Pictures/Wallpapers`. `yamato-wallpaper` without arguments picks a random picture from `styles/<style>/walls`. Recognised extensions: `jpg`, `jpeg`, `png`, `webp`, `avif`, `bmp`, `svg`. The gallery's list of quick folders names the albums of the bundled styles only.
- A style with `sheets` or a `[scene]` has a live wallpaper, drawn by the shell on a layer above the picture. Choosing a still picture pauses it for that style; `yamato-msg background live` (or `yamato-msg scene on` for a scene) returns to it.
- A style with neither `wallpaper` nor a live wallpaper keeps whatever is shown, or uses the picture from `~/.config/illogical-impulse/config.json` when that file exists.
- At start, when no picture was chosen for the style, the shell leaves what `awww` already shows and sets a picture only when `awww` shows none.

Audio-reactive wallpapers: the shell draws lights that move with the music over the pictures of the bundled albums. The effect is written per picture in the source (`src/features/media/frequency/`), matched by the file's path under the styles directory, so it exists only for the bundled prints; pictures you add are shown as they are. It needs `cava`, see [integrations](integrations.md).

Sheets for the paper live wallpaper (used by `kami` and `yoru`): the `sheets` directory holds pairs `<scene>.far.png` (paper and sky) and `<scene>.near.png` (land on transparency), drawn for a 1920x1200 screen and wider than it, so that they slide sideways as the workspace changes. Scene names start with `day-` or `night-`; night scenes are shown from 20:00 to 06:00 and the scene changes every ten minutes. `styles/kami/gen_wall.py` generates such sheets; a subdirectory `sheets/<W>x<H>/` holds sheets drawn for one screen size. The inverted, night rendering of the sheets is tied to the style named `yoru`. A file `titles` in the directory names the scenes for Paperlock's caption, one `scene<Tab>title` per line; `titles.<lang>` beside it is preferred when `<lang>` is the interface language.

## Optional extras

**Lock-screen lines.** The shared hyprlock fragments show a typewriter line through `yamato-lock-info type`. It takes the lines from the current style's `notes.txt`, or `rules.txt` when there is no `notes.txt`; a file `notes.<lang>.txt` (or `rules.<lang>.txt`) beside it is preferred when `<lang>` is the interface language, for example `notes.ru.txt`. One line of text per line of the file; empty lines and lines starting with `#` are skipped.

**Shared hyprlock fragments.** A style's `hyprlock.conf` can source `lock-extras.conf` (Caps Lock notice, the typewriter line, agenda countdown, status line, player), `lock-glass.conf` (a complete glass layout), `lock-player.conf` or `lock-caps.conf` from the styles directory after setting the `$lk_*` variables those files document in their headers.

**Paperlock.** `kami` and `yoru` ship a second lock screen, `paperlock.conf`: ink on paper, a typewriter clock, a cat on the password line, birds by day and bats by night, and the style's own sheets behind them. `yamato-lock` takes it while the sheets are the style's background and `hyprlock.conf` when another wallpaper is chosen. The file sets the colours (`$ink`, `$pencil`, `$blank`, `$patch`), the two texts of the password field and `$styles`, then sources the shared layout `lock-paper.conf`; `yamato-paperlock` (`scripts/yamato-paperlock.sh`) fills its labels. Under Hyprland's see-through lock the live sheets stay behind it; otherwise the script lays the two layers of a scene over each other with ImageMagick (once, kept in `~/.cache/yamato/paperlock/`) and gives hyprlock another sheet every few minutes. Without ImageMagick the background is a blank sheet.

**Dressing other applications.** `kami` and `yoru` ship `apps.sh` with `apps.env`, `gtk.css` and a KDE colour scheme (`*.colors`): `apps.sh on` saves the current GTK theme, `gtk.css`, colour scheme, icon theme and Qt colour scheme and applies the style's; `apps.sh off` puts the saved ones back. It also rewrites the theme setting of some terminal applications, so read the script before enabling it. The shell never runs it. The shipped `on-style` hook contains the call, commented out, because it changes settings outside the shell.

**The paired style.** With `pair = "<name>"` a middle click on the style badge switches straight to the twin (`kami` and `yoru`, `fuyu` and `yuki`).

## Switching styles

- `yamato-msg style <name>`, `style next`, `style prev`; `yamato-msg style` prints the current name and `style list` the available ones. See [IPC](ipc.md#style-and-wallpaper).
- The style picker (`yamato-msg toggle styles`, a click on the style badge, or the wheel over it): a full-screen carousel that previews each style with its real stylesheets, layout and wallpaper. Arrows move, `Enter` applies, `Esc` cancels and restores the current style. A style whose `meta.toml` does not parse is not listed.
- The settings window's Appearance page opens the picker and shows the current style's album.

What a switch does, in order:

1. Reads `style.css`, the other CSS files and `meta.toml`. If any of this fails, the switch is refused and the current style stays.
2. Replaces the CSS layers 3 and 4 (and `base.css`, if the file changed) and sets the springs.
3. Rewrites `~/.config/yamato/current/`, recolours running kitty windows and saves the style's name.
4. Sets the wallpaper (see [Wallpapers](#wallpapers)).
5. Runs `~/.config/yamato/on-style <name>` if it exists (not at start).
6. Tells the features: the bars are rebuilt if the layout changed, and the style's live layers (scene, paper sheets, snow, garland, lights) start or stop.

`yamato-msg reload` does the same for the current style.

## Make your own style

1. Copy the smallest bundled style. The styles directory is a link into the repository, so the copy lives in your checkout:

   ```sh
   cp -r ~/.config/yamato/styles/sumi ~/.config/yamato/styles/mine
   ```

2. Edit `mine/meta.toml`:

   ```toml
   title = "Mine"
   emblem = "私"
   wallpaper = "walls/my-picture.jpg"
   radius = 8.0
   bar_radius = 0.0

   [motion]
   panel = { stiffness = 800.0, damping = 0.9 }
   ```

   Put the picture into `mine/walls/`. Remove the copied pictures, `ART.md` and `notes*.txt`, or replace them with your own.

3. Edit the colours at the top of `mine/style.css`: the variables in the `window { … }` block (`--fg`, `--bar-bg`, `--card-bg`, `--accent`, …). Below it, keep or drop the rules that make `sumi` flat (`backdrop-filter: none`, no shadows).

4. Adjust `fuzzel.ini` and `hyprlock.conf` to the same colours, or delete them: a missing file is exported empty, fuzzel then starts with its own configuration and `yamato-lock` uses `~/.config/hypr/hyprlock.conf`. Add `niri.kdl`, `hyprland.lua` and `kitty.conf` if the compositor and the terminal should follow the style; the files of `yuki` are a complete example.

5. Apply it and iterate:

   ```sh
   yamato-msg style mine     # switch to it
   yamato-msg reload         # after every edit
   journalctl --user -u yamato.service -f    # CSS and meta.toml errors
   ```

   Under Hyprland the unit is `yamato-hyprland.service`.

To change the layout add `rail = true`, `split = true` or `ii_bar = true` to `meta.toml`. The rail, split and ii layouts have many classes of their own; the CSS of `akane`, `miku` and `ii` shows what they expect.
