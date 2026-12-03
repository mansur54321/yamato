# Session files

What `scripts/install.sh` puts in place for each compositor. Code is linked from
the repository, so `git pull && cargo build --release` updates an install; files
you are meant to edit are copied once and never overwritten.

| File here | Installed as | How |
|---|---|---|
| `niri/yamato.kdl` | `~/.config/niri/yamato.kdl` | link (niri) |
| `niri/config.kdl` | `~/.config/niri/config.kdl` | copied only when you have none (niri) |
| `hyprland/yamato.lua` | `~/.config/hypr/yamato.lua` | link (Hyprland) |
| `systemd/yamato.service` | `~/.config/systemd/user/yamato.service` | link (niri) |
| `systemd/yamato-hyprland.service` | `~/.config/systemd/user/yamato-hyprland.service` | link (Hyprland) |
| `systemd/yamato-awww.service` | `~/.config/systemd/user/yamato-awww.service` | link (Hyprland) |
| `kitty/kitty.conf` | `~/.config/yamato/kitty/kitty.conf` | link |
| `hypridle.conf` | `~/.config/yamato/hypridle.conf` | copied once |
| `on-style` | `~/.config/yamato/on-style` | copied once |

## niri

`yamato.kdl` holds everything the shell needs from niri: the include of the
current style's colours, layer rules, what starts with the session and the
shell's shortcuts. Your own `~/.config/niri/config.kdl` only needs one line:

```kdl
include "yamato.kdl"
```

Anything you set after that line wins, shortcuts included. The shell itself is
`yamato.service`, started by `niri.service`.

## Hyprland

`yamato.lua` does the same for Hyprland's Lua config: it starts
`yamato-hyprland.service` when Hyprland is up, stops it at shutdown, registers
the shell's shortcuts and loads the current style's `hyprland.lua`. Load it at
the end of `~/.config/hypr/hyprland.lua`, so that its shortcuts are the ones
that stay:

```lua
dofile(os.getenv("HOME") .. "/.config/hypr/yamato.lua")
```

## Shared

- `kitty/kitty.conf` includes your own `~/.config/kitty/kitty.conf` and then the
  current style's colours. kitty uses it when `KITTY_CONFIG_DIRECTORY` points at
  `~/.config/yamato/kitty`, which the units and compositor files set.
- `hypridle.conf` locks through `yamato-lock`, so the lock screen follows the
  current style.
- `on-style` runs after every style switch with the style's name as its first
  argument. The default reloads Hyprland; put your own commands there.

Shortcuts are listed in [docs/keybinds.md](../docs/keybinds.md).
