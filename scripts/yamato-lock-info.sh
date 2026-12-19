#!/usr/bin/env bash
# What the lock screens show besides the clock; styles/lock-extras.conf and
# styles/lock-glass.conf call it from hyprlock labels, and yamato-lock runs
# `cava-run` while the lock is up.
#
#   yamato-lock-info caps                 "Caps Lock" while it is on, else nothing
#   yamato-lock-info track                "artist — title" of the player, Pango-escaped
#   yamato-lock-info glyph prev|toggle|next  the button's icon name, or nothing without a player
#   yamato-lock-info prev|toggle|next     the button's action
#   yamato-lock-info cava                 the latest spectrum frame
#   yamato-lock-info cava-run             keeps spectrum + playing flag fresh while locked
#   yamato-lock-info type [FILE]          a typewriter line: types a note, holds, erases it
#   yamato-lock-info sky [STYLE]          top animated ambient sky band (clouds, snow, stars, birds, embers…)
#   yamato-lock-info companion [STYLE]    living companion near the password field (cat, owl, chibi, rank, signal)
#   yamato-lock-info status               compact weather + battery + mood line (zero network calls)
#   yamato-lock-info next-up              upcoming agenda interval
#   yamato-lock-info wave                 live spectrum wave from yamato-msg
#   yamato-lock-info frames DIR [MS]      ASCII animation frames from DIR/*.txt
set -u
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }
LC_ALL=C.UTF-8

frame=${XDG_RUNTIME_DIR:-/tmp}/yamato-lock-cava
playing_flag=${XDG_RUNTIME_DIR:-/tmp}/yamato-lock-playing

# The player that is playing, else the first one.
player() {
    local name status first=
    while read -r name status; do
        [[ -n $name ]] || continue
        [[ $status == Playing ]] && { echo "$name"; return; }
        [[ -z $first ]] && first=$name
    done < <(playerctl -a status --format '{{playerInstance}} {{status}}' 2>/dev/null)
    [[ -n $first ]] && echo "$first"
}

is_playing() {
    local val=0
    [[ -r $playing_flag ]] && IFS= read -r val < "$playing_flag" 2>/dev/null
    [[ $val == 1 ]]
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
next-up)
    # Only the interval, even when the current event has a private title.
    text=$(yamato-msg day next 2>/dev/null) || text=
    show "$(escape "$text")"
    ;;
wave)
    text=$(yamato-msg media spectrum 2>/dev/null) || text=
    show "$text"
    ;;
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
    # The writer renames a complete frame. It may not have started yet.
    IFS= read -r line 2>/dev/null < "$frame" || line=
    show "${line// /}"
    ;;
