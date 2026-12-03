#!/usr/bin/env bash
# Google Lens on a screen region, the way Hyprland's Super+Shift+A does it: the
# snapshot goes to uguu.se (public, deleted after a few hours) and Lens opens
# it by URL in the browser.
set -euo pipefail

pidof -q slurp && exit 0
# The screen is frozen while the region is chosen (hyprpicker's still frame on
# top), so the cut is the frame that was on screen, not whatever moved since.
freeze=
if command -v hyprpicker >/dev/null; then
    hyprpicker -r -z >/dev/null 2>&1 &
    freeze=$!
    sleep 0.2
fi
img=$(mktemp --tmpdir yamato-lens-XXXXXX.png)
trap 'rm -f "$img"; [[ -z $freeze ]] || kill "$freeze" 2>/dev/null || true' EXIT
region=$(slurp) || exit 0
grim -g "$region" "$img"
[[ -z $freeze ]] || kill "$freeze" 2>/dev/null || true

url=$(curl -sS --max-time 30 -F "files[]=@$img" https://uguu.se/upload |
    jq -r '.files[0].url // empty | @uri') || url=
if [[ -z $url ]]; then
    notify-send -a yamato -i dialog-error "Google Lens" "Не удалось загрузить снимок"
    exit 1
fi
xdg-open "https://lens.google.com/uploadbyurl?url=$url"
