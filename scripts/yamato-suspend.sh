#!/usr/bin/env bash
# Locks the screen, then suspends. hypridle's inhibit_sleep needs
# hyprland-lock-notify, which niri lacks, so the lock is done here first.
set -euo pipefail

if [[ ${YAMATO_TEST:-} == 1 ]]; then
    echo "yamato-suspend: test mode, not suspending" >&2
    exit 0
fi

pidof -q hyprlock || { "$(dirname "$(readlink -f "$0")")/yamato-lock.sh" & }
for _ in $(seq 50); do pidof -q hyprlock && break; sleep 0.1; done
pidof -q hyprlock || { echo "yamato-suspend: the lock did not start, not suspending" >&2; exit 1; }
sleep 0.5
systemctl suspend || loginctl suspend
