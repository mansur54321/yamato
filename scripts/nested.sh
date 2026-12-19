#!/usr/bin/env bash
# Development harness: runs yamato inside a nested niri (a window on Hyprland's
# special:yamato workspace) and talks to it. The nested session is shared, so every
# subcommand that touches it holds /tmp/yamato-nested.lock.
#
#   nested.sh up                 ensure nested niri + awww-daemon are running
#   nested.sh run [binary]       (re)start yamato (default: $YAMATO_BIN or target/debug/yamato)
#   nested.sh msg <args…>        yamato msg … inside the nested session
#   nested.sh niri <args…>       niri msg … for the nested niri
#   nested.sh wall <image>       set the nested wallpaper
#   nested.sh shot <out.png> [WxH+X+Y]   screenshot (optionally cropped)
#   nested.sh logs [n]           last n lines of yamato's log
#   nested.sh stop               stop yamato
#   nested.sh bus <cmd…>         run a command on the private test bus
#   nested.sh keys <wtype args…> keyboard input into the nested session (keys -k Down)
#   nested.sh pointer <cmds…>    pointer input: move X Y | click [left|right|middle|back|forward] |
#                                down | up | scroll N | sleep MS (logical pixels of the output)
# TEST_XDG_CONFIG_HOME / TEST_XDG_STATE_HOME give the test yamato its own config.toml
# and saved style (e.g. `[bar] layout = "ii"` and style `ii`).
#   nested.sh session <script>   run a whole script under one lock (see below)
#
# `session` sources the given bash script with the functions msg/niri/shot/run/stop/
# bus/keys/pointer available and the lock held, so a test can run a full scenario
# atomically. Synthetic input reaches only the nested niri, never the host.
#
# With YAMATO_PRIVATE_BUS=1, `run` puts yamato on a private session bus (unit
# yamato-test-bus, no service activation) where it may own the notification and
# tray names that the host session's shell holds; `bus notify-send …` talks to it.
# Styles are exported to /tmp/yamato-test/current, which the nested niri includes.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
CONFIG=/tmp/yamato-test/config.kdl
DISPLAY_NAME=wayland-2
RUNTIME=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
LOCK=/tmp/yamato-nested.lock
BUS=$RUNTIME/yamato-test-bus

niri_socket() {
    local pid
    pid=$(systemctl --user show yamato-nested -p MainPID --value)
    [[ $pid != 0 && -S $RUNTIME/niri.$DISPLAY_NAME.$pid.sock ]] || return 1
    echo "$RUNTIME/niri.$DISPLAY_NAME.$pid.sock"
}

up() {
    if ! systemctl --user is-active -q yamato-nested; then
        rm -f "$RUNTIME"/niri.$DISPLAY_NAME.*.sock
        # A Lua config ignores `keyword windowrule` (and answers "ok" only to eval).
        if [[ $(hyprctl eval 'hl.window_rule({ match = { class = "^(niri)$" }, render_unfocused = true, workspace = "special:yamato silent" })' 2>/dev/null) != ok ]]; then
            hyprctl -q keyword windowrule "match:class ^(niri)$, workspace special:yamato silent"
            hyprctl -q keyword windowrule "match:class ^(niri)$, render_unfocused on"
        fi
        systemd-run --user --quiet --unit=yamato-nested --collect \
            --setenv=WAYLAND_DISPLAY="$WAYLAND_DISPLAY" --setenv=XDG_RUNTIME_DIR="$RUNTIME" \
            --setenv=RUST_LOG=niri=warn niri -c "$CONFIG"
        for _ in $(seq 50); do niri_socket >/dev/null && break; sleep 0.1; done
    fi
    niri_socket >/dev/null || { echo "nested niri has no socket" >&2; return 1; }
    if ! systemctl --user is-active -q yamato-nested-awww; then
        systemd-run --user --quiet --unit=yamato-nested-awww --collect \
            --setenv=WAYLAND_DISPLAY=$DISPLAY_NAME --setenv=XDG_RUNTIME_DIR="$RUNTIME" awww-daemon
        for _ in $(seq 50); do WAYLAND_DISPLAY=$DISPLAY_NAME awww query >/dev/null 2>&1 && break; sleep 0.1; done
    fi
}

stop() {
    systemctl --user stop yamato-test 2>/dev/null || true
    systemctl --user reset-failed yamato-test 2>/dev/null || true
}

private_bus() {
    if ! systemctl --user is-active -q yamato-test-bus; then
        rm -f "$BUS"
        mkdir -p /tmp/yamato-test
        cat >/tmp/yamato-test/bus.conf <<EOF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=$BUS</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
EOF
        systemd-run --user --quiet --unit=yamato-test-bus --collect \
            dbus-daemon --config-file=/tmp/yamato-test/bus.conf --nofork --nopidfile || true
        for _ in $(seq 50); do [[ -S $BUS ]] && break; sleep 0.1; done
    fi
    [[ -S $BUS ]] || { echo "private bus did not start" >&2; return 1; }
}

