#!/usr/bin/env bash
# Toggle a recording of the selected area or the focused output. The recorder
# owns its file until it handles SIGINT, including when the shell restarts.
set -euo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }
umask 077

usage() {
    echo 'yamato-record {region|full} [none|system|mic|both] | stop | status' >&2
    exit 2
}

mode=${1:-}
case $mode in
    region) sound=${2-none} ;;
    full) sound=${2-both} ;;
    region-sound) mode=region; sound=both; [[ $# == 1 ]] || usage ;;
    stop|status) sound=none; [[ $# == 1 ]] || usage ;;
    *) usage ;;
esac
(( $# <= 2 )) || usage
case $sound in none|system|mic|both) ;; *) usage ;; esac

run=${XDG_RUNTIME_DIR:-$HOME/.cache/yamato}
pidfile=$run/yamato-record.pid
selector=$run/yamato-record.select
log=$run/yamato-record.log

notify() {
    notify-send -a Yamato -i "$1" "$(L "Screen recording" "Запись экрана")" "$2" 2>/dev/null || :
}

fail() {
    notify dialog-error "$1"
    echo "$1" >&2
    exit 1
}

bar() {
    "$HOME/.local/bin/yamato-msg" recording "$1" >/dev/null 2>&1 || :
}

# A stale PID alone is not enough to signal a process. Older recordings have
# just the first two lines. Require their exact output argument as well.
active() {
    [[ -f $pidfile ]] || return 1
    {
        read -r pid && IFS= read -r file || return 1
        read -r birth || birth=
        read -r expected || expected=none
    } < "$pidfile"
    [[ $pid =~ ^[1-9][0-9]*$ && -n $file && -e /proc/$pid/exe ]] || return 1
    case $(readlink "/proc/$pid/exe") in */gpu-screen-recorder|*/wf-recorder) ;; *) return 1 ;; esac
    [[ -z $birth || $(awk '{print $22}' "/proc/$pid/stat" 2>/dev/null) == "$birth" ]] &&
        grep -Fzxq -- "$file" "/proc/$pid/cmdline" 2>/dev/null
}

if [[ $mode == status ]]; then
    if active; then echo active; else echo idle; fi
    exit 0
fi

mkdir -p "$run"
exec 9>"$run/yamato-record.lock"
flock -w 2 9 || exit 0

# Release the lock while slurp waits. A second shortcut cancels that very
# selection, without killing an unrelated screenshot or starting a second job.
if [[ -f $selector ]]; then
    read -r pick token < "$selector" || :
    rm -f -- "$selector"
    if [[ $pick =~ ^[1-9][0-9]*$ && $(readlink "/proc/$pick/exe") == */slurp &&
        $(awk '{print $22}' "/proc/$pick/stat" 2>/dev/null) == "$token" ]]; then
        kill -TERM "$pick" 2>/dev/null || :
        exit 0
    fi
fi

if active; then
    kill -INT "$pid" 2>/dev/null || :
    for _ in {1..120}; do
        [[ -e /proc/$pid/exe ]] || break
        sleep .1
    done
    if active; then fail "$(L "Could not stop the recording. Details in $log" "Не удалось остановить запись. Подробности в $log")"; fi
    rm -f -- "$pidfile"
    bar stop
    [[ -s $file ]] || fail "$(L "The recording is empty. Details in $log" "Запись пуста. Подробности в $log")"
    if command -v ffprobe >/dev/null; then
        streams=$(ffprobe -v error -show_entries stream=codec_type -of csv=p=0 "$file" 2>>"$log") || streams=
        [[ $streams == *video* ]] || fail "$(L "Could not read the video. The file is kept at $file" "Не удалось прочитать видео. Файл оставлен в $file")"
        if [[ $expected != none && $streams != *audio* ]]; then
            notify dialog-warning "$(L "Video saved without sound: $file" "Видео сохранено без звука: $file")"
            exit 1
        fi
    fi
    # Repack the index without re-encoding. Keep the original on any failure.
    if [[ $file == *.mp4 ]] && command -v ffmpeg >/dev/null; then
        tmp=$(mktemp --tmpdir="${file%/*}" --suffix=.mp4 .yamato-XXXXXXXX)
        if ffmpeg -nostdin -v error -y -i "$file" -map 0 -c copy -movflags +faststart "$tmp" 2>>"$log"; then
            mv -f -- "$tmp" "$file"
        else
            rm -f -- "$tmp"
        fi
    fi
    notify media-record "$(L "Saved: $file" "Сохранено: $file")"
    exit 0
