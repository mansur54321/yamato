#!/usr/bin/env bash
# What the lock screens show besides the clock; styles/lock-extras.conf calls it
# from hyprlock labels, yamato-lock starts `cava-run` for the time of the lock.
#
#   yamato-lock-info caps            "Caps Lock" while it is on, else nothing
#   yamato-lock-info track           "artist — title" of the player, Pango-escaped
#   yamato-lock-info glyph prev|toggle|next   the button's icon name, or nothing without a player
#   yamato-lock-info prev|toggle|next         the button's action
#   yamato-lock-info cava            the latest spectrum frame
#   yamato-lock-info cava-run        keeps that frame fresh until killed
#   yamato-lock-info type [FILE]     a typewriter line: types a note, holds, erases it
#                                    (the notes of FILE, one a line, when given)
#   yamato-lock-info frames DIR [MS] a picture of characters that moves: the *.txt of
#                                    DIR in turn, MS each (yamato scene-frames makes them)
set -u
LC_ALL=C.UTF-8

frame=${XDG_RUNTIME_DIR:-/tmp}/yamato-lock-cava

# The player that is playing, else the first one.
player() {
    local name status first=
    while read -r name status; do
        [[ -n $name ]] || continue
        [[ $status == Playing ]] && { echo "$name"; return; }
        [[ -z $first ]] && first=$name
    done < <(playerctl -a status --format '{{playerName}} {{status}}' 2>/dev/null)
    [[ -n $first ]] && echo "$first"
}

