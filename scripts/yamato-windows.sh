#!/usr/bin/env bash
# Window switcher in fuzzel: every window as "workspace · class · title", Enter
# focuses it. Stands in for the quickshell overview (Super+Tab).
set -euo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }

if pids=$(pidof fuzzel); then
    read -ra pids <<<"$pids"
    kill "${pids[@]}"
    exit 0
fi

if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
    list=$(hyprctl -j clients | jq -r 'sort_by(.workspace.id, .at[0])[]
        | select(.mapped and .workspace.id > 0)
        | "\(.address)\t\(.workspace.name)  ·  \(.class)  ·  \(.title)"')
    # Hyprland with a Lua config (0.57+) takes Lua dispatchers; only it knows eval.
    if [[ $(hyprctl eval 'return true' 2>/dev/null) == ok ]]; then
        focus() { hyprctl -q dispatch "hl.dsp.focus({window = \"address:$1\"})"; }
    else
        focus() { hyprctl -q dispatch focuswindow "address:$1"; }
    fi
else
    list=$(niri msg -j windows | jq -r 'sort_by(.workspace_id)[]
        | "\(.id)\t\(.workspace_id)  ·  \(.app_id)  ·  \(.title)"')
    focus() { niri msg action focus-window --id "$1"; }
fi
[[ -n $list ]] || exit 0

args=(--dmenu --index --prompt "$(L "windows  " "окна  ")")
cfg=$HOME/.config/yamato/current/fuzzel.ini
[[ -f $cfg ]] && args+=(--config "$cfg")
i=$(cut -f2- <<<"$list" | fuzzel "${args[@]}") || exit 0
focus "$(sed -n "$((i + 1))p" <<<"$list" | cut -f1)"
