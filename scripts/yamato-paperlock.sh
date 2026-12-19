#!/usr/bin/env bash
# Paperlock: the moving parts of the paper lock screen of the Kami and Yoru
# styles (styles/lock-paper.conf). hyprlock runs them as label and background
# commands; each call prints one frame.
#
#   yamato-paperlock sky     the sky band: a cloud, birds by day, bats and a falling star by night
#   yamato-paperlock clock   a big typewriter clock, every digit typed with itself
#   yamato-paperlock date    the date line
#   yamato-paperlock cat     the cat on the password line
#   yamato-paperlock sheet   the caption of the sheet in the background
#   yamato-paperlock bg      picks the background sheet and prints its path
set -u
LC_ALL=C.UTF-8

runtime=${XDG_RUNTIME_DIR:-/tmp}
state=$runtime/paperlock-bg

# The interface language, only for the parts that say something.
texts() {
    # shellcheck source=scripts/i18n.sh
    . "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }
}

# The sheets of the current style: its wallpaper layers.
sheets_dir() {
    style=$(cat "${XDG_STATE_HOME:-$HOME/.local/state}/yamato/style" 2>/dev/null) || style=
    sheets=${XDG_CONFIG_HOME:-$HOME/.config}/yamato/styles/${style:-kami}/sheets
}

