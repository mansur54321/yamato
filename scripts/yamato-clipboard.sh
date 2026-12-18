#!/usr/bin/env bash
# Clipboard history: pick a cliphist entry in rofi (images get thumbnails) and
# copy it back.
set -euo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }

if pids=$(pidof rofi); then
    read -ra pids <<<"$pids"
    kill "${pids[@]}"
    exit 0
fi

cache=${XDG_RUNTIME_DIR:-/tmp}/yamato-clipboard
mkdir -p "$cache"

# Thumbnails are cached by cliphist id; only the newest entries are converted so
# that opening stays quick even with a long history.
max_thumbs=40
mapfile -t lines < <(cliphist list)
rows=()
icons=()
keep=()
thumbs=0
for line in "${lines[@]}"; do
    id=${line%%$'\t'*}
    text=${line#*$'\t'}
    icon=
    if [[ $text =~ ^\[\[\ binary\ data\ .*\ (png|jpe?g|bmp|webp|gif)\  ]] && ((thumbs < max_thumbs)); then
        thumbs=$((thumbs + 1))
        thumb=$cache/$id.png
        if [[ ! -s $thumb ]]; then
            cliphist decode <<<"$line" | magick "${BASH_REMATCH[1]}:-[0]" -thumbnail 192x192 "$thumb" 2>/dev/null || rm -f "$thumb"
        fi
        if [[ -s $thumb ]]; then
            keep+=("$thumb")
            icon=$thumb
        fi
    fi
    rows+=("$text")
    icons+=("$icon")
done
# Drop thumbnails of entries that left the history.
find "$cache" -name '*.png' -type f | grep -vxFf <(printf '%s\n' "${keep[@]}") | xargs -r rm -f || true

placeholder=$(L "Search" "Поиск")
theme='
* { bg: #0b1220d9; fg: #c9d6e5; accent: #a8d2f2; hit: #f2b46a; }
window { width: 560px; background-color: @bg; border: 1px; border-color: #bcdcf84d; border-radius: 13px; }
mainbox { padding: 14px 22px; spacing: 8px; background-color: transparent; }
inputbar { children: [prompt, entry]; spacing: 8px; background-color: transparent; }
prompt { text-color: @accent; background-color: transparent; }
entry { text-color: #eaf1f8; placeholder: "'"$placeholder"'"; placeholder-color: #6f8098; background-color: transparent; }
listview { lines: 8; scrollbar: false; fixed-height: false; background-color: transparent; }
element { padding: 6px 8px; spacing: 10px; border-radius: 7px; background-color: transparent; text-color: @fg; }
element selected.normal { background-color: #a8d2f22e; text-color: #eaf1f8; }
element-icon { size: 3.4em; background-color: transparent; }
element-text { vertical-align: 0.5; background-color: transparent; text-color: inherit; highlight: bold #f2b46a; }
'

# Esc leaves the clipboard alone instead of copying an empty string.
idx=$(for i in "${!rows[@]}"; do
    if [[ -n ${icons[i]} ]]; then printf '%s\0icon\x1f%s\n' "${rows[i]}" "${icons[i]}"; else printf '%s\n' "${rows[i]}"; fi
done | rofi -dmenu -i -show-icons -format i -p "雪" \
    -font "Noto Sans CJK JP 12" -theme-str "$theme") || exit 0
[[ -n $idx ]] || exit 0
cliphist decode <<<"${lines[idx]}" | wl-copy
