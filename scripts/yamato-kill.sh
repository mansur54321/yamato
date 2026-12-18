#!/usr/bin/env bash
# Kills the process of the focused window with SIGKILL, for apps that ignore a
# normal close. When the process has other windows too (one kitty -1 runs every
# terminal), the first press only warns and a second press within 3 s kills.
set -euo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }

if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
    pid=$(hyprctl -j activewindow | jq -r '.pid // empty')
else
    pid=$(niri msg --json focused-window | jq -r '.pid // empty')
fi
[[ $pid =~ ^[0-9]+$ ]] || exit 0

# X11 windows report the pid of xwayland-satellite (comm is cut to 15 chars);
# killing it would close every X11 window at once.
comm=$(cat "/proc/$pid/comm" 2>/dev/null) || exit 0
if [[ $comm == xwayland-satell* ]]; then
    notify-send -a yamato -i dialog-warning "$(L "Force close" "Принудительное закрытие")" "$(L "X11 windows cannot be closed this way" "X11-окна так не закрыть")"
    exit 1
fi

if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
    read -r n apps < <(hyprctl -j clients | jq -r --argjson pid "$pid" \
        '[.[] | select(.pid == $pid) | .class // "?"] | "\(length) \(unique | join(", "))"')
else
    read -r n apps < <(niri msg --json windows | jq -r --argjson pid "$pid" \
        '[.[] | select(.pid == $pid) | .app_id // "?"] | "\(length) \(unique | join(", "))"')
fi
# The stamp holds the pid and the time (ns) of the press that warned.
stamp=${XDG_RUNTIME_DIR:-/tmp}/yamato-kill.stamp
if ((n > 1)); then
    now=$(date +%s%N)
    { read -r armed at <"$stamp"; } 2>/dev/null || true
    if [[ ${armed:-} != "$pid" || ! ${at:-} =~ ^[0-9]+$ ]] || ((now - at > 3000000000)); then
        echo "$pid $now" >"$stamp"
        notify-send -a yamato -i dialog-warning -t 3000 "$(L "Force close" "Принудительное закрытие")" \
            "$(L "All $apps windows ($n) will close. Press again within 3 s" "Закроются все окна $apps ($n). Нажмите ещё раз в течение 3 с")"
        exit 0
    fi
fi
rm -f "$stamp"
kill -9 "$pid"