case ${1:-} in
sky)
    t=${EPOCHREALTIME/[.,]/}
    ms=$((t / 1000))
    printf -v h '%(%H)T' $((ms / 1000))
    h=$((10#$h))
    W=110 R=6
    rows=()
    for ((r = 0; r < R; r++)); do printf -v 'rows[r]' '%*s' $W ''; done
    put() { # row col text
        local r=$1 c=$2 s=$3 i
        for ((i = 0; i < ${#s}; i++)); do
            ((c + i >= 0 && c + i < W)) || continue
            [[ ${s:i:1} == ' ' ]] && continue
            rows[r]=${rows[r]:0:c+i}${s:i:1}${rows[r]:c+i+1}
        done
    }
    night=0
    ((h >= 20 || h < 6)) && night=1

    cx=$(((ms / 2600) % (W + 12) - 12))
    put 0 $((cx + 3)) ".--."
    put 1 "$cx" ".-(    )."
    put 2 "$cx" "(___.__)_)"

    if ((night)); then
        p=$((ms % 41000))
        if ((p < 1400)); then # a falling star, left to right, a little down
            x=$((10 + p * 70 / 1400)) y=$((3 + p * 2 / 1400))
            put "$y" $((x - 4)) "--=*"
        fi
        p=$((ms % 53000))
        if ((p < 26000)); then
            x=$((p * (W + 10) / 26000 - 5))
            y=$((3 + (ms / 300) % 3 / 2))
            (((ms / 220) % 2)) && b='/^v^\' || b='\^v^/'
            put "$y" "$x" "$b"
        fi
    else
        p=$((ms % 64000))
        if ((p < 30000)); then
            x=$((p * (W + 30) / 30000 - 20))
            (((ms / 280) % 2)) && b='\v/' || b='_v_'
            (((ms / 280 + 1) % 2)) && b2='\v/' || b2='_v_'
            put 3 "$x" "$b"
            put 4 $((x - 5)) "$b2"
            put 5 $((x - 11)) "$b"
        fi
    fi
    out=
    for r in "${rows[@]}"; do out+=$r$'\n'; done
    printf '\342\201\240%s\342\201\240' "${out%$'\n'}"
    ;;
clock)
    G=(
        " ### " "#   #" "#  ##" "# # #" "##  #" "#   #" " ### "
        "  #  " " ##  " "# #  " "  #  " "  #  " "  #  " "#####"
        " ### " "#   #" "    #" "   # " "  #  " " #   " "#####"
        " ### " "#   #" "    #" "  ## " "    #" "#   #" " ### "
        "   # " "  ## " " # # " "#  # " "#####" "   # " "   # "
        "#####" "#    " "#### " "    #" "    #" "#   #" " ### "
        " ### " "#    " "#    " "#### " "#   #" "#   #" " ### "
        "#####" "    #" "   # " "  #  " " #   " " #   " " #   "
        " ### " "#   #" "#   #" " ### " "#   #" "#   #" " ### "
        " ### " "#   #" "#   #" " ####" "    #" "    #" " ### "
    )
    printf -v now '%(%H%M %S)T' -1
    hm=${now% *}
    colon=' '
    ((10#${now#* } % 2)) || colon=':'
    out=
    for r in 0 1 2 3 4 5 6; do
        line=
        for i in 0 1 2 3; do
            d=${hm:i:1}
            g=${G[d * 7 + r]}
            line+=${g//#/$d}
            if ((i == 1)); then
                [[ $r == 2 || $r == 4 ]] && line+="  $colon  " || line+='     '
            elif ((i < 3)); then
                line+='  '
            fi
        done
        out+=$line$'\n'
    done
    printf '\342\201\240%s\342\201\240' "${out%$'\n'}"
    ;;
date)
    texts
    printf -v d '%(%w %-d %m)T' -1
    read -r w day m <<<"$d"
    if [[ ${YAMATO_LANG:-} == ru ]]; then
        days=(воскресенье понедельник вторник среда четверг пятница суббота)
        months=(января февраля марта апреля мая июня июля августа сентября октября ноября декабря)
        printf '%s · %s %s' "${days[w]}" "$day" "${months[10#$m - 1]}"
    else
        days=(sunday monday tuesday wednesday thursday friday saturday)
        months=(january february march april may june july august september october november december)
        printf '%s · %s %s' "${days[w]}" "${months[10#$m - 1]}" "$day"
    fi
    ;;
cat)
    # Blinks, swings its tail over the edge, startles when the minute turns, purrs
    # now and then, hums along with the music, sleeps from one to six at night.
    t=${EPOCHREALTIME/[.,]/}
    ms=$((t / 1000))
    printf -v hm '%(%H %S)T' $((ms / 1000))
    read -r h sec <<<"$hm"
    h=$((10#$h)) sec=$((10#$sec))

    W=16
    out=
    add() { # pad to W visible columns so the label never changes width
        local vis=${1//&gt;/>}
        vis=${vis//&lt;/<}
        printf -v sp '%*s' $((W - ${#vis})) ''
        out+=$1$sp$'\n'
    }

    if ((h >= 1 && h < 6)); then
        z=$(((ms / 800) % 4))
        zs=("" "       z" "      Z" "     z")
        add "${zs[z]}"
        add "${zs[(z + 3) % 4]}"
        add "  /\\_/\\"
        add " ( -.- )"
        add " (  u  )"
        add "(_______)"
        add "       )"
        add "      ("
        add "       \`"
    else
        eyes='o.o' ears='/\_/\'
        ((ms % 5200 < 170)) && eyes='-.-'
        ((ms % 23000 < 2300)) && eyes='^.^'
        if ((sec == 0)); then eyes='O.O' ears='|\_/|'; fi
        talk=''
        if [[ -r $runtime/yamato-lock-playing ]] && [[ $(<"$runtime/yamato-lock-playing") == 1 ]]; then
            (((ms / 420) % 2)) && { talk=' ♪'; eyes='^.^'; } || talk=' ♫'
        elif ((ms % 47000 > 44000)); then
            texts
            talk=$(L " purr~" " мрр~")
        fi
        add "  $ears$talk"
        add " ( $eyes )"
        add "  &gt; ^ &lt;"
        add " /     \\"
        add "(__) (__)"
        # the tail hangs over the edge and sways
        f=$(((ms / 450) % 6))
        tails=("      )|       (|      )"
            "       )|       )|      ("
            "       )|      (|      ("
            "      (|      (|       )"
            "      (|       )|       )"
            "      )|      )|       (")
        IFS='|' read -r t1 t2 t3 <<<"${tails[f]}"
        add "$t1"
        add "$t2"
        add "$t3\`"
    fi
    printf '\342\201\240%s\342\201\240' "${out%$'\n'}"
    ;;
sheet)
    texts
    sheets_dir
    cur=
    [[ -r $state ]] && read -r _ _ cur <"$state"
    titles=$sheets/titles
    [[ -n ${YAMATO_LANG:-} && -r $titles.$YAMATO_LANG ]] && titles=$titles.$YAMATO_LANG
    title=
    [[ -r $titles ]] && while IFS=$'\t' read -r k v; do [[ $k == "$cur" ]] && title=$v; done <"$titles"
    n=${cur#*-}
    n=${n%%-*}
    [[ -n $title ]] && printf '%s %s · %s' "$(L "sheet" "лист")" "$n" "$title"
    ;;
bg)
    # hyprlock's reload_cmd, called every second: a fresh sheet when a lock starts,
    # then the next one every few minutes; night sheets from 20:00 to 06:00.
    # A sheet is the style's two wallpaper layers laid over each other as on the
    # first workspace (Yoru's turned over, as on its desktop). It is put together
    # with ImageMagick once and kept in the cache; without ImageMagick the lock
    # stays a blank sheet. While the live sheets show through the lock there is
    # nothing to pick.
    [[ -e $runtime/yamato-lock-live ]] && exit 0
    sheets_dir
    # yamato-lock names the monitor's size when the style has layers drawn for it.
    layers=$sheets
    [[ -n ${YAMATO_PAPER_SIZE:-} && -d $sheets/$YAMATO_PAPER_SIZE ]] && layers=$sheets/$YAMATO_PAPER_SIZE
    cache=${XDG_CACHE_HOME:-$HOME/.cache}/yamato/paperlock

    EVERY=150
    now=$EPOCHSECONDS
    last=0 since=0 cur=
    [[ -r $state ]] && read -r last since cur <"$state"
    printf -v h '%(%H)T' "$now"
    h=$((10#$h))
    kind=day
    ((h >= 20 || h < 6)) && kind=night
    if ((now - last > 5 || now - since >= EVERY)) || [[ $cur != $kind-* ]]; then
        scenes=("$layers/$kind"-*.far.png)
        [[ -r ${scenes[0]} ]] || exit 0
        pick=$cur
        while [[ $pick == "$cur" ]]; do
            pick=${scenes[RANDOM % ${#scenes[@]}]##*/}
            pick=${pick%.far.png}
            ((${#scenes[@]} > 1)) || break
        done
        cur=$pick since=$now
    fi
    printf '%s %s %s\n' "$now" "$since" "$cur" >"$state"

    far=$layers/$cur.far.png near=$layers/$cur.near.png
    out=$cache/${style:-kami}-${layers##*/}-$cur.png
    if [[ ! -s $out || $far -nt $out || $near -nt $out ]]; then
        command -v magick >/dev/null || exit 0
        mkdir -p "$cache"
        read -r w h < <(magick identify -format '%w %h\n' "$far") || exit 0
        # The far layer is one screen and nine 40 px steps wide, one per workspace.
        w=$((w - 360))
        turned=()
        [[ $style == yoru ]] && turned=(-function Polynomial "-0.88,0.94") # the shell's invert(0.94)
        tmp=$out.$$.png
        if magick "$far" -crop "${w}x${h}+0+0" +repage \
            \( "$near" -crop "${w}x${h}+0+0" +repage \) -composite "${turned[@]}" "$tmp" 2>/dev/null; then
            mv -f "$tmp" "$out"
        else
            rm -f "$tmp"
            exit 0
        fi
    fi
    printf '%s\n' "$out"
    ;;
*)
    echo "usage: ${0##*/} sky|clock|date|cat|sheet|bg" >&2
    exit 2
    ;;
esac
