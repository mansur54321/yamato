#!/usr/bin/env bash
# Makes the style's wallpaper clip, the anime's first opening ("the WORLD"):
#   make.sh
# The source is a creditless upload at the film's own 24 frames a second
# (5bYiTfhmwBw, fetched with yt-dlp into $SRC, default ~/.cache/yamato/shinigami);
# uploads "at 60 fps" are interpolated and smear every movement.
# One file, from the first picture to the last: the scene plays it through and
# shows it as slides that begin where its shots change (the `from` and `to` of
# meta.toml, seconds into this file; a key frame is put at each). 1080p: the
# upload is 2160p, but measured it holds no more than about 720p (scaled down
# to that and back up it differs by 55 dB PSNR); 1080p keeps all of it, and
# the card scales it to the screen at a quarter less CPU than 1440p.
# The 1440p clip made before 08.12.2026: ~/.cache/yamato/shinigami/opening-1440-20261208.mp4
# The clip is not in the repository; this script makes it again.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
src=${SRC:-${XDG_CACHE_HOME:-$HOME/.cache}/yamato/shinigami}
id=5bYiTfhmwBw
mkdir -p "$src"
[[ -s $src/$id.mkv ]] || yt-dlp --no-warnings -q -f "bv*[height<=2160][fps<=30][vcodec^=vp9]/bv*[height<=2160][fps<=30]" \
    --remux-video mkv -o "$src/%(id)s.%(ext)s" "https://www.youtube.com/watch?v=$id"
# The source's black lead-in and fade-out are left off.
from=1.300 to=80.450
# Where the slides begin, seconds into the source.
cuts=(5.839 12.304 26.151 32.950 40.332 49.717 56.766 67.526 76.490)
keys=$(for c in "${cuts[@]}"; do awk -v c="$c" -v f="$from" 'BEGIN { printf "%.3f,", c - f }'; done)
# Four reference frames: the decoder keeps that many whole pictures, and
# x264's "animation" would ask for ten.
ffmpeg -v error -y -ss "$from" -to "$to" -i "$src/$id.mkv" -an \
    -vf "scale=1920:1080:flags=lanczos,setpts=PTS-STARTPTS" \
    -c:v libx264 -preset slow -tune animation -refs 4 -crf 19 -pix_fmt yuv420p -g 48 \
    -force_key_frames "${keys%,}" -movflags +faststart "$here/opening.mp4"
echo "opening.mp4 $(ffprobe -v error -show_entries format=duration,size -of csv=p=0 "$here/opening.mp4")"
echo "slides begin at: 0 ${keys//,/ }"