# hyprlock reads a label as Pango markup. (`\&`: a bare & in the replacement is
# the match itself since bash 5.2.)
escape() {
    local s=$1
    s=${s//&/\&amp;}
    s=${s//</\&lt;}
    echo "${s//>/\&gt;}"
}

# hyprlock draws a label of no width (empty, a space, a word joiner) as a black
# line one pixel wide; a dot that is all but transparent has a width.
show() {
    printf '%s' "${1:-<span alpha=\"1\">.</span>}"
}

case ${1:-} in
caps)
    text=
    for led in /sys/class/leds/*::capslock/brightness; do
        [[ -r $led ]] && read -r on < "$led" && [[ $on != 0 ]] && text="Caps Lock"
    done
    show "$text"
    ;;
track)
    text=
    p=$(player)
    [[ -n $p ]] && text=$(playerctl -p "$p" metadata --format '{{artist}} — {{title}}' 2>/dev/null)
    text=${text#" — "}
    text=${text%" — "}
    ((${#text} > 64)) && text=${text:0:63}…
    show "$(escape "$text")"
    ;;
glyph)
    text=
    p=$(player)
    if [[ -n $p ]]; then
        case ${2:-} in
        prev) text=skip_previous ;;
        next) text=skip_next ;;
        toggle) [[ $(playerctl -p "$p" status 2>/dev/null) == Playing ]] && text=pause || text=play_arrow ;;
        esac
    fi
    show "$text"
    ;;
prev | next | toggle)
    p=$(player) || exit 0
    [[ -n $p ]] || exit 0
    case $1 in
    prev) playerctl -p "$p" previous ;;
    next) playerctl -p "$p" next ;;
    toggle) playerctl -p "$p" play-pause ;;
    esac
    ;;
cava)
    # The writer truncates and writes; an empty read met it in between.
    { IFS= read -r line < "$frame" && [[ -n $line ]]; } 2>/dev/null || IFS= read -r line < "$frame" 2>/dev/null || line=
    show "${line// /}"
    ;;
cava-run)
    command -v cava >/dev/null || exit 0
    config=$(mktemp --suffix=.cava)
    fifo=$(mktemp -u "${XDG_RUNTIME_DIR:-/tmp}/yamato-lock-cava.XXXXXX.fifo")
    mkfifo "$fifo"
    cava_pid=
    trap '[[ -n $cava_pid ]] && kill "$cava_pid" 2>/dev/null || true; rm -f "$config" "$fifo" "$frame" "$frame.tmp.$$"' EXIT
    cat > "$config" <<'EOF'
[general]
framerate = 15
bars = 36
[input]
method = pulse
[output]
method = raw
raw_target = /dev/stdout
data_format = ascii
ascii_max_range = 7
EOF
    bars=(▁ ▂ ▃ ▄ ▅ ▆ ▇ █)
    cava -p "$config" > "$fifo" 2>/dev/null &
    cava_pid=$!
    # Runs for as long as a lock is up, not as long as whoever started it: a
    # yamato-lock killed with the lock still up keeps its spectrum, and one killed
    # outright leaves nothing running once the lock is gone. The lock gets a few
    # seconds to appear first; once seen, its end is the end.
    exec 3< "$fifo"
    started=$SECONDS
    checked=-1
    seen=
    while :; do
        if ((SECONDS != checked)); then
            checked=$SECONDS
            if pgrep -u "$UID" -x hyprlock >/dev/null; then
                seen=1
            elif [[ -n $seen ]] || ((SECONDS - started > 5)); then
                break
            fi
            kill -0 "$cava_pid" 2>/dev/null || break
        fi
        IFS= read -r -t 1 -u 3 line
        rc=$?
        ((rc > 128)) && continue
        ((rc == 0)) || break
        line=${line//;/}
        # Silence draws nothing; one space keeps the file from reading as "not yet".
        if [[ $line =~ ^0*$ ]]; then
            line=' '
        else
            for i in 0 1 2 3 4 5 6 7; do line=${line//$i/${bars[i]}}; done
        fi
        printf '%s\n' "$line" > "$frame.tmp.$$" && mv -f "$frame.tmp.$$" "$frame"
    done
    ;;
type)
    # Lines in the mood of Serial Experiments Lain.
    notes=(
        "present day. present time."
        "все соединены."
        "неважно, где ты. сеть помнит."
        "по ту сторону экрана тоже кто-то есть"
        "кого не помнят, того не было"
        "тело всего лишь интерфейс"
        "сигнал идёт дальше. ты можешь отдохнуть"
        "память можно переписать. пароль тоже"
        "я здесь. я всегда была здесь"
        "close the world. open the next."
        "ты не одна. это только помехи"
        "провода гудят. значит, кто-то не спит"
    )
    # A style's own lines instead; `#` starts a comment.
    if [[ -r ${2:-} ]]; then
        mapfile -t own < <(grep -v '^[[:space:]]*\(#\|$\)' "$2")
        ((${#own[@]})) && notes=("${own[@]}")
    fi
    t=${EPOCHREALTIME/[.,]/}
    ms=$((t / 1000))
    TYPE=150 HOLD=7000 ERASE=35 GAP=900
    total=0
    for n in "${notes[@]}"; do ((total += ${#n} * (TYPE + ERASE) + HOLD + GAP)); done
    p=$((ms % total))
    for n in "${notes[@]}"; do
        len=${#n}
        d=$((len * (TYPE + ERASE) + HOLD + GAP))
        ((p < d)) && break
        ((p -= d))
    done
    cur='_'
    (((ms / 530) % 2)) && cur=' '
    if ((p < len * TYPE)); then
        k=$((p / TYPE)) cur='_'
    elif ((p < len * TYPE + HOLD)); then
        k=$len
    elif ((p < len * (TYPE + ERASE) + HOLD)); then
        k=$((len - (p - len * TYPE - HOLD) / ERASE)) cur='_'
    else
        k=0
    fi
    # Centred as it grows, like everything on these locks. Word joiners at both
    # ends: hyprlock trims plain spaces, and the blinking cursor is one.
    printf '\342\201\240%s%s\342\201\240' "${n:0:k}" "$cur"
    ;;
frames)
    # A picture of characters that moves: the files of DIR in turn, MS each.
    files=("${2:?}"/*.txt)
    [[ -r ${files[0]} ]] || exit 0
    t=${EPOCHREALTIME/[.,]/}
    cat "${files[$((t / 1000 / ${3:-120} % ${#files[@]}))]}"
    ;;
*)
    sed -n '2,14p' "$0" >&2
    exit 2
    ;;
esac
