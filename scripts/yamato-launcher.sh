#!/usr/bin/env bash
# App launcher. A second press closes an open fuzzel, as on Hyprland.
set -euo pipefail

if pids=$(pidof fuzzel); then
    read -ra pids <<<"$pids"
    kill "${pids[@]}"
    exit 0
fi

cfg=$HOME/.config/yamato/current/fuzzel.ini
if [[ -s $cfg ]]; then
    exec fuzzel --config "$cfg"
fi
exec fuzzel