fi
if [[ -e $pidfile ]]; then
    rm -f -- "$pidfile"
    bar stop
    notify dialog-warning "$(L "The previous recording was interrupted. Details in $log" "Предыдущая запись прервалась. Подробности в $log")"
    exit 1
fi
if [[ $mode == stop ]]; then bar stop; exit 0; fi

if [[ $mode == region ]]; then
    command -v slurp >/dev/null || fail "$(L "slurp not found" "Не найден slurp")"
    tmp=$(mktemp "$run/yamato-area.XXXXXXXX")
    trap 'rm -f -- "$tmp"' EXIT
    slurp -f '%w %h %x %y' >"$tmp" 9>&- &
    pick=$!
    token=$(awk '{print $22}' "/proc/$pick/stat" 2>/dev/null || :)
    printf '%s %s\n' "$pick" "$token" > "$selector"
    flock -u 9
    rc=0; wait "$pick" || rc=$?
    flock -w 2 9 || exit 0
    [[ -f $selector && $(<"$selector") == "$pick $token" ]] || exit 0
    rm -f -- "$selector"
    (( rc == 0 )) || exit 0
    geometry=$(<"$tmp")
    rm -f -- "$tmp"; trap - EXIT
    [[ $geometry =~ ^[0-9]+\ [0-9]+\ -?[0-9]+\ -?[0-9]+$ ]] || fail "$(L "Invalid region" "Некорректная область")"
    read -r w h x y <<< "$geometry"
    # H.264 4:2:0 requires even sides, always round inward.
    w=$((w - w % 2)); h=$((h - h % 2))
    (( w >= 2 && h >= 2 )) || fail "$(L "The region is too small" "Слишком маленькая область")"
    target="$(L "Region $w×$h" "Область $w×$h")"
else
    if [[ -n ${NIRI_SOCKET:-} ]]; then
        output=$(niri msg --json focused-output | jq -er '.name // empty') || output=
    else
        output=$(hyprctl -j monitors | jq -er 'first(.[] | select(.focused) | .name)') || output=
    fi
    [[ -n $output ]] || fail "$(L "No active monitor found" "Не найден активный монитор")"
    target="$(L "Full screen $output" "Весь экран $output")"
fi

base=$(xdg-user-dir VIDEOS 2>/dev/null || :)
dir=${base:-$HOME/Videos}/Recordings
mkdir -p "$dir" || fail "$(L "Could not open $dir" "Не удалось открыть $dir")"
file=$dir/recording_$(date +%Y-%m-%d_%H-%M-%S_%3N)
if [[ $mode == region ]]; then file+=.mp4; else file+=.mkv; fi
[[ ! -e $file ]] || fail "$(L "File already exists: $file" "Файл уже существует: $file")"

case $sound in
    none)   title="$(L "no sound" "без звука")" ;;
    system) title="$(L "system sound" "системный звук")"; source=default_output ;;
    mic)    title="$(L "microphone" "микрофон")"; source=default_input ;;
    both)   title="$(L "system sound and microphone" "звук системы и микрофон")"; source='default_output|default_input' ;;
esac
if [[ $sound == mic || $sound == both ]]; then
    mic=$(pactl get-default-source 2>/dev/null || :)
    [[ -n $mic && $mic != *.monitor ]] || fail "$(L "No microphone. Choose an input device or record without the microphone." \
        "Нет микрофона. Выберите устройство ввода или запись без микрофона.")"
fi

