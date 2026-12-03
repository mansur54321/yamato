#!/usr/bin/env bash
# Locks the session with hyprlock, styled by the current yamato style when it
# ships a hyprlock.conf. hypridle's lock_cmd and the lock bind both land here.
set -euo pipefail

if [[ ${YAMATO_TEST:-} == 1 ]]; then
    echo "yamato-lock: test mode, not locking" >&2
    exit 0
fi

pidof -q hyprlock && exit 0

# ii's lock takes ii's live Material colours: $ii_* for hyprlock from the file ii's
# wallpaper switcher writes. Always written, so the `source` in it finds a file.
ii_colors() {
    local json=$HOME/.local/state/quickshell/user/generated/colors.json
    local out=${XDG_CACHE_HOME:-$HOME/.cache}/yamato/lock-colors.conf
    mkdir -p "${out%/*}"
    if [[ -r $json ]] && command -v jq >/dev/null; then
        jq -r 'def c($k; $a): (.[$k] // empty | ltrimstr("#")) as $h | "rgba(\($h)\($a))";
            "$ii_primary = \(c("primary"; "ff"))",
            "$ii_on_primary = \(c("on_primary"; "ff"))",
            "$ii_text = \(c("on_background"; "ff"))",
            "$ii_subtext = \(c("on_surface_variant"; "cc"))",
            "$ii_surface = \(c("surface_container"; "e6"))",
            "$ii_outline = \(c("outline"; "99"))",
            "$ii_error = \(c("error"; "ff"))"' "$json" 2>/dev/null | grep -v '= $' > "$out.tmp" || : > "$out.tmp"
    else
        : > "$out.tmp"
    fi
    mv "$out.tmp" "$out"
}

cfg=$HOME/.config/yamato/current/hyprlock.conf
[[ -s $cfg ]] || cfg=$HOME/.config/hypr/hyprlock.conf
ii_colors
exec hyprlock -c "$cfg"