cava-run)
    # Keep playing-status flag updated even without cava; run cava when present.
    config=
    fifo=
    cava_pid=
    trap '[[ -n $cava_pid ]] && kill "$cava_pid" 2>/dev/null || true; rm -f "$config" "$fifo" "$frame" "$frame.tmp.$$" "$playing_flag"' EXIT
    update_playing() {
        local st=0
        if command -v playerctl >/dev/null && playerctl -a status 2>/dev/null | grep -qx 'Playing'; then
            st=1
        fi
        printf '%s\n' "$st" > "$playing_flag"
    }
    update_playing
    if ! command -v cava >/dev/null; then
        started=$SECONDS
        seen=
        while sleep 1; do
            if pgrep -u "$UID" -x hyprlock >/dev/null; then
                seen=1
            elif [[ -n $seen ]] || ((SECONDS - started > 5)); then
                break
            fi
            update_playing
        done
        exit 0
    fi
    config=$(mktemp --suffix=.cava)
    fifo=$(mktemp -u "${XDG_RUNTIME_DIR:-/tmp}/yamato-lock-cava.XXXXXX.fifo")
    mkfifo "$fifo"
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
    exec 3< "$fifo"
    started=$SECONDS
    checked=-1
    seen=
    previous=
    while :; do
        if ((SECONDS != checked)); then
            checked=$SECONDS
            if pgrep -u "$UID" -x hyprlock >/dev/null; then
                seen=1
            elif [[ -n $seen ]] || ((SECONDS - started > 5)); then
                break
            fi
            kill -0 "$cava_pid" 2>/dev/null || break
            ((checked % 2 == 0)) && update_playing
        fi
        IFS= read -r -t 1 -u 3 line
        rc=$?
        ((rc > 128)) && continue
        ((rc == 0)) || break
        line=${line//;/}
        if [[ $line =~ ^0*$ ]]; then
            line=' '
        else
            for i in 0 1 2 3 4 5 6 7; do line=${line//$i/${bars[i]}}; done
        fi
        [[ $line == "$previous" ]] && continue
        printf '%s\n' "$line" > "$frame.tmp.$$" && mv -f "$frame.tmp.$$" "$frame" && previous=$line
    done
    ;;
type)
    notes=(
        "present day. present time."
        "$(L "everyone is connected." "все соединены.")"
        "close the world. open the next."
    )
    file=${2:-}
    if [[ ! -r $file ]]; then
        cur_style=$(cat "${XDG_STATE_HOME:-$HOME/.local/state}/yamato/style" 2>/dev/null) || cur_style=
        styles_dir=${XDG_CONFIG_HOME:-$HOME/.config}/yamato/styles
        if [[ -n $cur_style && -r $styles_dir/$cur_style/notes.txt ]]; then
            file=$styles_dir/$cur_style/notes.txt
        elif [[ -n $cur_style && -r $styles_dir/$cur_style/rules.txt ]]; then
            file=$styles_dir/$cur_style/rules.txt
        fi
    fi
    # notes.ru.txt beside notes.txt holds the same lines in the interface language.
    [[ -n ${YAMATO_LANG:-} && -r ${file%.txt}.$YAMATO_LANG.txt ]] && file=${file%.txt}.$YAMATO_LANG.txt
    if [[ -r $file ]]; then
        mapfile -t own < <(grep -v '^[[:space:]]*\(#\|$\)' "$file")
        ((${#own[@]})) && notes=("${own[@]}")
    fi
    t=${EPOCHREALTIME/[.,]/}
    ms=$((t / 1000))
    TYPE=135 HOLD=6500 ERASE=32 GAP=850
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
    printf '\342\201\240%s%s\342\201\240' "$(escape "${n:0:k}")" "$cur"
    ;;
sky)
    # Animated ambient sky canvas tailored to each yamato style.
    style=${2:-kami}
    t=${EPOCHREALTIME/[.,]/}
    ms=$((t / 1000))
    printf -v h '%(%H)T' $((ms / 1000))
    h=$((10#$h))
    night=0; ((h >= 20 || h < 6)) && night=1

    W=84 R=5
    rows=()
    for ((r = 0; r < R; r++)); do printf -v rows[r] '%*s' $W ''; done
    put() {
        local r=$1 c=$2 s=$3 i
        ((r >= 0 && r < R)) || return
        for ((i = 0; i < ${#s}; i++)); do
            ((c + i >= 0 && c + i < W)) || continue
            [[ ${s:i:1} == ' ' ]] && continue
            rows[r]=${rows[r]:0:c+i}${s:i:1}${rows[r]:c+i+1}
        done
    }

    case $style in
    fuyu | yuki)
        # Drifting snowflakes across 5 rows with gentle wind sway + moon/star.
        put 0 $((W - 8)) "$( ((night)) && echo '☾' || echo '✦' )"
        flakes=('*' '·' '❄' '.' '✧' '*' '·' '.' '*' '✧' '·' '❄')
        xs=(4 11 19 26 33 41 49 56 63 70 76 81)
        for idx in "${!flakes[@]}"; do
            row=$(( (ms / (700 + idx * 55) + idx * 2) % R ))
            sway=$(( ((ms / 900 + idx) % 3) - 1 ))
            put "$row" $((xs[idx] + sway)) "${flakes[idx]}"
        done
        # Occasional passing gust / winter owl wingbeat.
        p=$((ms % 43000))
        if ((p < 22000)); then
            x=$((p * (W + 10) / 22000 - 5))
            (( (ms / 320) % 2 )) && wing='\v/' || wing='_v_'
            put 1 "$x" "$wing"
        fi
        ;;
    miku)
        # Twinkling constellation + floating musical notes + shooting star.
        stars=(6 16 27 38 48 59 69 78)
        for idx in "${!stars[@]}"; do
            phase=$(( (ms / (650 + idx * 90) + idx) % 4 ))
            ch='·'
            ((phase == 1)) && ch='✧'
            ((phase == 2)) && ch='✦'
            put $((idx % 3)) "${stars[idx]}" "$ch"
        done
        # Floating music notes (more lively when music is playing).
        if is_playing; then
            n1=$(( (ms / 240) % (W - 6) + 2 ))
            n2=$(( (W - 6) - ((ms / 310) % (W - 6)) + 2 ))
            put $(( 2 + (ms / 400) % 2 )) "$n1" '♪'
            put $(( 3 + (ms / 520) % 2 )) "$n2" '♫'
        else
            n1=$(( (ms / 600) % (W - 6) + 2 ))
            put $(( 2 + (ms / 900) % 2 )) "$n1" '♪'
        fi
        p=$((ms % 29000))
        if ((p < 1300)); then
            x=$((8 + p * 64 / 1300)) y=$((1 + p * 2 / 1300))
            put "$y" $((x - 4)) "───✧*"
        fi
        ;;
    dmc)
        # Rising crimson sparks & ash embers + periodic blade glint.
        xs=(7 15 24 31 40 49 57 66 74 80)
        glyphs=('·' "'" '*' '✦' '·' "'" '*' '·' '✦' "'")
        for idx in "${!xs[@]}"; do
            row=$(( R - 1 - ((ms / (420 + idx * 45) + idx) % R) ))
            drift=$(( ((ms / 500 + idx) % 3) - 1 ))
            put "$row" $((xs[idx] + drift)) "${glyphs[idx]}"
        done
        p=$((ms % 23000))
        if ((p < 900)); then
            x=$((12 + p * 56 / 900))
            put 2 "$x" "──╱──"
        fi
        ;;
    nagi)
        # Calm lantern fireflies + crescent moon + drifting petal.
        put 0 10 "☾"
        xs=(18 29 41 53 64 73)
        for idx in "${!xs[@]}"; do
            phase=$(( (ms / (800 + idx * 110) + idx) % 4 ))
            row=$(( 1 + (idx + phase) % 3 ))
            ch='·'
            ((phase == 2)) && ch='✧'
            ((phase == 3)) && ch='◦'
            put "$row" $((xs[idx] + (phase % 2))) "$ch"
        done
        p=$((ms % 36000))
        if ((p < 20000)); then
            x=$((p * (W - 4) / 20000))
            y=$(( (p / 4000) % R ))
            put "$y" "$x" "❀"
        fi
        ;;
    ii)
        # Starfield + passing night train silhouette across the horizon.
        for idx in 5 18 33 47 62 75; do
            (( (ms / 900 + idx) % 3 == 0 )) && put $((idx % 2)) "$idx" "✦" || put $((idx % 2)) "$idx" "·"
        done
        p=$((ms % 32000))
        if ((p < 18000)); then
            x=$((p * (W + 22) / 18000 - 20))
            put 3 "$x" "[===][===][===]>"
            (( (ms / 350) % 2 )) && put 2 $((x + 15)) "o" || put 2 $((x + 14)) "°"
        fi
        ;;
    shinigami)
        # Circling crows + falling feather + moon.
        put 0 $((W - 10)) "☾"
        p=$((ms % 38000))
        if ((p < 24000)); then
            x=$((p * (W + 14) / 24000 - 6))
            (( (ms / 240) % 2 )) && c1='/^v^\' || c1='\^v^/'
            (( (ms / 240 + 1) % 2 )) && c2='/^v^\' || c2='\^v^/'
            put 1 "$x" "$c1"
            put 2 $((x - 9)) "$c2"
        fi
        fy=$(( (ms / 1100) % R ))
        fx=$(( 24 + ((ms / 800) % 5) * 2 ))
        put "$fy" "$fx" "~"
        ;;
    akane)
        # Dusk cloud + V-formation sunset birds + first evening star.
        put 0 $((W - 12)) "✦"
        cx=$(( (ms / 2600) % (W + 12) - 12 ))
        put 0 $((cx + 3)) ".--."
        put 1 "$cx" ".-(    )."
        p=$((ms % 42000))
        if ((p < 24000)); then
            x=$((p * (W + 24) / 24000 - 16))
            (( (ms / 280) % 2 )) && b1='\v/' || b1='_v_'
            (( (ms / 280 + 1) % 2 )) && b2='\v/' || b2='_v_'
            put 2 "$x" "$b1"
            put 3 $((x - 5)) "$b2"
            put 4 $((x - 10)) "$b1"
        fi
        ;;
    sumi | kami | yoru | *)
        # Ink/paper sky: drifting cloud, daytime birds / nighttime bats + falling star.
        cx=$(( (ms / 2600) % (W + 12) - 12 ))
        put 0 $((cx + 3)) ".--."
        put 1 "$cx" ".-(    )."
        put 2 "$cx" "(___.__)_)"
        if ((night)); then
            put 0 $((W - 9)) "☾"
            p=$((ms % 37000))
            if ((p < 1400)); then
                x=$((8 + p * 64 / 1400)) y=$((2 + p * 2 / 1400))
                put "$y" $((x - 4)) "--=*"
            fi
            p=$((ms % 48000))
            if ((p < 24000)); then
                x=$((p * (W + 10) / 24000 - 5))
                y=$((3 + (ms / 300) % 2))
                (( (ms / 220) % 2 )) && b='/^v^\' || b='\^v^/'
                put "$y" "$x" "$b"
            fi
        else
            p=$((ms % 52000))
            if ((p < 26000)); then
                x=$((p * (W + 24) / 26000 - 16))
                (( (ms / 280) % 2 )) && b='\v/' || b='_v_'
                (( (ms / 280 + 1) % 2 )) && b2='\v/' || b2='_v_'
                put 2 "$x" "$b"
                put 3 $((x - 5)) "$b2"
                put 4 $((x - 10)) "$b"
            fi
        fi
        ;;
    esac

    out=
    for r in "${rows[@]}"; do out+=$r$'\n'; done
    printf '\342\201\240%s\342\201\240' "$(escape "${out%$'\n'}")"
    ;;
