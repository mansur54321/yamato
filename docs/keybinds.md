# Keybinds

The shortcuts shipped for niri and Hyprland, how to change them, and where the in-shell shortcuts sheet gets its content.

Related: [IPC commands](ipc.md) (what the shortcuts call), [session/README.md](../session/README.md) (how the session files are installed), [integrations](integrations.md) (the tools behind the capture shortcuts).

The shell binds no global keys itself. Every shortcut below is an ordinary compositor bind that runs `yamato-msg` or one of the `yamato-*` scripts from `~/.local/bin`.

## niri

### Shell shortcuts: `session/niri/yamato.kdl`

Installed as `~/.config/niri/yamato.kdl` and pulled in by `include "yamato.kdl"`.

| Keys | Action |
|---|---|
| `Super+D` | Applications and search (`yamato-msg overview toggle`) |
| `Super+V` | Clipboard history (`overview search ";"`) |
| `Super+.` | Emoji (`overview search ":"`) |
| `Super+N` | Notifications |
| `Super+B` | System monitor |
| `Super+O` | Calendar and tasks |
| `Super+M` | Media player |
| `Super+G` | Widget overlay |
| `Super+I` | Yamato settings |
| `Super+/` | All shortcuts (the shortcuts sheet) |
| `Super+J` | Show or hide the bar |
| `Ctrl+Alt+Delete` | Session menu |
| `Ctrl+Super+T` | Wallpaper gallery |
| `Ctrl+Super+Alt+T` | Random wallpaper from the style's album (`yamato-wallpaper`) |
| `Super+Alt+W` | Style picker |
| `Ctrl+Super+D` | My day |
| `Ctrl+Super+R` | Restart the shell (`systemctl --user restart yamato.service`) |
| `Super+Shift+X` | Text from the screen (`yamato-ocr`) |
| `Super+Shift+A` | Google Lens on a region (`yamato-lens`) |
| `Super+Shift+R` | Record a region without sound |
| `Super+Alt+R` | Record the screen with system sound |
| `Super+Alt+Shift+R` | Record the screen with system sound and microphone |
| `Ctrl+Alt+R` | Recording: choose region and sound |
| `Ctrl+Super+Alt+Q` | Kill the focused window (`yamato-kill`) |
| `Super+L` | Lock (`loginctl lock-session`; starts `yamato-lock` itself if hyprlock is not up a second later) |
| `XF86MonBrightnessUp` / `XF86MonBrightnessDown` | Brightness +5 % / -5 % with the shell's OSD; also while locked |

Every recording shortcut stops a recording that is already running.

### Desktop shortcuts: `session/niri/config.kdl`

The starter config, copied to `~/.config/niri/config.kdl` only when you have none. It is yours to edit.

