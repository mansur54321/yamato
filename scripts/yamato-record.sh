#!/usr/bin/env bash
# Screen recording with gpu-screen-recorder (NVENC, like the Hyprland record.sh),
# or wf-recorder where gpu-screen-recorder is not installed (the laptop); a toggle: the first call starts, the next call (with either argument) stops and
# saves to ~/Videos/Recordings. `region` records a slurp area without sound,
# `region-sound` the same with sound, both as an MP4 any messenger takes;
# `full` the focused output as MKV; with sound means the default output and
# input mixed in.
set -euo pipefail

case ${1:-} in
region | region-sound | full) ;;
*)
    echo "usage: yamato-record region|region-sound|full" >&2
    exit 2
    ;;
esac

run=${XDG_RUNTIME_DIR:-/tmp}
pidfile=$run/yamato-record.pid
log=$run/yamato-record.log

# One call at a time, or two starts (one of them waiting in slurp) both launch
# a recorder and the pidfile names only the last.
exec 9>"$run/yamato-record.lock"
flock -n 9 || exit 0

# The pidfile holds the recorder's pid and the file it writes.
if [[ -e $pidfile ]]; then
    { read -r pid; read -r file; } <"$pidfile" || true
    rm -f "$pidfile"
    # comm is cut to 15 characters.
    comm=$(cat "/proc/${pid:-x}/comm" 2>/dev/null || true)
    if [[ ${pid:-} =~ ^[0-9]+$ && ($comm == gpu-screen-reco || $comm == wf-recorder) ]]; then
        kill -INT "$pid"
        # Both recorders finish the file after SIGINT.
        for _ in {1..100}; do
            [[ -e /proc/$pid ]] || break
            sleep 0.1
        done
        if [[ -e /proc/$pid ]]; then
            # Still ours: the next press tries to stop it again instead of starting another.
            printf '%s\n%s\n' "$pid" "${file:-}" >"$pidfile"
            notify-send -a yamato -i dialog-error "Запись" "Запись не остановилась, подробности в $log"
            exit 1
        fi
        "$HOME/.local/bin/yamato-msg" recording stop >/dev/null 2>&1 || true
        # The index goes to the front of an MP4, so that it plays while it loads.
        if [[ ${file:-} == *.mp4 && -s $file ]] && command -v ffmpeg >/dev/null; then
            if ffmpeg -v error -y -i "$file" -c copy -movflags +faststart "${file%.mp4}.part.mp4" 2>>"$log"; then
                mv -f "${file%.mp4}.part.mp4" "$file"
            else
                rm -f "${file%.mp4}.part.mp4"
            fi
        fi
        notify-send -a yamato -i media-record "Запись" "Сохранено: ${file:-}"
    else
        "$HOME/.local/bin/yamato-msg" recording stop >/dev/null 2>&1 || true
        notify-send -a yamato -i dialog-warning "Запись" "Запись уже остановилась сама, подробности в $log"
    fi
    exit 0
fi

dir=$(xdg-user-dir VIDEOS)/Recordings
file=$dir/recording_$(date +%Y-%m-%d_%H-%M-%S)
if [[ $1 == region* ]]; then
    # A region is recorded to be sent on: H.264 (and AAC) in MP4 plays in every
    # messenger as it is. 4:2:0 wants even sides.
    pidof -q slurp && exit 0
    read -r w h x y < <(slurp -f '%w %h %x %y') || exit 0
    w=$((w - w % 2)) h=$((h - h % 2))
    ((w > 0 && h > 0)) || exit 0
    file+=.mp4
else
    # The whole screen is kept: HEVC in MKV, which survives a crash.
    file+=.mkv
    if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
        output=$(hyprctl -j monitors | jq -r '.[] | select(.focused) | .name')
    else
        output=$(niri msg --json focused-output | jq -r '.name')
    fi
fi
if command -v gpu-screen-recorder >/dev/null; then
    recorder=gpu-screen-recorder
    if [[ $1 == region* ]]; then
        args=(-w "${w}x${h}+${x}+${y}" -k h264 -q high)
        [[ $1 == region-sound ]] && args+=(-a 'default_output|default_input' -ac aac)
    else
        args=(-w "$output" -a 'default_output|default_input' -k hevc -q very_high)
    fi
    args+=(-f 60 -o "$file")
else
    recorder=wf-recorder
    if [[ $1 == region* ]]; then
        args=(-g "$x,$y ${w}x${h}" -c libx264 -x yuv420p)
        [[ $1 == region-sound ]] && args+=(--audio -C aac)
    else
        args=(-o "$output" --audio)
    fi
    args+=(-f "$file")
fi

mkdir -p "$dir"
# The recorder must not inherit the lock, or no later call could stop it.
"$recorder" "${args[@]}" </dev/null >/dev/null 2>"$log" 9>&- &
pid=$!
printf '%s\n%s\n' "$pid" "$file" >"$pidfile"
sleep 0.5
if [[ ! -e /proc/$pid ]]; then
    rm -f "$pidfile"
    notify-send -a yamato -i dialog-error "Запись" "$recorder не запустился, подробности в $log"
    exit 1
fi
# A stop press must not wait for the notification below.
exec 9>&-
"$HOME/.local/bin/yamato-msg" recording start >/dev/null 2>&1 || true
notify-send -a yamato -i media-record "Запись" "Идёт запись, повторное нажатие остановит"