companion)
    # Living animated companion next to the password line; reacts to night,
    # minute turnover (:00), and active music playback.
    style=${2:-kami}
    t=${EPOCHREALTIME/[.,]/}
    ms=$((t / 1000))
    printf -v hm '%(%H %S)T' $((ms / 1000))
    read -r h sec <<< "$hm"
    h=$((10#$h)) sec=$((10#$sec))
    music=0; is_playing && music=1

    W=18
    out=
    add() {
        local vis=${1//&gt;/>}
        vis=${vis//&lt;/<}
        vis=${vis//&amp;/&}
        local pad=$((W - ${#vis}))
        ((pad < 0)) && pad=0
        printf -v sp '%*s' "$pad" ''
        out+=$1$sp$'\n'
    }

    case $style in
    yuki)
        # Little winter owl on a branch.
        if ((h >= 1 && h < 6 && music == 0)); then
            z=$(( (ms / 800) % 3 ))
            zs=("         z" "        Z" "       z")
            add "${zs[z]}"
            add "   ,___,"
            add "   (-,-)"
            add "   /)__)"
            add " ══\"══\"══"
        else
            eyes='o,o'
            ((ms % 5400 < 200)) && eyes='-,-'
            ((ms % 21000 < 2000)) && eyes='^,^'
            ((sec == 0)) && eyes='O,O'
            note=''
            if ((music)); then
                (( (ms / 450) % 2 )) && note=' ♪' || note=' ♫'
            elif ((ms % 43000 > 40500)); then
                note="$(L " hoo~" " угу~")"
            fi
            add "   ,___,$note"
            add "   ($eyes)"
            (( (ms / 600) % 2 && music )) && add "   \\)__)" || add "   /)__)"
            add " ══\"══\"══"
        fi
        ;;
    miku)
        # Stage sparkle companion.
        if ((h >= 1 && h < 6 && music == 0)); then
            z=$(( (ms / 750) % 3 ))
            zs=("  (－.－) z" "  (－.－) Z" "  (－.－) zZ")
            add "${zs[z]}"
            add "   ✦ 39.39 ✦"
        else
            if ((music)); then
                f=$(( (ms / 380) % 4 ))
                faces=(" ♪ (◕‿◕) ♫" " ♫ (◠‿◠) ♪" " ✧ (≧◡≦) ♪" " ♪ (◕‿◕) ✧")
                add "${faces[f]}"
                ((f % 2)) && add "  ▂▄▆█▆▄▂" || add "  ▄▆▂█▂▆▄"
            else
                face="(◕‿◕)"
                ((ms % 5000 < 200)) && face="(－‿－)"
                ((ms % 24000 < 2200)) && face="(◠‿◠)"
                ((sec == 0)) && face="(⊙_⊙)"
                sp=$(( (ms / 650) % 2 ))
                ((sp)) && add " ✦ $face ✧" || add " ✧ $face ✦"
                add "   · 39.39 ·"
            fi
        fi
        ;;
    dmc)
        # Crimson seal & style rank pulse.
        ranks=(D C B A S SS SSS)
        if ((music)); then
            r=${ranks[$(( (ms / 1800) % ${#ranks[@]} ))]}
            (( (ms / 400) % 2 )) && add " ◄═[ 魔 · $r ]═► ♪" || add " ◄─[ 魔 · $r ]─► ♫"
        else
            r=${ranks[$(( (ms / 4500) % ${#ranks[@]} ))]}
            (( (ms / 900) % 2 )) && add " ◄═[ 魔 · $r ]═►" || add " ◄─[ 魔 · $r ]─►"
        fi
        ;;
    ii)
        # Wired signal monitor with heartbeat and occasional glitch.
        if ((ms % 19000 < 450)); then
            add " ░▒▓ WIRED ▓▒░"
            add " [● sync: ok]"
        else
            waves=("──∧──∨──" "─∧──∨───" "───∧──∨─" "──∨──∧──")
            w=${waves[$(( (ms / 400) % 4 ))]}
            (( (ms / 600) % 2 )) && dot='●' || dot='○'
            tag='wired'
            ((music)) && tag='audio ♪'
            add " [$dot $tag]"
            add "  $w"
        fi
        ;;
    *)
        # Living ASCII cat (paperlock-inspired, now also dances to music!).
        if ((h >= 1 && h < 6 && music == 0)); then
            z=$(( (ms / 800) % 4 ))
            zs=("" "       z" "      Z" "     z")
            add "${zs[z]}"
            add "  /\\_/\\"
            add " ( -.- )"
            add " (  u  )"
            add "(_______)"
        else
            eyes='o.o' ears='/\_/\'
            ((ms % 5200 < 170)) && eyes='-.-'
            ((ms % 23000 < 2300)) && eyes='^.^'
            ((sec == 0)) && { eyes='O.O'; ears='|\_/|'; }
            talk=''
            if ((music)); then
                (( (ms / 420) % 2 )) && { talk=' ♪'; eyes='^.^'; } || talk=' ♫'
            elif ((ms % 47000 > 44000)); then
                talk="$(L " purr~" " мрр~")"
            fi
            add "  $ears$talk"
            add " ( $eyes )"
            add "  &gt; ^ &lt;"
            add "(__) (__)"
            f=$(( (ms / 450) % 4 ))
            tails=("      )~" "       )~" "      (~" "       (~")
            add "${tails[f]}"
        fi
        ;;
    esac
    printf '\342\201\240%s\342\201\240' "${out%$'\n'}"
    ;;
status)
    # Compact local-only status pill: weather (from cache) + battery (on laptops).
    parts=()
    wjson=${XDG_CACHE_HOME:-$HOME/.cache}/yamato/weather.json
    if [[ -r $wjson ]] && command -v jq >/dev/null; then
        wline=$(jq -r --arg clear "$(L "clear" "ясно")" --arg cloudy "$(L "cloudy" "облачно")" \
            --arg fog "$(L "fog" "туман")" --arg rain "$(L "rain" "дождь")" \
            --arg snow "$(L "snow" "снег")" --arg storm "$(L "thunderstorm" "гроза")" '
            def desc($c):
                if $c == 0 then $clear
                elif $c <= 3 then $cloudy
                elif $c == 45 or $c == 48 then $fog
                elif ($c >= 51 and $c <= 67) or ($c >= 80 and $c <= 82) then $rain
                elif ($c >= 71 and $c <= 77) or ($c == 85 or $c == 86) then $snow
                elif $c >= 95 then $storm
                else "" end;
            if .temp != null then
                "\(.temp | round)°C" + (desc(.code // -1) | if . != "" then " · " + . else "" end)
            else empty end
        ' "$wjson" 2>/dev/null) || wline=
        [[ -n $wline ]] && parts+=("$wline")
    fi
    for b in /sys/class/power_supply/BAT*; do
        [[ -r $b/capacity ]] || continue
        read -r cap < "$b/capacity"
        read -r st < "$b/status"
        mark=''
        [[ $st == Charging ]] && mark=' +'
        [[ $st == Full ]] && mark=' ='
        parts+=("⚡ ${cap}%${mark}")
        break
    done
    # Time-of-day mood stamp when nothing else is shown, or alongside weather.
    printf -v hr '%(%H)T' -1
    hr=$((10#$hr))
    if ((hr >= 0 && hr < 5)); then
        mood="$(L "late night" "глубокая ночь")"
    elif ((hr < 11)); then
        mood="$(L "morning" "утро")"
    elif ((hr < 17)); then
        mood="$(L "day" "день")"
    elif ((hr < 22)); then
        mood="$(L "evening" "вечер")"
    else
        mood="$(L "night" "ночь")"
    fi
    parts+=("$mood")
    out=$(printf ' · %s' "${parts[@]}")
    out=${out# · }
    show "$(escape "$out")"
    ;;
frames)
    files=("${2:?}"/*.txt)
    [[ -r ${files[0]} ]] || exit 0
    t=${EPOCHREALTIME/[.,]/}
    cat "${files[$((t / 1000 / ${3:-120} % ${#files[@]}))]}"
    ;;
*)
    sed -n '2,18p' "$0" >&2
    exit 2
    ;;
esac