# wf-recorder accepts one audio device. For mixed sound, a temporary private
# monitor combines the two streams without touching the default device.
modules=()
cleanup_mix() {
    (( ${#modules[@]} )) || return 0
    # Do not unload a recycled module id after a PulseAudio server restart.
    local id owned
    owned=$(pactl list short modules 2>/dev/null | grep -F "$mix" | cut -f1) || return 0
    for id in "${modules[@]}"; do
        if grep -Fxq -- "$id" <<< "$owned"; then pactl unload-module "$id" >/dev/null 2>&1 || :; fi
    done
}

if command -v gpu-screen-recorder >/dev/null && [[ ${YAMATO_TEST:-0} != 1 ]]; then
    recorder=gpu-screen-recorder
    if [[ $mode == region ]]; then
        args=(-w region -region "${w}x${h}+${x}+${y}" -k h264)
    else
        args=(-w "$output" -k hevc)
    fi
    args+=(-f 60 -fm vfr -bm qp -q very_high -tune quality -keyint 2 -exclude-metadata yes)
    [[ $sound == none ]] || args+=(-a "$source" -ac aac -ab 192)
    args+=(-o "$file")
else
    recorder=wf-recorder
    command -v "$recorder" >/dev/null || fail "$(L "No recorder found" "Не найден рекордер")"
    if [[ $mode == region ]]; then args=(-g "$x,$y ${w}x${h}"); else args=(-o "$output"); fi
    # A still desktop may never send a damage event. Recording it must still
    # produce frames for the full duration, including over a narration.
    args+=(-D -c libx264 -p preset=veryfast -p crf=19 -x yuv420p -r 60 -B 60)
    if [[ $sound != none ]]; then
        if [[ $sound != mic ]]; then
            sink=$(pactl get-default-sink 2>/dev/null || :)
            [[ -n $sink ]] || fail "$(L "No audio output device" "Нет устройства вывода звука")"
        fi
        case $sound in
            mic) device=$mic ;;
            system) device=$sink.monitor ;;
            both)
                trap cleanup_mix EXIT
                mix=yamato_record_$$
                id=$(pactl load-module module-null-sink "sink_name=$mix" rate=48000 channels=2) || fail "$(L "Could not create the mixer" "Не удалось создать микшер")"
                modules+=("$id")
                for input in "$sink.monitor" "$mic"; do
                    id=$(pactl load-module module-loopback "source=$input" "sink=$mix" latency_msec=20 \
                        source_dont_move=true sink_dont_move=true) || fail "$(L "Could not connect the sound" "Не удалось подключить звук")"
                    modules=("$id" "${modules[@]}")
                done
                device=$mix.monitor
                ;;
        esac
        args+=("--audio=$device" -C aac -P b=192000 -R 48000)
    fi
    args+=(-f "$file")
fi

# A tiny supervisor makes sure the virtual mix dies with the recorder, even
# if the encoder fails or Yamato restarts. Publish the PID atomically.
capture() {
    trap cleanup_mix EXIT
    env --default-signal=INT "$recorder" "${args[@]}" 9>&- &
    pid=$!
    birth=$(awk '{print $22}' "/proc/$pid/stat")
    printf '%s\n%s\n%s\n%s\n' "$pid" "$file" "$birth" "$sound" >"$pidfile.tmp"
    mv -f -- "$pidfile.tmp" "$pidfile"
    exec 9>&-
    wait "$pid" || :
    cleanup_mix; trap - EXIT
    # A normal stop owns the lock and will handle saving and notification.
    exec 9>"$run/yamato-record.lock"
    if flock -n 9 && [[ -f $pidfile && $(head -n1 "$pidfile") == "$pid" ]]; then
        rm -f -- "$pidfile"
        bar stop
        notify dialog-warning "$(L "The recording was interrupted. Details in $log" "Запись прервалась. Подробности в $log")"
    fi
}
capture </dev/null >"$log" 2>&1 &
trap - EXIT

# Keep the controller lock through startup. A rapid second press waits for
# the encoder to accept SIGINT, instead of leaving an empty or orphaned file.
sleep .4
if ! active; then
    rm -f -- "$pidfile"
    fail "$(L "$recorder did not start. Details in $log" "$recorder не запустился. Подробности в $log")"
fi
bar start
exec 9>&-
notify media-record "$target · $title"
