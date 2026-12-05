#!/usr/bin/env bash
# ii's music recognition (recognize-music.sh -i 4 -t 16 -s monitor): records what
# plays for up to 16 s, asks songrec every 4 s, and notifies with Shazam/YouTube.
# The overview's music button runs it; SIGTERM stops it quietly.
set -uo pipefail

interval=4 total=16
for tool in songrec parec pactl ffmpeg jq; do
    command -v "$tool" >/dev/null || { notify-send -a yamato "Couldn't recognize music" "$tool is missing"; exit 1; }
done
source=$(pactl get-default-sink).monitor
tmp=$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/yamato-songrec.XXXXXX")
cleanup() {
    pkill -P $$ parec >/dev/null 2>&1 || true
    rm -rf "$tmp"
}
trap cleanup EXIT
trap 'exit 0' TERM INT

parec --device="$source" --format=s16le --rate=44100 --channels=2 >"$tmp/rec.raw" &
start=$SECONDS
result=
while ((SECONDS - start < total)); do
    sleep "$interval" & wait $!
    ffmpeg -f s16le -ar 44100 -ac 2 -i "$tmp/rec.raw" -acodec libmp3lame -y -hide_banner -loglevel error "$tmp/rec.mp3" 2>/dev/null
    out=$(songrec audio-file-to-recognized-song "$tmp/rec.mp3" 2>/dev/null || true)
    if grep -q '"matches": \[' <<<"$out" && ((${#out} > 300)); then
        result=$out
        break
    fi
done

if [[ -z $result ]] || [[ $(jq -r '.track.title // empty' <<<"$result") == "" ]]; then
    notify-send -a yamato "Couldn't recognize music" "Make sure you have songrec installed and that music is playing"
    exit 0
fi
title=$(jq -r '.track.title' <<<"$result")
subtitle=$(jq -r '.track.subtitle // ""' <<<"$result")
url=$(jq -r '.track.url // ""' <<<"$result")
# Detach the notification action wait so overview's recording toggle resets at once.
(
    action=$(notify-send -a yamato "Music Recognized" "$title - $subtitle" -A Shazam -A YouTube)
    case $action in
        0) xdg-open "$url" >/dev/null 2>&1 ;;
        1) xdg-open "https://www.youtube.com/results?search_query=$(jq -rn --arg q "$title - $subtitle" '$q|@uri')" >/dev/null 2>&1 ;;
    esac
) </dev/null >/dev/null 2>&1 &
