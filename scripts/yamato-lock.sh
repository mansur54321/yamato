#!/usr/bin/env bash
# Locks the session with hyprlock, styled by the current yamato style.
# On Hyprland with misc:session_lock_xray=true, switches each monitor to a clean
# empty workspace, VERIFIES zero windows are visible (failing closed to an opaque
# background if anything remains visible), hides shell chrome while keeping live
# wallpapers animating behind hyprlock, and restores everything on unlock.
set -euo pipefail

if [[ ${YAMATO_TEST:-} == 1 ]]; then
    echo "yamato-lock: test mode, not locking" >&2
    exit 0
fi

pidof -q hyprlock && exit 0

export PATH=$HOME/.local/bin:$PATH
config=${XDG_CONFIG_HOME:-$HOME/.config}
fallback=$config/hypr/hyprlock.conf
cfg=$config/yamato/current/hyprlock.conf
[[ -s $cfg ]] || cfg=$fallback

hypr_dispatch() {
    local lua_expr=$1 legacy_cmd=$2 out
    out=$(hyprctl dispatch "$lua_expr" 2>&1) || true
    [[ $out == ok ]] && return 0
    # Legacy non-Lua Hyprland fallback.
    # shellcheck disable=SC2086
    out=$(hyprctl dispatch $legacy_cmd 2>&1) || true
    [[ $out == ok ]]
}

live_xray=0
if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]] && command -v hyprctl >/dev/null && command -v jq >/dev/null; then
    xray_val=$(hyprctl getoption misc:session_lock_xray -j 2>/dev/null \
        | jq -r 'if has("bool") then (.bool | tostring) elif has("int") then ((.int == 1) | tostring) else "false" end') || xray_val=false
    [[ $xray_val == true ]] && live_xray=1
fi

bg_mode=$(timeout 0.5 yamato-msg background 2>/dev/null) || bg_mode=

# Paperlock: the lock a paper style (kami, yoru) ships for its own sheets, used
# while those sheets are the background. With another wallpaper the style's
# hyprlock.conf is taken, as for every other style.
paper_cfg=$config/yamato/current/paperlock.conf
use_paperlock=0
if [[ -s $paper_cfg && ( -z $bg_mode || $bg_mode == live ) ]]; then
    cfg=$paper_cfg
    use_paperlock=1
fi