| Keys | Action |
|---|---|
| `Super+1` … `Super+0` | Workspace 1 … 10 |
| `Super+Shift+1` … `Super+Shift+0` | Move the window to workspace 1 … 10 (focus stays) |
| `Super+Page_Up` / `Super+Page_Down` | Previous / next workspace |
| `Super+WheelScrollUp` / `Super+WheelScrollDown` | Previous / next workspace |
| `Super+Shift+Page_Up` / `Super+Shift+Page_Down` | Window to the previous / next workspace |
| `Super+Tab` | niri's overview |
| `Super+Q` | Close the window |
| `Super+F` | Fullscreen |
| `Super+Alt+F` | Fullscreen inside the window (windowed fullscreen) |
| `Super+T` | Floating / tiled |
| `Super+Shift+V` | Focus: floating / tiled |
| `Super+Left` / `Super+Right` | Focus the column on the left / right |
| `Super+Up` / `Super+Down` | Focus the window above / below, or the next workspace |
| `Super+Shift+Left` / `Super+Shift+Right` | Move the column left / right |
| `Super+Shift+Up` / `Super+Shift+Down` | Move the window up / down |
| `Super+Shift+[` / `Super+Shift+]` | Window into the column on the left / right, or out of it |
| `Super+;` / `Super+'` | Column narrower / wider by 10 % |
| `Super+Return` | Terminal (`kitty -1`) |
| `Super+E` | Files (`xdg-open .`) |
| `Super+W` | Browser (the first found of firefox, zen-browser, google-chrome-stable, chromium, brave, librewolf) |
| `Super+Shift+S` | Screenshot of a region (niri's screenshot UI) |
| `Print` | Screenshot of the screen to the clipboard |
| `Ctrl+Print` | Screenshot of the screen to a file |
| `Super+Shift+E` | Quit niri (asks to confirm) |
| `Super+F1` | niri's own hotkey overlay |
| `Super+Alt+F1` | Toggle the keyboard-shortcuts inhibitor |
| `XF86AudioNext` / `Prev` / `Play` / `Pause` / `Stop` | `playerctl next` / `previous` / `play-pause` / `play-pause` / `stop`; also while locked |
| `XF86AudioRaiseVolume` / `XF86AudioLowerVolume` | Volume +2 % (up to 150 %) / -2 % with `wpctl`; also while locked |
| `XF86AudioMute` / `XF86AudioMicMute` | Mute the output / the microphone with `wpctl`; also while locked |

`Super+left mouse drag` moves a window and `Super+right mouse drag` resizes it; that is niri's built-in behaviour, not a bind of these files.

### Changing a niri shortcut

niri's includes are positional: what is set after `include "yamato.kdl"` overrides the included file. To change a shell shortcut, bind the same keys in a `binds { }` block of your own `~/.config/niri/config.kdl` after the include line; the starter config already has its binds there. `yamato.kdl` itself is a link into the repository, so edits to it are edits to your checkout and are replaced by an update. The files offer no way to remove a single bind: bind the keys to something else after the include, or include your own copy of `yamato.kdl` instead of the link.

## Hyprland

### Shell shortcuts: `session/hyprland/yamato.lua`

Installed as `~/.config/hypr/yamato.lua` and loaded from the end of your `hyprland.lua`. It holds only the shell's shortcuts; window and workspace shortcuts stay in your own Hyprland config.

| Keys | Action |
|---|---|
| `Super+D` | Applications and search |
| `Super+V` | Clipboard history |
| `Super+.` | Emoji |
| `Super+Tab` | Workspace overview (`yamato-msg overview workspaces`) |
| `Super+B` | System monitor |
| `Super+O` | Calendar and tasks |
| `Super+N` | Notifications |
| `Super+/` | All shortcuts (the shortcuts sheet) |
| `Super+M` | Media player |
| `Super+G` | Widget overlay |
| `Super+I` | Yamato settings |
| `Super+J` | Show or hide the bar |
| `Super+L` | Lock (`yamato-lock`) |
| `Ctrl+Alt+Delete` | Session menu |
| `Ctrl+Super+R` | Restart Yamato (`systemctl --user restart yamato-hyprland.service`) |
| `Ctrl+Super+T` | Wallpaper gallery |
| `Ctrl+Alt+Super+T` | Random wallpaper (`yamato-wallpaper`) |
| `Alt+Super+W` | Style picker |
| `Ctrl+Super+D` | My day |
| `Shift+Super+S` | Screenshot of a region (`yamato-shot region`) |
| `Shift+Super+A` | Google Lens (`yamato-lens`) |
| `Shift+Super+X` | Text from the screen (`yamato-ocr`) |
| `Shift+Super+R` | Record a region without sound |
| `Alt+Super+R` | Record the screen with system sound |
| `Alt+Shift+Super+R` | Record the screen with sound and microphone |
| `Ctrl+Alt+R` | Recording: choose region and sound |
| `XF86MonBrightnessUp` / `XF86MonBrightnessDown` | Brightness +5 % / -5 % with the shell's OSD; also while locked, repeating |

The descriptions passed to Hyprland are in the interface language (English or Russian), taken from `[general] language` in `config.toml` or the locale.

Three more shortcuts exist only as Hyprland global shortcuts (the `hyprland-global-shortcuts-v1` protocol, application id `yamato`) and are not bound by the shipped file:

| Global shortcut | Effect |
|---|---|
| `yamato:overviewToggleRelease` | Toggles the overview when the key is released, for a tap of `Super` |
| `yamato:overviewToggleReleaseInterrupt` | Keeps that release from toggling the overview (bind it to what may be pressed while `Super` is held) |
| `yamato:workspaceNumber` | While held, the ii bar's workspaces show numbers instead of icons |

### Changing a Hyprland shortcut

`yamato.lua` keeps its shortcuts in one Lua table, `binds`, of `{ keys, command, description }` rows. On load, and again on every `hyprctl reload`, it removes whatever is bound to each of those key combinations (in every order of the modifiers) and then binds its own command, which is why it is loaded last. There is no separate override file: to change or remove a shortcut, edit the row in the table, or copy the file and load your copy instead (the installed file is a link into the repository, so an edit there is an edit to your checkout). A bind registered after the `dofile` line is added next to the shell's, it does not replace it; call `hl.unbind` for the combination first, with the modifiers written in the same order as in the table.

## Inside the shell

Keys handled by the shell's own windows while they have keyboard focus:

| Where | Keys | Action |
|---|---|---|
| Overview | typing | Search |
| Overview | `Up` / `Down` | Pick a result; with an empty search the arrows pick a workspace |
| Overview | `Enter` | Run the result, or go to the workspace |
| Overview | `Tab` | Complete the result's name |
| Overview | `Shift+Delete` | Remove a clipboard entry |
| Overview | `Esc` | Close |
| Style picker | `Left` / `Right`, `Up` / `Down`, `Tab` / `Shift+Tab` | Previous / next style (previewed at once) |
| Style picker | `Home` / `End` | First / last style |
| Style picker | `Space` (held) | Peek: hide the picker's controls to see the desktop in that style |
| Style picker | `Enter` | Apply the style and close |
| Style picker | `Esc` | Cancel: close and keep the current style |
| Settings | `Ctrl+S` | Save |
| Settings | `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / previous page |

Pointer actions on the default bar:

| Where | Action | Effect |
|---|---|---|
| Bar, outside the modules | Wheel | Brightness over the left half, volume over the right half |
| Style badge | Click | Style picker |
| Style badge | Middle click | Switch to the style's `pair` (see [styles](styles.md)), when it has one |
| Style badge | Wheel | Step through the styles in the picker |
| Media module | Click / middle click / right click | Player panel / play-pause / next track |
| Volume module | Click / middle click / right click / wheel | Mixer / mute / next output device / volume |

## The shortcuts sheet

`yamato-msg toggle keys` (`Super+/`) opens a searchable sheet of shortcuts (`src/features/keys/`). It is built from the compositor's configuration every time it opens, so it shows your own binds too. A second tab shows a periodic table.

Under niri it reads the niri configuration file (`$NIRI_CONFIG`, else `~/.config/niri/config.kdl`) together with the files it includes, up to three levels deep. A bind is listed when it stands in a `binds { }` block and has a non-empty `hotkey-overlay-title="…"`; that title is its description, and binds with `hotkey-overlay-title=null` or without a title are left out. The binds are grouped into "Yamato" (the line mentions `yamato-`), "Applications" (other `spawn` binds) and "Windows and workspaces" (the rest).

Under Hyprland it asks the compositor for its active binds and lists those that have a description and belong to no submap (or to `global`). A bind goes to the "Yamato" group when its command mentions `yamato`, or when the same keys and description are found in `~/.config/hypr/yamato.lua`, in any `*.lua` file directly in `~/.config/yamato/`, or on a line mentioning `yamato-` in `~/.config/hypr/hyprland.lua` or in a `.lua` file of a subdirectory of `~/.config/hypr/`; everything else goes to "Hyprland". So a shortcut needs a `description` to appear. If Hyprland does not answer, the sheet falls back to parsing those Lua files, or `hyprland/keybinds.conf` and `custom/keybinds.conf` under `~/.config/hypr/` when there is no `hyprland.lua`.