bus() { private_bus; DBUS_SESSION_BUS_ADDRESS=unix:path=$BUS "$@"; }

run() {
    local bin=${1:-${YAMATO_BIN:-$ROOT/target/debug/yamato}}
    local private=()
    up
    stop
    if [[ ${YAMATO_PRIVATE_BUS:-} == 1 ]]; then
        private_bus
        private=(--setenv=DBUS_SESSION_BUS_ADDRESS="unix:path=$BUS" --setenv=YAMATO_PRIVATE_BUS=1)
    fi
    systemd-run --user --quiet --unit=yamato-test --collect \
        --setenv=WAYLAND_DISPLAY=$DISPLAY_NAME --setenv=XDG_RUNTIME_DIR="$RUNTIME" \
        --setenv=NIRI_SOCKET="$(niri_socket)" --setenv=YAMATO_TEST=1 \
        --setenv=YAMATO_STYLES="${YAMATO_STYLES:-$ROOT/styles}" \
        --setenv=YAMATO_TEST_CURRENT=/tmp/yamato-test/current "${private[@]}" \
        --setenv=RUST_LOG="${RUST_LOG:-yamato=debug}" \
        ${GSK_RENDERER:+--setenv=GSK_RENDERER="$GSK_RENDERER"} \
        ${GSK_DEBUG:+--setenv=GSK_DEBUG="$GSK_DEBUG"} \
        ${TEST_XDG_CONFIG_HOME:+--setenv=XDG_CONFIG_HOME="$TEST_XDG_CONFIG_HOME"} \
        ${TEST_XDG_STATE_HOME:+--setenv=XDG_STATE_HOME="$TEST_XDG_STATE_HOME"} \
        --setenv=HOME="$HOME" --setenv=PATH="$PATH" \
        "$bin"
    for _ in $(seq 100); do
        WAYLAND_DISPLAY=$DISPLAY_NAME "$bin" msg ping >/dev/null 2>&1 && return 0
        systemctl --user is-active -q yamato-test || break
        sleep 0.1
    done
    echo "yamato did not come up; log:" >&2
    logs 40 >&2
    return 1
}

msg() { WAYLAND_DISPLAY=$DISPLAY_NAME "${YAMATO_BIN:-$ROOT/target/debug/yamato}" msg "$@"; }
niri() { NIRI_SOCKET=$(niri_socket) command niri msg "$@"; }
wall() { up; WAYLAND_DISPLAY=$DISPLAY_NAME awww img "$1" --transition-type none; }
logs() { journalctl --user -u yamato-test -n "${1:-60}" --no-pager -o cat; }
keys() { WAYLAND_DISPLAY=$DISPLAY_NAME wtype "$@"; }

# scripts/vptr.c, a wlr-virtual-pointer client, is built on first use.
pointer() {
    local tool=/tmp/yamato-test/vptr gen=/tmp/yamato-test/vptr-gen
    local xml=$ROOT/scripts/wlr-virtual-pointer-unstable-v1.xml
    if [[ ! -x $tool || $ROOT/scripts/vptr.c -nt $tool ]]; then
        mkdir -p "$gen"
        wayland-scanner client-header "$xml" "$gen/protocol.h"
        wayland-scanner private-code "$xml" "$gen/protocol.c"
        cc -O2 -Wall -I"$gen" -o "$tool" "$ROOT/scripts/vptr.c" "$gen/protocol.c" -lwayland-client
    fi
    local size
    size=$(niri --json focused-output | jq -r '"\(.logical.width) \(.logical.height)"')
    # shellcheck disable=SC2086 # two numbers
    WAYLAND_DISPLAY=$DISPLAY_NAME "$tool" $size "$@"
}

shot() {
    local out=$1 crop=${2:-}
    WAYLAND_DISPLAY=$DISPLAY_NAME grim "$out"
    if [[ -n $crop ]]; then magick "$out" -crop "$crop" +repage "$out"; fi
    echo "$out"
}

locked() {
    exec 9>"$LOCK"
    flock -w 600 9 || { echo "nested session is busy" >&2; exit 1; }
}

cmd=${1:-}
shift || true
case $cmd in
    up | run | stop | wall | shot) locked; "$cmd" "$@" ;;
    msg | niri | logs | bus | keys | pointer) "$cmd" "$@" ;;
    session) locked; up; source "$1" ;;
    *) sed -n '2,27p' "${BASH_SOURCE[0]}"; exit 2 ;;
esac
