#!/usr/bin/env bash
# Random wallpaper from the folder of the current one, like Hyprland's
# Ctrl+Super+Alt+T; falls back to ~/Pictures/Wallpapers. `pick` chooses one in
# fuzzel instead. `set [PATH] [--mode dark|light]` applies PATH (yamato's
# wallpaper panel, Ctrl+Super+T); without PATH ii's switcher asks for a file.
# Without awww (the laptop) the path goes to the illogical-impulse config that
# live-wallpaper.service reads, and that restarts.
set -euo pipefail

ii_config=${XDG_CONFIG_HOME:-$HOME/.config}/illogical-impulse/config.json

# apply IMAGE [switchwall args…]
apply() {
    local image=$1
    shift
    # ii's own switcher also regenerates the Material colours the ii style reads.
    local switchwall=${XDG_CONFIG_HOME:-$HOME/.config}/quickshell/ii/scripts/colors/switchwall.sh
    if [[ -n $image ]] && command -v awww >/dev/null; then
        awww img "$image" --transition-type fade --transition-fps 200
        # The path in ii's config is the wallpaper yamato puts back for styles
        # without their own; under ii the switcher also recolours the style.
        local style
        style=$(cat "${XDG_STATE_HOME:-$HOME/.local/state}/yamato/style" 2>/dev/null) || true
        if [[ $style == ii && -x $switchwall ]]; then
            "$switchwall" --image "$image" "$@" >/dev/null 2>&1 || true
        else
            json=$(jq --arg p "$image" '.background.wallpaperPath = $p' "$ii_config")
            printf '%s\n' "$json" >"$ii_config"
        fi
        exit 0
    fi
    if [[ -x $switchwall ]]; then
        "$switchwall" ${image:+--image "$image"} "$@" >/dev/null 2>&1 || true
    elif [[ -n $image ]]; then
        json=$(jq --arg p "$image" '.background.wallpaperPath = $p' "$ii_config")
        printf '%s\n' "$json" >"$ii_config"
    fi
    exec systemctl --user restart live-wallpaper.service
}

if [[ ${1:-} == set ]]; then
    shift
    image=
    if [[ $# -gt 0 && $1 != --* ]]; then
        image=$1
        shift
    fi
    apply "$image" "$@"
fi

if command -v awww >/dev/null; then
    current=$(awww query 2>/dev/null | sed -n 's/.*, currently displaying: image: //p') || true
else
    current=$(jq -r '.background.wallpaperPath // empty' "$ii_config" 2>/dev/null) || true
fi
current=${current%%$'\n'*}
dir=$HOME/Pictures/Wallpapers
if [[ -n $current && -d ${current%/*} ]]; then
    dir=${current%/*}
fi

images=()
while IFS= read -r -d '' f; do
    [[ $f == "$current" ]] || images+=("$f")
done < <(find "$dir" -maxdepth 1 -type f -iregex '.*\.\(jpe?g\|png\|webp\|avif\|bmp\|svg\)' -print0 | sort -z)

if ((${#images[@]} == 0)); then
    notify-send -a yamato -i image-x-generic "Обои" "В $dir нет других картинок"
    exit 1
fi

if [[ ${1:-} == pick ]]; then
    args=(--dmenu --index --prompt "обои  ")
    cfg=$HOME/.config/yamato/current/fuzzel.ini
    [[ -f $cfg ]] && args+=(--config "$cfg")
    i=$(printf '%s\n' "${images[@]##*/}" | fuzzel "${args[@]}") || exit 0
    image=${images[i]}
else
    image=${images[RANDOM % ${#images[@]}]}
fi

apply "$image"
