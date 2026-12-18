#!/usr/bin/env bash
# Monitor brightness over DDC/CI with ddcutil, as quickshell ii did for external
# screens: `up` or `down` by 5 % of the maximum, then the OSD. A press that comes
# while the last one is still talking to the monitor is dropped, so a held key
# cannot pile up.
set -euo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }

case ${1:-} in
up) sign=1 ;;
down) sign=-1 ;;
*)
    echo "usage: yamato-brightness up|down" >&2
    exit 2
    ;;
esac

exec 9>"${XDG_RUNTIME_DIR:-/tmp}/yamato-brightness.lock"
flock -n 9 || exit 0
# "VCP 10 C <current> <max>", or "VCP 10 ERR" when the monitor does not answer:
# its empty fields would count as 0 and set the brightness to 0.
read -r _ _ _ value max < <(ddcutil getvcp 10 --brief)
if [[ ! ${value:-} =~ ^[0-9]+$ || ! ${max:-} =~ ^[1-9][0-9]*$ ]]; then
    echo "yamato-brightness: ddcutil could not read VCP 10" >&2
    notify-send -a yamato -i dialog-error "$(L "Brightness" "Яркость")" "$(L "ddcutil could not read the brightness" "ddcutil не прочитал яркость")"
    exit 1
fi
value=$((value + sign * ((max + 10) / 20)))
((value < 1)) && value=1
((value > max)) && value=$max
ddcutil --noverify setvcp 10 "$value"
"$HOME/.local/bin/yamato-msg" osd 光 "$(L "Brightness $((value * 100 / max))%" "Яркость $((value * 100 / max))%")" \
    "$(awk -v v="$value" -v m="$max" 'BEGIN { printf "%.2f", v / m }')"
