#!/usr/bin/env bash
# On-screen keyboard (wvkbd): a press starts it, the next one quits it, so it
# costs nothing while closed. Colours follow the monochrome sumi style.
set -euo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }

if pkill -x wvkbd-mobintl; then
    exit 0
fi
command -v wvkbd-mobintl >/dev/null || {
    notify-send -a yamato "$(L "On-screen keyboard" "Экранная клавиатура")" "$(L "wvkbd is not installed" "wvkbd не установлен")"
    exit 1
}
exec wvkbd-mobintl -L 300 -H 300 -R 3 --fn "Sans 16" \
    -l full,special,cyrillic,emoji --landscape-layers landscape,landscapespecial,cyrillic \
    --bg 101010 --fg 1c1c1c --fg-sp 141414 --press 3a3a3a --press-sp 3a3a3a \
    --text dcdcdc --text-sp 8c8c8c
