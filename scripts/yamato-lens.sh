#!/usr/bin/env bash
# Select a region and submit it straight to Google Lens. Never publish it to a file host.
set -euo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }
umask 077

pidof -q slurp && exit 0
for tool in grim slurp curl xdg-open; do
    if ! command -v "$tool" >/dev/null; then
        notify-send -a Yamato -i dialog-error "Google Lens" "$(L "$tool not found" "Не найден $tool")"
        exit 1
    fi
done

img=$(mktemp --tmpdir="${XDG_RUNTIME_DIR:-/tmp}" yamato-lens-XXXXXX.png)
freeze=
thaw() {
    if [[ -n $freeze ]]; then
        kill "$freeze" 2>/dev/null || true
        wait "$freeze" 2>/dev/null || true
        freeze=
    fi
}
trap 'thaw; rm -f -- "$img"' EXIT
if command -v hyprpicker >/dev/null; then
    hyprpicker -r -z >/dev/null 2>&1 &
    freeze=$!
    sleep 0.2
fi
region=$(slurp) || exit 0
[[ -n $region ]] || exit 0
if ! grim -g "$region" "$img" || [[ ! -s $img ]]; then
    thaw
    notify-send -a Yamato -i dialog-error "Google Lens" "$(L "Could not capture the selected region" "Не удалось снять выбранную область")"
    exit 1
fi
thaw

yamato-msg osd lens "$(L "Searching Google Lens…" "Поиск в Google Lens…")" 2>/dev/null || true
# Use the file form from Chromium's Lens search. Follow only a result in the browser,
# never replay the multipart POST to a redirected host.
endpoint="https://lens.google.com/v3/upload?ep=cntpubb&hl=$(L en ru)&st=$(date +%s%3N)"
target=$(curl -q -fsS --proto '=https' --connect-timeout 6 --max-time 24 \
    -F "encoded_image=@$img;type=image/png;filename=region.png" \
    -o /dev/null -w '%{redirect_url}' "$endpoint") || target=
case "$target" in
    https://lens.google.com/search\?*|https://www.google.com/search\?*|https://consent.google.com/m\?*)
        if xdg-open "$target"; then exit 0; fi
        reason="$(L "Could not open the result in the browser" "Не удалось открыть результат в браузере")" ;;
    *) reason="$(L "Google Lens returned no result" "Google Lens не вернул результат")" ;;
esac

# Leave the clipboard alone unless the user chooses the alternative.
if command -v wl-copy >/dev/null; then
    choice=$(timeout 25 notify-send -e -t 20000 -a Yamato -i dialog-warning \
        --action="copy=$(L "Copy and open search" "Скопировать и открыть поиск")" "Google Lens" \
        "$(L "$reason. You can paste the screenshot manually." "$reason. Можно вставить снимок вручную.")") || choice=
    if [[ $choice == copy ]] && wl-copy --type image/png < "$img"; then
        xdg-open "https://images.google.com/?hl=$(L en ru)"
        exit 0
    fi
else
    notify-send -a Yamato -i dialog-error "Google Lens" "$reason"
fi
exit 1
