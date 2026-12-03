#!/usr/bin/env bash
# Installs yamato for the current user, or removes it again.
#
#   scripts/install.sh [--niri | --hyprland] [--hide-applets] [--dry-run] [--uninstall]
#
# Build first: cargo build --release. Without --niri or --hyprland the compositor
# of the running session is taken (XDG_CURRENT_DESKTOP).
#
# Code stays in the repository and is linked: the styles, the helper scripts and
# the two binaries (~/.local/bin), the systemd user unit, the compositor file
# with the shell's shortcuts. Files you are meant to edit are copied once and
# never overwritten: ~/.config/yamato/hypridle.conf, ~/.config/yamato/on-style
# and, for niri, a starting ~/.config/niri/config.kdl when there is none.
# Whatever a link replaces is kept as <file>.bak-<YYYYmmdd-HHMMSS>. A second run
# changes nothing.
#
# --hide-applets  niri only: also keep nm-applet, blueman and print-applet from
#                 autostarting there (yamato has its own network and Bluetooth panels)
# --dry-run       print the actions and change nothing
# --uninstall     remove the links and overrides made here and put the newest
#                 backups back; the copied files and ~/.config/yamato/current stay
#
# Never touches your compositor config, ~/.config/kitty/kitty.conf, your shell
# profile, the display manager or anything that needs root.
set -euo pipefail

dry=0
uninstall=0
applets=0
compositor=
for arg; do
    case $arg in
    --dry-run) dry=1 ;;
    --uninstall) uninstall=1 ;;
    --hide-applets) applets=1 ;;
    --niri) compositor=niri ;;
    --hyprland) compositor=hyprland ;;
    *)
        echo "usage: install.sh [--niri | --hyprland] [--hide-applets] [--dry-run] [--uninstall]" >&2
        exit 2
        ;;
    esac
done
if ((EUID == 0)); then
    echo "install.sh: run it as your user, not as root" >&2
    exit 1
fi
if [[ -z $compositor ]]; then
    case ${XDG_CURRENT_DESKTOP:-} in
    *[Nn]iri*) compositor=niri ;;
    *[Hh]yprland*) compositor=hyprland ;;
    *)
        if ((!uninstall)); then
            echo "install.sh: cannot tell the compositor from XDG_CURRENT_DESKTOP, pass --niri or --hyprland" >&2
            exit 2
        fi
        ;;
    esac
fi

repo=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
stamp=$(date +%Y%m%d-%H%M%S)
config=${XDG_CONFIG_HOME:-$HOME/.config}
bin=$HOME/.local/bin
units=$config/systemd/user
kitty_user=$config/kitty
kitty_yamato=$config/yamato/kitty
autostart=$config/autostart
wants=$units/niri.service.wants/yamato.service
niri_env=$config/niri/yamato-env.kdl
marker=X-Yamato-Override=true

# XDG autostart entries that must not start under niri: xapp-sn-watcher takes
# org.kde.StatusNotifierWatcher, the name yamato's tray needs.
hidden=(xapp-sn-watcher)
((applets)) && hidden+=(nm-applet blueman print-applet)

# Pairs: file in the repo, link to it.
links=(
    "$repo/styles" "$config/yamato/styles"
    "$repo/session/kitty/kitty.conf" "$kitty_yamato/kitty.conf"
    "$repo/target/release/yamato" "$bin/yamato"
    "$repo/target/release/yamato-msg" "$bin/yamato-msg"
    "$repo/scripts/yamato-vless.py" "$bin/yamato-vless"
    # The clock digits of the Miku style, as a font for its lock screen.
    "$repo/styles/YamatoDial.ttf" "${XDG_DATA_HOME:-$HOME/.local/share}/fonts/yamato/YamatoDial.ttf"
)
for script in "$repo"/scripts/yamato-*.sh; do
    name=${script##*/}
    links+=("$script" "$bin/${name%.sh}")
done
niri_links=(
    "$repo/session/niri/yamato.kdl" "$config/niri/yamato.kdl"
    "$repo/session/systemd/yamato.service" "$units/yamato.service"
)
hyprland_links=(
    "$repo/session/hyprland/yamato.lua" "$config/hypr/yamato.lua"
    "$repo/session/systemd/yamato-hyprland.service" "$units/yamato-hyprland.service"
    "$repo/session/systemd/yamato-awww.service" "$units/yamato-awww.service"
)
case $compositor in
niri) links+=("${niri_links[@]}") ;;
hyprland) links+=("${hyprland_links[@]}") ;;
esac

# Pairs: file in the repo, the user's own copy of it.
copies=(
    "$repo/session/hypridle.conf" "$config/yamato/hypridle.conf"
    "$repo/session/on-style" "$config/yamato/on-style"
)
[[ $compositor == niri ]] && copies+=("$repo/session/niri/config.kdl" "$config/niri/config.kdl")

changed=0
run() {
    local line="$*"
    echo "  ${line//"$HOME"/"~"}"
    changed=1
    if ((!dry)); then
        "$@"
    fi
}

