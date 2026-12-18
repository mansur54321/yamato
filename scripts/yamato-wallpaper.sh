#!/usr/bin/env bash
# Random wallpaper from the active style's album, falling back to the current
# folder and then ~/Pictures/Wallpapers. `pick` chooses one in
# fuzzel instead. `set [PATH] [--mode dark|light]` applies PATH (yamato's
# wallpaper panel, Ctrl+Super+T); without PATH ii's switcher asks for a file.
# Without awww (the laptop) the path goes to the illogical-impulse config that
# live-wallpaper.service reads, and that restarts. `konachan [--mode …]` downloads
# a random safe-rated picture at least the size of the largest monitor from
# konachan.net into ~/Pictures/Wallpapers/konachan (the last 10 are kept).
set -euo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }

ii_config=${XDG_CONFIG_HOME:-$HOME/.config}/illogical-impulse/config.json
style=$(yamato-msg style 2>/dev/null || cat "${XDG_STATE_HOME:-$HOME/.local/state}/yamato/style" 2>/dev/null || :)
styles=${YAMATO_STYLES:-${XDG_CONFIG_HOME:-$HOME/.config}/yamato/styles}

remember_image() {
    [[ -n $style && -f $1 ]] || return 0
    yamato-msg background selected "$style" "$(realpath -- "$1")" 2>/dev/null || true
}

save_ii_wallpaper() {
    local image=$1 tmp
    [[ -f $ii_config ]] || return 0
    if jq -e --arg p "$image" '.background.wallpaperPath == $p' "$ii_config" >/dev/null; then
        return 0
    fi
    tmp="${ii_config}.tmp.$$"
    if jq --arg p "$image" '.background.wallpaperPath = $p' "$ii_config" >"$tmp"; then
        chmod --reference="$ii_config" "$tmp"
        mv -f "$tmp" "$ii_config"
    else
        rm -f "$tmp"
        return 1
    fi
}

