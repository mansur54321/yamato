#!/usr/bin/env bash
# Random wallpaper from the folder of the current one, like Hyprland's
# Ctrl+Super+Alt+T; falls back to ~/Pictures/Wallpapers. `pick` chooses one in
# fuzzel instead. `set [PATH] [--mode dark|light]` applies PATH (yamato's
# wallpaper panel, Ctrl+Super+T); without PATH ii's switcher asks for a file.
# Without awww (the laptop) the path goes to the illogical-impulse config that
# live-wallpaper.service reads, and that restarts. `konachan [--mode …]` downloads
# a random safe-rated picture at least the size of the largest monitor from
# konachan.net into ~/Pictures/Wallpapers/konachan (the last 10 are kept).
set -euo pipefail

ii_config=${XDG_CONFIG_HOME:-$HOME/.config}/illogical-impulse/config.json

save_ii_wallpaper() {
    local image=$1 tmp
    [[ -f $ii_config ]] || return 0
    tmp="${ii_config}.tmp.$$"
    if jq --arg p "$image" '.background.wallpaperPath = $p' "$ii_config" >"$tmp"; then
        mv -f "$tmp" "$ii_config"
    else
        rm -f "$tmp"
    fi
}

# The pointer on its monitor in awww's terms: pixels from the left and from
# the bottom of that monitor.
transition_pos() {
    local cursor x y
    cursor=$(hyprctl cursorpos 2>/dev/null) || return 1
    x=${cursor%%,*} y=${cursor##*, }
    hyprctl monitors -j 2>/dev/null | jq -er --argjson x "$x" --argjson y "$y" '
        map(select($x >= .x and $y >= .y and $x < .x + .width / .scale and $y < .y + .height / .scale))
        | first
        | "\((($x - .x) * .scale) | round),\((.height - ($y - .y) * .scale) | round)"'
}

# apply IMAGE [switchwall args…]
apply() {
    local image=$1
    shift
    # ii's own switcher also regenerates the Material colours the ii style reads.
    local switchwall=${XDG_CONFIG_HOME:-$HOME/.config}/quickshell/ii/scripts/colors/switchwall.sh
    if [[ -n $image ]] && command -v awww >/dev/null; then
        local fps=60
        if command -v hyprctl >/dev/null && [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
            fps=$(hyprctl monitors -j 2>/dev/null | jq -r '[.[].refreshRate | round] | max // 60' 2>/dev/null) || fps=60
        fi
        [[ $fps =~ ^[0-9]+$ ]] && ((fps >= 30 && fps <= 360)) || fps=60
        # The new picture grows as a circle from the pointer (from the middle
        # where there is no Hyprland to ask), easing out at the screen's edges.
        local pos=center
        if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
            pos=$(transition_pos) || pos=center
        fi
        awww img "$image" --transition-type grow --transition-pos "$pos" \
            --transition-duration 1.2 --transition-bezier .22,1,.36,1 --transition-fps "$fps"
        # The path in ii's config is the wallpaper yamato puts back for styles
        # without their own; under ii the switcher also recolours the style.
        local style
        style=$(cat "${XDG_STATE_HOME:-$HOME/.local/state}/yamato/style" 2>/dev/null) || true
        if [[ $style == ii && -x $switchwall ]]; then
            "$switchwall" --image "$image" "$@" >/dev/null 2>&1 || true
        else
            save_ii_wallpaper "$image"
        fi
        exit 0
    fi
    if [[ -x $switchwall ]]; then
        "$switchwall" ${image:+--image "$image"} "$@" >/dev/null 2>&1 || true
    elif [[ -n $image ]]; then
        save_ii_wallpaper "$image"
    fi
    if systemctl --user list-unit-files live-wallpaper.service >/dev/null 2>&1; then
        exec systemctl --user restart live-wallpaper.service
    fi
}

konachan() {
    local dir=$HOME/Pictures/Wallpapers/konachan min_w=1920 min_h=1080 tags posts n i url ext out
    mkdir -p "$dir"
    if command -v hyprctl >/dev/null; then
        read -r min_w min_h < <(hyprctl monitors -j | jq -r '"\([.[].width] | max) \([.[].height] | max)"') || true
    fi
    [[ $min_w =~ ^[0-9]+$ && $min_h =~ ^[0-9]+$ ]] || { min_w=1920 min_h=1080; }
    tags=$(jq -rn --arg t "rating:safe width:>=$min_w height:>=$min_h score:>=20 order:random" '$t | @uri')
    for _ in 1 2 3; do
        posts=$(curl -fsSL --max-time 20 "https://konachan.net/post.json?tags=$tags&limit=10") || continue
        n=$(jq length <<<"$posts")
        for ((i = 0; i < n; i++)); do
            url=$(jq -r ".[$i].file_url // empty" <<<"$posts")
            [[ -n $url ]] || continue
            ext=${url%%\?*}
            ext=${ext##*.}
            ext=${ext,,}
            [[ $ext =~ ^(jpe?g|png|webp)$ ]] || continue
            out=$dir/konachan-$(jq -r ".[$i].id" <<<"$posts").$ext
            curl -fsSL --max-time 120 "$url" -o "$out.part" || { rm -f "$out.part"; continue; }
            mv "$out.part" "$out"
            # Keep the newest 10.
            find "$dir" -maxdepth 1 -type f -name 'konachan-*' -printf '%T@ %p\n' | sort -rn | tail -n +11 |
                cut -d' ' -f2- | xargs -r -d '\n' rm -f
            apply "$out" "$@"
        done
    done
    notify-send -a yamato -i image-x-generic "Обои" "Konachan: не удалось скачать картинку"
    exit 1
}

if [[ ${1:-} == konachan ]]; then
    shift
    konachan "$@"
fi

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
