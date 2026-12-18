#!/usr/bin/env bash
# Capture at most 16 seconds from the output. Keep links in the notification
# history without a separate process waiting for each recognised song.
set -uo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }

interval=4 total=16
for tool in songrec parec pactl ffmpeg jq timeout; do
    command -v "$tool" >/dev/null || { notify-send -a yamato "$(L "Could not recognize the track" "Не удалось распознать трек")" "$(L "$tool not found" "Не найден $tool")"; exit 1; }
done
if ! sink=$(pactl get-default-sink) || [[ -z $sink ]]; then
    notify-send -a yamato "$(L "Could not recognize the track" "Не удалось распознать трек")" "$(L "No audio output device" "Нет устройства вывода звука")"
    exit 1
fi
tmp=$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/yamato-songrec.XXXXXX") || exit 1
capture=
job=
cleanup() {
    if [[ -n $job ]]; then
        kill "$job" 2>/dev/null || true
        wait "$job" 2>/dev/null || true
    fi
    if [[ -n $capture ]]; then
        kill "$capture" 2>/dev/null || true
        wait "$capture" 2>/dev/null || true
    fi
    rm -f -- "$tmp/rec.raw" "$tmp/rec.mp3" "$tmp/match.json"
    rmdir -- "$tmp"
}
trap cleanup EXIT
trap 'exit 0' TERM INT

timeout -k 1 "$total" parec --device="$sink.monitor" --latency-msec=80 \
    --format=s16le --rate=44100 --channels=2 >"$tmp/rec.raw" &
capture=$!
start=$SECONDS
body=
while ((SECONDS - start < total)); do
    left=$((total - SECONDS + start))
    sleep "$((left < interval ? left : interval))" & job=$!
    wait "$job"; job=
    [[ -s $tmp/rec.raw ]] || continue
    ffmpeg -nostdin -f s16le -ar 44100 -ac 2 -i "$tmp/rec.raw" -acodec libmp3lame -y -hide_banner -loglevel error "$tmp/rec.mp3" 2>/dev/null || continue
    timeout -k 1 6 songrec audio-file-to-recognized-song "$tmp/rec.mp3" >"$tmp/match.json" 2>/dev/null & job=$!
    wait "$job" || { job=; continue; }
    job=
    if body=$(jq -er '
        .track | select(.title | type == "string" and length > 0) |
        ([.title, .subtitle] | map(select(type == "string" and length > 0)) | join(" — ")) as $track |
        (if (.url // "" | startswith("https://")) then
            "<a href=\"\(.url | @html)\">Shazam</a>    "
        else "" end) as $shazam |
        "\($track | @html)\n\($shazam)<a href=\"https://www.youtube.com/results?search_query=\($track | @uri)\">YouTube</a>"
    ' "$tmp/match.json"); then
        break
    fi
    body=
done

if [[ -n $body ]]; then
    jq -r '[.track.title, .track.subtitle] | map(select(type == "string" and length > 0)) | join(" — ")' "$tmp/match.json"
    notify-send -a yamato -i audio-x-generic "$(L "Track found" "Трек найден")" "$body"
else
    notify-send -a yamato "$(L "Could not recognize the track" "Не удалось распознать трек")" "$(L "Try again during playback" "Попробуйте ещё раз во время воспроизведения")"
    exit 1
fi