# The laptop's on-style hook restarts its wallpaper service immediately
# after this. Previewing a theme never invokes the hook.
if [[ ${1:-} == sync-theme ]]; then
    [[ -n $style && $style == "${2:-}" ]] || exit 0
    image=$(yamato-msg background still)
    if [[ $image == /* && -f $image && $(yamato-msg style) == "$style" ]]; then
        save_ii_wallpaper "$image"
    fi
    exit 0
fi

# Report active modes in pixels and Hz on both compositors.
display_modes() {
    if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
        hyprctl monitors -j
    elif [[ -n ${NIRI_SOCKET:-} ]]; then
        niri msg -j outputs | jq '[.[] | select(.current_mode != null) | .modes[.current_mode]
            | {width, height, refreshRate: (.refresh_rate / 1000)}]'
    else
        echo '[]'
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
    # A slow network request may finish after the user has changed themes.
    local active
    active=$(yamato-msg style 2>/dev/null) || active=$style
    [[ $active == "$style" ]] || exit 0
    # ii's own switcher also regenerates the Material colours the ii style reads.
    local switchwall=${XDG_CONFIG_HOME:-$HOME/.config}/quickshell/ii/scripts/colors/switchwall.sh
    if [[ -n $image ]] && command -v awww >/dev/null; then
        local fps
        fps=$(display_modes 2>/dev/null | jq -r '[.[].refreshRate | round] | max // 60' 2>/dev/null) || fps=60
        [[ $fps =~ ^[0-9]+$ ]] && ((fps >= 30 && fps <= 360)) || fps=60
        # The new picture grows as a circle from the pointer (from the middle
        # where there is no Hyprland to ask), easing out at the screen's edges.
        local pos=center
        if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
            pos=$(transition_pos) || pos=center
        fi
        yamato-msg background begin "$style" 2>/dev/null || true
        awww img "$image" --transition-type grow --transition-pos "$pos" \
            --transition-duration 1.2 --transition-bezier .22,1,.36,1 --transition-fps "$fps"
        remember_image "$image"
        if [[ $style == ii && -x $switchwall ]]; then
            "$switchwall" --image "$image" "$@" >/dev/null 2>&1 || true
        elif [[ $style == ii || -z $style ]]; then
            save_ii_wallpaper "$image"
        fi
        exit 0
    fi
    # An album already supplies its own colours. Only ii needs to regenerate
    # Material colours, which also starts its global wallpaper helper.
    if [[ -n $image && $style != ii && $(realpath -m -- "$image") == "$(realpath -m -- "$styles")/"*/walls/* ]]; then
        save_ii_wallpaper "$image"
    elif [[ -x $switchwall ]]; then
        "$switchwall" ${image:+--image "$image"} "$@" >/dev/null 2>&1 || return 0
        if [[ -z $image && -f $ii_config ]]; then
            image=$(jq -r '.background.wallpaperPath // empty' "$ii_config" 2>/dev/null) || true
        fi
    elif [[ -n $image ]]; then
        save_ii_wallpaper "$image"
    fi
    remember_image "$image"
    if systemctl --user list-unit-files live-wallpaper.service >/dev/null 2>&1; then
        exec systemctl --user restart live-wallpaper.service
    fi
}

konachan() {
    local dir=$HOME/Pictures/Wallpapers/konachan min_w min_h tags posts id url ext out md5
    mkdir -p "$dir"
    read -r min_w min_h < <(display_modes 2>/dev/null | jq -r '"\([.[].width] | max) \([.[].height] | max)"') || true
    [[ $min_w =~ ^[0-9]+$ && $min_h =~ ^[0-9]+$ ]] || { min_w=1920 min_h=1080; }
    # Prefer archived work from before the spread of generative image models.
    tags=$(jq -rn --arg t "rating:safe date:<2022-01-01 -waifu2x -upscaled width:>=$min_w height:>=$min_h score:>=20 order:random" '$t | @uri')
    for _ in 1 2 3; do
        posts=$(curl -fsSL --max-time 20 "https://konachan.net/post.json?tags=$tags&limit=10") || continue
        posts=$(jq -er --argjson w "$min_w" --argjson h "$min_h" '.[] | select(
            .rating == "s" and .width >= $w and .height >= $h and (.id | type) == "number"
            and ((.file_url // "") | startswith("https://konachan.net/"))
            and ((.md5 // "") | test("^[0-9a-f]{32}$")) and (.created_at | type) == "number"
            and .created_at < 1640995200 and ((.tags // "") | test("(^| )(ai_generated|ai_assisted|waifu2x|upscaled)( |$)") | not))
            | [.id, .file_url, .md5] | @tsv' <<<"$posts") || continue
        while IFS=$'\t' read -r id url md5; do
            ext=${url%%\?*}
            ext=${ext##*.}
            ext=${ext,,}
            [[ $ext =~ ^(jpe?g|png|webp)$ ]] || continue
            out=$dir/konachan-$id.$ext
            if [[ -f $out ]]; then
                [[ $(md5sum < "$out") == "$md5  -" ]] || continue
                apply "$out" "$@"
                return
            fi
            if ! curl -fsSL --max-time 120 "$url" -o "$out.part.$$" || [[ $(md5sum < "$out.part.$$") != "$md5  -" ]]; then
                rm -f "$out.part.$$"
                continue
            fi
            mv -n "$out.part.$$" "$out" || { rm -f "$out.part.$$"; continue; }
            # Keep the newest 10.
            find "$dir" -maxdepth 1 -type f -regextype posix-extended -regex '.*/konachan-[0-9]+\.(jpe?g|png|webp)' -printf '%T@ %p\n' | sort -rn | tail -n +11 |
                cut -d' ' -f2- | xargs -r -d '\n' rm -f
            apply "$out" "$@"
            return
        done <<<"$posts"
    done
    notify-send -a yamato -i image-x-generic "$(L "Wallpaper" "Обои")" "$(L "Konachan: could not download a picture" "Konachan: не удалось скачать картинку")"
    exit 1
}

if [[ ${1:-} == konachan ]]; then
    shift
    konachan "$@"
    exit 0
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
if [[ -n $style && -d $styles/$style/walls ]]; then
    dir=$(realpath -- "$styles/$style/walls")
elif [[ -n $current && -d ${current%/*} ]]; then
    dir=${current%/*}
fi

images=()
while IFS= read -r -d '' f; do
    [[ $f == "$current" ]] || images+=("$f")
done < <(find "$dir" -maxdepth 1 -type f -iregex '.*\.\(jpe?g\|png\|webp\|avif\|bmp\|svg\)' -print0 | sort -z)

if ((${#images[@]} == 0)); then
    notify-send -a yamato -i image-x-generic "$(L "Wallpaper" "Обои")" "$(L "No other pictures in $dir" "В $dir нет других картинок")"
    exit 1
fi

if [[ ${1:-} == pick ]]; then
    args=(--dmenu --index --prompt "$(L "wallpaper  " "обои  ")")
    cfg=$HOME/.config/yamato/current/fuzzel.ini
    [[ -f $cfg ]] && args+=(--config "$cfg")
    i=$(printf '%s\n' "${images[@]##*/}" | fuzzel "${args[@]}") || exit 0
    image=${images[i]}
else
    image=${images[RANDOM % ${#images[@]}]}
fi

apply "$image"
