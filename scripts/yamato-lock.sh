#!/usr/bin/env bash
# Locks the session with hyprlock, styled by the current yamato style when it
# ships a hyprlock.conf. hypridle's lock_cmd and the lock bind both land here.
set -euo pipefail

if [[ ${YAMATO_TEST:-} == 1 ]]; then
    echo "yamato-lock: test mode, not locking" >&2
    exit 0
fi

pidof -q hyprlock && exit 0

cfg=$HOME/.config/yamato/current/hyprlock.conf
[[ -s $cfg ]] || cfg=$HOME/.config/hypr/hyprlock.conf
exec hyprlock -c "$cfg"