# Short names of the keyboard layouts for Paperlock's stamp (hyprlock's
# $LAYOUT[...]), in the compositor's order: "EN,RU".
paper_layouts() {
    local names=
    if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
        names=$(hyprctl getoption input:kb_layout -j 2>/dev/null | jq -r '.str // empty' 2>/dev/null) || names=
    elif [[ -n ${NIRI_SOCKET:-} ]]; then
        names=$(niri msg -j keyboard-layouts 2>/dev/null | jq -r '.names | map(.[0:2]) | join(",")' 2>/dev/null) || names=
    fi
    names=${names^^}
    names=${names//US/EN}
    [[ $names =~ ^[A-Z]{2}(,[A-Z]{2})*$ ]] || names=EN
    printf '%s' "$names"
}

# The first monitor's size, for sheets drawn for it (styles/kami/sheets/<W>x<H>).
if ((use_paperlock)); then
    paper_size=
    if [[ -n ${HYPRLAND_INSTANCE_SIGNATURE:-} ]]; then
        paper_size=$(hyprctl monitors -j 2>/dev/null | jq -r '.[0] | "\(.width)x\(.height)"' 2>/dev/null) || paper_size=
    elif [[ -n ${NIRI_SOCKET:-} ]]; then
        paper_size=$(niri msg -j outputs 2>/dev/null \
            | jq -r '[.[] | select(.current_mode != null) | .modes[.current_mode] | "\(.width)x\(.height)"] | first // empty' 2>/dev/null) || paper_size=
    fi
    export YAMATO_PAPER_SIZE=$paper_size
fi

saved_monitors=()
saved_special=()
focused_mon=
lock_chrome_hidden=0
live_flag=${XDG_RUNTIME_DIR:-/tmp}/yamato-lock-live

restore_workspaces() {
    local entry mon ws_id ws_name sp
    for entry in "${saved_monitors[@]}"; do
        IFS='|' read -r mon ws_id ws_name <<< "$entry"
        hypr_dispatch "hl.dsp.focus({ monitor = \"${mon}\" })" "focusmonitor ${mon}" || true
        if [[ $ws_id =~ ^[0-9]+$ ]] && ((ws_id > 0)); then
            hypr_dispatch "hl.dsp.focus({ workspace = ${ws_id} })" "workspace ${ws_id}" || true
        elif [[ -n $ws_name ]]; then
            hypr_dispatch "hl.dsp.focus({ workspace = \"name:${ws_name}\" })" "workspace name:${ws_name}" || true
        fi
    done
    for entry in "${saved_special[@]}"; do
        IFS='|' read -r mon sp <<< "$entry"
        hypr_dispatch "hl.dsp.focus({ monitor = \"${mon}\" })" "focusmonitor ${mon}" || true
        hypr_dispatch "hl.dsp.workspace.toggle_special(\"${sp#special:}\")" "togglespecialworkspace ${sp#special:}" || true
    done
    if [[ -n $focused_mon ]]; then
        hypr_dispatch "hl.dsp.focus({ monitor = \"${focused_mon}\" })" "focusmonitor ${focused_mon}" || true
    fi
    saved_monitors=()
    saved_special=()
}

cleanup() {
    rm -f "$live_flag"
    if ((lock_chrome_hidden)); then
        timeout 0.5 yamato-msg lock off >/dev/null 2>&1 || true
    fi
    if ((${#saved_monitors[@]})); then
        restore_workspaces
    fi
}
trap cleanup EXIT INT TERM HUP

if ((live_xray)); then
    # Fail closed if any mapped pinned window exists (pinned windows follow every workspace).
    pinned_count=$(hyprctl clients -j 2>/dev/null | jq '[.[] | select(.mapped and .pinned)] | length') || pinned_count=1
    if [[ $pinned_count != 0 ]]; then
        live_xray=0
    fi
fi

if ((live_xray)); then
    monitors_json=$(hyprctl monitors -j 2>/dev/null) || monitors_json='[]'
    focused_mon=$(jq -r 'map(select(.focused)) | first | .name // empty' <<< "$monitors_json") || focused_mon=
    mapfile -t saved_monitors < <(jq -r '.[] | "\(.name)|\(.activeWorkspace.id)|\(.activeWorkspace.name)"' <<< "$monitors_json")
    mapfile -t saved_special < <(jq -r '.[] | select((.specialWorkspace.name // "") != "") | "\(.name)|\(.specialWorkspace.name)"' <<< "$monitors_json")

    if ((${#saved_monitors[@]} == 0)); then
        live_xray=0
    else
        # Close any open special workspaces first.
        for entry in "${saved_special[@]}"; do
            IFS='|' read -r mon sp <<< "$entry"
            hypr_dispatch "hl.dsp.focus({ monitor = \"${mon}\" })" "focusmonitor ${mon}" || true
            hypr_dispatch "hl.dsp.workspace.toggle_special(\"${sp#special:}\")" "togglespecialworkspace ${sp#special:}" || true
        done
        # Move every monitor to an empty lock workspace.
        idx=1
        for entry in "${saved_monitors[@]}"; do
            IFS='|' read -r mon _ _ <<< "$entry"
            hypr_dispatch "hl.dsp.focus({ monitor = \"${mon}\" })" "focusmonitor ${mon}" || true
            hypr_dispatch "hl.dsp.focus({ workspace = \"name:yamato-lock-${idx}\" })" "workspace name:yamato-lock-${idx}" || true
            ((idx++))
        done
        [[ -n $focused_mon ]] && hypr_dispatch "hl.dsp.focus({ monitor = \"${focused_mon}\" })" "focusmonitor ${focused_mon}" || true

        # FAIL-CLOSED VERIFICATION: confirm every monitor is on a yamato-lock-* workspace,
        # no special workspace is open, and zero mapped windows exist on any visible workspace.
        post_mons=$(hyprctl monitors -j 2>/dev/null) || post_mons='[]'
        post_clients=$(hyprctl clients -j 2>/dev/null) || post_clients='[]'
        all_clean=$(jq -rn --argjson m "$post_mons" --argjson c "$post_clients" '
            ($m | length > 0)
            and ($m | all((.activeWorkspace.name // "") | startswith("yamato-lock-")))
            and ($m | all((.specialWorkspace.name // "") == ""))
            and ($c | all((.mapped | not) or ((.pinned | not) and (((.workspace.name // "") | startswith("yamato-lock-")) | not))))
        ') || all_clean=false

        if [[ $all_clean == true ]]; then
            : > "$live_flag"
            if timeout 0.5 yamato-msg lock on >/dev/null 2>&1; then
                lock_chrome_hidden=1
            fi
            # Wait for any workspace slide animation to finish so zero windows trail behind hyprlock.
            sleep 0.25
        else
            restore_workspaces
            live_xray=0
        fi
    fi
fi

# Even in opaque fallback mode, suppress notification popups & flashes while locked.
if (( !lock_chrome_hidden )); then
    if timeout 0.5 yamato-msg lock on >/dev/null 2>&1; then
        lock_chrome_hidden=1
    fi
fi

# Writes:
#   ~/.cache/yamato/lock-colors.conf  ($ii_* Material colours, $lock_wallpaper, $lock_scrim)
#   ~/.cache/yamato/lock-bg.conf      (live_xray=1 -> transparent scrim over verified-empty
#                                      live wallpaper; live_xray=0 -> opaque background{})
lock_vars() {
    local json=$HOME/.local/state/quickshell/user/generated/colors.json
    local dir=${XDG_CACHE_HOME:-$HOME/.cache}/yamato
    local out=$dir/lock-colors.conf
    local bg_out=$dir/lock-bg.conf
    mkdir -p "$dir"
    local tmp="$out.tmp.$$"
    local bg_tmp="$bg_out.tmp.$$"

    if [[ -r $json ]] && command -v jq >/dev/null; then
        jq -r 'def c($k; $a): (.[$k] // empty | ltrimstr("#")) as $h | "rgba(\($h)\($a))";
            "$ii_primary = \(c("primary"; "ff"))",
            "$ii_on_primary = \(c("on_primary"; "ff"))",
            "$ii_text = \(c("on_background"; "ff"))",
            "$ii_subtext = \(c("on_surface_variant"; "cc"))",
            "$ii_surface = \(c("surface_container"; "e6"))",
            "$ii_outline = \(c("outline"; "99"))",
            "$ii_error = \(c("error"; "ff"))"' "$json" 2>/dev/null | grep -v '= $' > "$tmp" || : > "$tmp"
    else
        : > "$tmp"
    fi

    if ((live_xray)); then
        if ((use_paperlock)); then
            printf '$lock_scrim = rgba(00000000)\n' >> "$tmp"
            : > "$bg_tmp"
        else
            printf '$lock_scrim = rgba(06091038)\n' >> "$tmp"
            cat > "$bg_tmp" <<'EOF'
# Live wallpaper mode (verified zero windows on screen): translucent scrim only.
shape {
    monitor =
    size = 100%, 100%
    color = $lock_scrim
    rounding = 0
    border_size = 0
    halign = center
    valign = center
    zindex = -2
}
EOF
        fi
    else
        local wallpaper=$bg_mode
        if [[ $wallpaper == live ]]; then
            wallpaper=
        elif [[ $wallpaper == /* && -r $wallpaper ]]; then
            :
        elif command -v awww >/dev/null; then
            wallpaper=$(awww query 2>/dev/null | sed -n 's/.*currently displaying: image: //p' | head -n1) || :
        else
            wallpaper=$(jq -r '.background | (.wallpaperPath // "") as $p |
                if ($p | test("\\.(mp4|webm|mkv|avi|mov)$"; "i")) then (.thumbnailPath // "") else $p end' \
                "${XDG_CONFIG_HOME:-$HOME/.config}/illogical-impulse/config.json" 2>/dev/null) || :
        fi
        [[ -n $wallpaper && -r $wallpaper ]] && echo "\$lock_wallpaper = ${wallpaper//#/##}" >> "$tmp"
        printf '$lock_scrim = rgba(00000000)\n' >> "$tmp"
        if ((use_paperlock)); then
            # The first sheet now, the next ones from hyprlock's own timer.
            local sheet
            sheet=$(yamato-paperlock bg 2>/dev/null) || sheet=
            {
                printf 'background {\n    monitor =\n'
                [[ -r $sheet ]] && printf '    path = %s\n' "${sheet//#/##}"
                printf '    color = $blank\n    reload_time = 1\n    reload_cmd = yamato-paperlock bg\n    crossfade_time = 2.5\n}\n'
            } > "$bg_tmp"
        else
            cat > "$bg_tmp" <<'EOF'
background {
    monitor =
    path = $lock_wallpaper
    color = $lock_bg_color
    blur_passes = 2
    blur_size = 4
    brightness = 0.60
    contrast = 1.02
}
EOF
        fi
    fi
    ((use_paperlock)) && printf '$paper_layouts = %s\n' "$(paper_layouts)" >> "$tmp"
    mv -f "$tmp" "$out"
    mv -f "$bg_tmp" "$bg_out"
}

lock_vars || true

# Start cava-run so the audio spectrum and Paperlock's music-loving cat stay live while locked.
yamato-lock-info cava-run &

# Keep Hyprlang from expanding environment prefixes of the native labels.
unset T TI TIM TIME L LA LAY LAYO LAYOU LAYOUT
if ! hyprlock -c "$cfg"; then
    [[ $cfg != "$fallback" && -s $fallback ]] && hyprlock -c "$fallback"
fi
