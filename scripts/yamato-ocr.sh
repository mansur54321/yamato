#!/usr/bin/env bash
# Recognises text in a screen region (every installed tesseract language) and
# copies it to the clipboard.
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
img=$(mktemp --tmpdir yamato-ocr-XXXXXX.png)
trap 'rm -f "$img"; [[ -z $freeze ]] || kill "$freeze" 2>/dev/null || true' EXIT
region=$(slurp) || exit 0
grim -g "$region" "$img"
[[ -z $freeze ]] || kill "$freeze" 2>/dev/null || true

yamato-msg osd ocr "Распознаю текст…" 2>/dev/null || true
# osd is orientation detection, not a language.
langs=$(tesseract --list-langs 2>/dev/null | awk 'NR > 1 && $1 != "osd" { print $1 }' | paste -sd+)
text=$(tesseract "$img" stdout -l "${langs:-eng}" 2>/dev/null)

if [[ -z ${text//[[:space:]]/} ]]; then
    notify-send -a yamato -i edit-find "Распознавание" "Текст не найден"
    exit 1
fi
printf '%s' "$text" | wl-copy
notify-send -a yamato -i edit-copy "Распознавание" "Текст скопирован"
