#!/usr/bin/env bash
# Screenshot to ~/Pictures/Screenshots and the clipboard: `region` (slurp),
# `output` (the focused output) or `edit` (a region opened in swappy).
set -euo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }

mode=${1:-region}
dir=$(xdg-user-dir PICTURES)/Screenshots
file=$dir/screenshot_$(date +%Y-%m-%d_%H-%M-%S).png
mkdir -p "$dir"

case $mode in
region | edit)
    pidof -q slurp && exit 0
    # The screen is frozen while the region is chosen (hyprpicker's still frame on
    # top), so the cut is the frame that was on screen, not whatever moved since.
    freeze=
    if command -v hyprpicker >/dev/null; then
        hyprpicker -r -z >/dev/null 2>&1 &
        freeze=$!
        sleep 0.2
    fi
    trap '[[ -z $freeze ]] || kill "$freeze" 2>/dev/null || true' EXIT
    geometry=$(slurp) || exit 0
    grim -g "$geometry" "$file"
    [[ -z $freeze ]] || kill "$freeze" 2>/dev/null || true
    ;;
output)
    if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
        output=$(hyprctl -j monitors | jq -r '.[] | select(.focused) | .name')
    else
        output=$(niri msg --json focused-output | jq -r '.name')
    fi
    grim -o "$output" "$file"
    ;;
*)
    echo "usage: yamato-shot region|output|edit" >&2
    exit 2
    ;;
esac

if [[ $mode == edit ]] && command -v swappy >/dev/null; then
    swappy -f "$file" -o "$file"
fi
wl-copy --type image/png <"$file"
notify-send -a yamato -i "$file" "$(L "Screenshot" "Снимок")" "$(L "Copied and saved: ${file##*/}" "Скопирован и сохранён: ${file##*/}")"