say() {
    local line="$*"
    echo "${line//"$HOME"/"~"}"
}

declare -A made=()
ensure_dir() {
    if [[ ! -d $1 && -z ${made[$1]:-} ]]; then
        made[$1]=1
        run mkdir -p -- "$1"
    fi
}

# link SRC DST: DST becomes a symlink to SRC; anything else at DST is moved
# aside first.
link() {
    local src=$1 dst=$2
    if [[ -L $dst && $(readlink -- "$dst") == "$src" ]]; then
        say "ok      $dst"
        return
    fi
    if [[ -e $dst || -L $dst ]]; then
        run mv -T -- "$dst" "$dst.bak-$stamp"
    fi
    ensure_dir "${dst%/*}"
    run ln -sT -- "$src" "$dst"
}

# copy_once SRC DST: DST becomes a copy of SRC unless something is there already.
copy_once() {
    local src=$1 dst=$2
    if [[ -e $dst || -L $dst ]]; then
        say "keep    $dst"
        return
    fi
    ensure_dir "${dst%/*}"
    run cp -- "$src" "$dst"
}

# niri's environment values take neither ~ nor $HOME, so the one path yamato
# needs there is written out in full; yamato.kdl includes the file.
write_niri_env() {
    local text
    text=$(printf '%s\n' \
        "// Written by yamato's install.sh; included from yamato.kdl." \
        "environment {" \
        "    KITTY_CONFIG_DIRECTORY \"$kitty_yamato\"" \
        "}")
    if [[ -f $niri_env && $(<"$niri_env") == "$text" ]]; then
        say "ok      $niri_env"
        return
    fi
    ensure_dir "${niri_env%/*}"
    say "  write $niri_env"
    changed=1
    if ((!dry)); then
        printf '%s\n' "$text" >"$niri_env"
    fi
}

# Puts the newest PATH.bak-* back at PATH (backup names sort by date).
restore() {
    local backups=("$1".bak-[0-9]*-[0-9]*)
    if [[ -e ${backups[-1]} || -L ${backups[-1]} ]]; then
        run mv -T -- "${backups[-1]}" "$1"
    fi
}

# drop_link DST PREFIX: removes DST if it is a symlink into PREFIX, then
# restores its backup.
drop_link() {
    if [[ -L $1 && $(readlink -- "$1") == "$2"* ]]; then
        run rm -- "$1"
        restore "$1"
    fi
}

