#!/usr/bin/env bash
# Locks the session with hyprlock, styled by the current yamato style when it
# ships a hyprlock.conf. hypridle's lock_cmd and the lock bind both land here.
set -euo pipefail

if [[ ${YAMATO_TEST:-} == 1 ]]; then
    echo "yamato-lock: test mode, not locking" >&2
    exit 0
fi

pidof -q hyprlock && exit 0

# Variables the styles' locks source: ii's live Material colours ($ii_*, from the
# file ii's wallpaper switcher writes) and $lock_wallpaper, the picture awww shows
# now (or `screenshot` without one). Always written, so `source` finds a file.
lock_vars() {
    local json=$HOME/.local/state/quickshell/user/generated/colors.json
    local out=${XDG_CACHE_HOME:-$HOME/.cache}/yamato/lock-colors.conf
    mkdir -p "${out%/*}"
    local tmp="$out.tmp.$$"
    if [[ -r $json ]] && command -v jq >/dev/null; then
        jq -r 'def c($k; $a): (.[$k] // empty | ltrimstr("#")) as $h | "rgba(\($h)\($a))";
            "$ii_primary = \(c("primary"; "ff"))",
            "$ii_on_primary = \(c("on_primary"; "ff"))",
            "$ii_text = \(c("on_background"; "ff"))",
            "$ii_subtext = \(c("on_surface_variant"; "cc"))",
            "$ii_surface = \(c("surface_container"; "e6"))",
            "$ii_outline = \(c("outline"; "99"))",
            "$ii_error = \(c("error"; "ff"))"' "$json" 2>/dev/null | grep -v '= $' > "$tmp" || : > "$tmp"
    else
        : > "$tmp"
    fi
    local wallpaper
    wallpaper=$(awww query 2>/dev/null | sed -n 's/.*currently displaying: image: //p' | head -n1) || :
    # A `#` starts a comment in hyprlang; `##` is a literal one.
    [[ -n $wallpaper && -r $wallpaper ]] && echo "\$lock_wallpaper = ${wallpaper//#/##}" >> "$tmp"
    mv -f "$tmp" "$out"
}

fallback=$HOME/.config/hypr/hyprlock.conf
cfg=$HOME/.config/yamato/current/hyprlock.conf
[[ -s $cfg ]] || cfg=$fallback
lock_vars || true
# The styles' labels call yamato-lock-info (styles/lock-extras.conf); the spectrum
# it shows is kept fresh for as long as the lock is up. A lock without those
# labels (the fallback one) gets no cava: on a laptop it would only burn battery.
export PATH=$HOME/.local/bin:$PATH
# cava-run ends by itself once no hyprlock runs, so this script's own end (an
# unlock, or a kill with the lock still up) needs no cleanup.
if grep -q 'lock-extras\|lock-player' "$cfg" 2>/dev/null; then
    yamato-lock-info cava-run &
fi
if ! hyprlock -c "$cfg"; then
    [[ $cfg != "$fallback" && -s $fallback ]] && hyprlock -c "$fallback"
fi
