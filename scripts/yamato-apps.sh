#!/usr/bin/env bash
# Apps and a calculator in one rofi: type to find an application, Enter starts it.
# Text that matches no application (or starts with "=") goes to qalc instead,
# and Enter on the result copies it.
set -euo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }

if pids=$(pidof rofi); then
    read -ra pids <<<"$pids"
    kill "${pids[@]}"
    exit 0
fi

placeholder=$(L "app or expression" "программа или выражение")
theme='
* { bg: #0b1220d9; fg: #c9d6e5; accent: #a8d2f2; }
window { width: 560px; background-color: @bg; border: 1px; border-color: #bcdcf84d; border-radius: 13px; }
mainbox { padding: 14px 22px; spacing: 8px; background-color: transparent; }
inputbar { children: [prompt, entry]; spacing: 8px; background-color: transparent; }
prompt { text-color: @accent; background-color: transparent; }
entry { text-color: #eaf1f8; placeholder: "'"$placeholder"'"; placeholder-color: #6f8098; background-color: transparent; }
message { background-color: transparent; padding: 0; }
textbox { text-color: #f2b46a; background-color: transparent; }
listview { lines: 9; scrollbar: false; fixed-height: false; background-color: transparent; }
element { padding: 6px 8px; spacing: 10px; border-radius: 7px; background-color: transparent; text-color: @fg; }
element selected.normal { background-color: #a8d2f22e; text-color: #eaf1f8; }
element-icon { size: 1.8em; background-color: transparent; }
element-text { vertical-align: 0.5; background-color: transparent; text-color: inherit; highlight: bold #f2b46a; }
'
font="Noto Sans CJK JP 12"

# name <TAB> icon <TAB> .desktop path, one per application id; the first data
# directory in the search order wins, as in the desktop-entry spec.
IFS=: read -ra dirs <<<"${XDG_DATA_HOME:-$HOME/.local/share}:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
mapfile -t apps < <(
    for d in "${dirs[@]}"; do compgen -G "$d/applications/*.desktop" >/dev/null && printf '%s\n' "$d"/applications/*.desktop; done |
        xargs -d '\n' awk -F= '
            function flush() { if (name != "" && !skip && !(id in seen)) { seen[id] = 1; print name "\t" icon "\t" file } }
            FNR == 1 { flush(); file = FILENAME; id = FILENAME; sub(/.*\//, "", id); name = icon = ""; skip = 0; sect = 0; typ = "" }
            /^\[/ { sect = ($0 == "[Desktop Entry]"); next }
            !sect { next }
            $1 == "Name" { name = substr($0, 6) }
            $1 == "Icon" { icon = substr($0, 6) }
            $1 == "Type" && $2 != "Application" { skip = 1 }
            ($1 == "NoDisplay" || $1 == "Hidden") && $2 == "true" { skip = 1 }
            END { flush() }' |
        sort -f -t$'\t' -k1,1
)

out=$(for line in "${apps[@]}"; do
    IFS=$'\t' read -r name icon _ <<<"$line"
    if [[ -n $icon ]]; then printf '%s\0icon\x1f%s\n' "$name" "$icon"; else printf '%s\n' "$name"; fi
done | rofi -dmenu -i -show-icons -format 'i:f' -p "雪" \
    -mesg "$(L "A leading = or text with no match goes to the calculator (qalc)" "= в начале или текст без совпадений — калькулятор (qalc)")" \
    -font "$font" -theme-str "$theme") || exit 0
[[ -n $out ]] || exit 0
idx=${out%%:*}
text=${out#*:}

if [[ $idx -ge 0 && $text != =* ]]; then
    IFS=$'\t' read -r _ _ path <<<"${apps[idx]}"
    exec setsid -f gio launch "$path"
fi

expr=${text#=}
[[ -n ${expr// } ]] || exit 0
result=$(qalc -t -- "$expr" 2>&1 | tail -n1)
# Enter copies the result, Esc closes.
printf '%s\n' "$result" | rofi -dmenu -p "=" -mesg "$expr" -font "$font" -theme-str "$theme" >/dev/null || exit 0
wl-copy <<<"$result"