# Prints the desktop entry FILE with niri added to NotShowIn= of its
# [Desktop Entry] group, plus the marker --uninstall looks for.
override_of() {
    awk -v marker="$marker" '
        FNR == 1 { pass++; group = "" }
        /^\[/ { group = $0 }
        pass == 1 {
            if (group == "[Desktop Entry]" && /^NotShowIn=/) has = 1
            next
        }
        group == "[Desktop Entry]" && /^NotShowIn=/ {
            v = substr($0, 11)
            if (v != "" && v !~ /;$/) v = v ";"
            if (index(";" v, ";niri;") == 0) v = v "niri;"
            print "NotShowIn=" v
            next
        }
        { print }
        $0 == "[Desktop Entry]" {
            if (!has) print "NotShowIn=niri;"
            print marker
        }
    ' "$1" "$1"
}

# Writes ~/.config/autostart/NAME.desktop: a copy of the entry that is in effect
# now (the user's own copy if there is one) with NotShowIn=...niri;.
hide() {
    local name=$1 dst=$autostart/$1.desktop base only new
    base=/etc/xdg/autostart/$name.desktop
    if [[ -f $dst ]] && ! grep -qxF "$marker" "$dst"; then
        base=$dst
    elif [[ ! -L $dst ]]; then
        # After the first run the user's copy is the newest backup (the one
        # --uninstall puts back); building from /etc would drop its changes.
        local backups=("$dst".bak-[0-9]*-[0-9]*)
        if [[ -f ${backups[-1]} ]]; then
            base=${backups[-1]}
        fi
    fi
    if [[ ! -f $base ]]; then
        say "skip    $name.desktop: not installed"
        return
    fi
    # OnlyShowIn and NotShowIn must not be combined. An entry with OnlyShowIn
    # starts under niri only if the list names niri, and none does today.
    only=$(sed -n '/^OnlyShowIn=/{s/^OnlyShowIn=//;p;q}' "$base")
    if [[ -n $only ]]; then
        if [[ ";$only;" == *";niri;"* ]]; then
            say "warn    $base: OnlyShowIn=$only names niri, edit it by hand"
        else
            say "skip    $name.desktop: OnlyShowIn=$only, does not start under niri"
        fi
        return
    fi
    new=$(override_of "$base")
    if [[ -f $dst && $(<"$dst") == "$new" ]]; then
        say "ok      $dst"
        return
    fi
    # Symlinks go aside as in link(): the write below would follow them.
    if [[ -L $dst ]] || { [[ -e $dst ]] && ! grep -qxF "$marker" "$dst"; }; then
        run mv -T -- "$dst" "$dst.bak-$stamp"
    fi
    ensure_dir "$autostart"
    say "  write $dst ($(grep -m1 '^NotShowIn=' <<<"$new"))"
    changed=1
    if ((!dry)); then
        printf '%s\n' "$new" >"$dst"
    fi
}

mode=install
((uninstall)) && mode=uninstall
[[ -n $compositor ]] && mode="$mode for $compositor"
((dry)) && mode="$mode, dry run"
say "yamato $mode: $repo"

if ((uninstall)); then
    if [[ -L $wants ]]; then
        run rm -- "$wants"
    fi
    # Both compositors' links, whichever the install was for.
    all=("${links[@]}" "${niri_links[@]}" "${hyprland_links[@]}")
    for ((i = 1; i < ${#all[@]}; i += 2)); do
        [[ ${all[i]} == "$bin"/* ]] || drop_link "${all[i]}" "$repo/"
    done
    # Also links to scripts that have left the repo since the install.
    for f in "$bin"/yamato*; do
        drop_link "$f" "$repo/"
    done
    for f in "$kitty_yamato"/*; do
        drop_link "$f" "$kitty_user/"
    done
    if [[ -f $niri_env ]]; then
        run rm -- "$niri_env"
    fi
    # Every override with the marker, also those of an earlier, longer list.
    for f in "$autostart"/*.desktop; do
        if [[ -f $f && ! -L $f ]] && grep -qxF "$marker" "$f"; then
            run rm -- "$f"
            restore "$f"
        fi
    done
    if ((changed)); then
        run systemctl --user daemon-reload
    fi
    say "kept    your own files: $config/yamato (settings, hypridle.conf, on-style, current/) and the compositor config"
    ((dry)) && say "dry run: nothing was changed"
    exit 0
fi

status=0
for ((i = 0; i < ${#links[@]}; i += 2)); do
    src=${links[i]}
    if [[ ! -e $src && $src != "$repo/target/release/"* ]]; then
        say "error   missing in the repo: $src" >&2
        status=1
    fi
done
if ((status && !dry)); then
    exit 1
fi

for ((i = 0; i < ${#links[@]}; i += 2)); do
    link "${links[i]}" "${links[i + 1]}"
done
for ((i = 0; i < ${#copies[@]}; i += 2)); do
    copy_once "${copies[i]}" "${copies[i + 1]}"
done

# kitty looks up kittens and its other files (themes, sessions, ...) in
# KITTY_CONFIG_DIRECTORY, which the session points at ~/.config/yamato/kitty, so
# everything next to the user's kitty.conf is linked there too. Files added
# there later need another run.
for f in "$kitty_user"/*; do
    if [[ -e $f && ${f##*/} != kitty.conf ]]; then
        link "$f" "$kitty_yamato/${f##*/}"
    fi
done

if [[ $compositor == niri ]]; then
    write_niri_env
    for name in "${hidden[@]}"; do
        hide "$name"
    done
fi

if ((changed)); then
    run systemctl --user daemon-reload
fi
if [[ $compositor == niri ]]; then
    if [[ -L $wants ]]; then
        say "ok      $wants"
    else
        run systemctl --user add-wants niri.service yamato.service
    fi
fi

if [[ ! -x $repo/target/release/yamato || ! -x $repo/target/release/yamato-msg ]]; then
    say "note    yamato is not built yet: cd $repo && cargo build --release"
fi
case :$PATH: in
*:"$bin":*) ;;
*) say "note    $bin is not in your PATH: add it to use yamato-msg and the yamato-* scripts from a terminal" ;;
esac
# Programs the shell cannot do without, and those single features need.
missing=()
for tool in awww-daemon hyprlock hypridle; do
    command -v "$tool" >/dev/null || missing+=("$tool")
done
((${#missing[@]})) && say "note    not installed, needed: ${missing[*]}"
missing=()
for tool in cava cliphist wl-copy grim slurp jq playerctl nmcli; do
    command -v "$tool" >/dev/null || missing+=("$tool")
done
((${#missing[@]})) && say "note    not installed, optional (see README): ${missing[*]}"

case $compositor in
niri)
    if [[ -f $config/niri/config.kdl ]] && ! grep -qE '^[[:space:]]*include[[:space:]].*yamato\.kdl' "$config/niri/config.kdl"; then
        say "next    add this line to $config/niri/config.kdl, then log in to niri again:"
        say '            include "yamato.kdl"'
    else
        say "next    log out and choose the niri session"
    fi
    ;;
hyprland)
    if [[ -f $config/hypr/hyprland.lua ]] && grep -qE 'yamato\.lua' "$config/hypr/hyprland.lua"; then
        say "next    restart Hyprland, or: systemctl --user start yamato-hyprland.service"
    else
        say "next    add this line at the end of $config/hypr/hyprland.lua, then restart Hyprland:"
        say '            dofile(os.getenv("HOME") .. "/.config/hypr/yamato.lua")'
    fi
    ;;
esac
((dry)) && say "dry run: nothing was changed"
exit "$status"
