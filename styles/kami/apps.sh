#!/usr/bin/env bash
# Dresses the other apps in kami (or, called through yoru's link, in its night
# version). `apps.sh on` saves the current look, then puts on paper: adw-gtk3 +
# gtk.css for GTK, the style's colour scheme for Qt/KDE, its grey icon theme,
# prefer-light or prefer-dark (browsers, Electron, libadwaita follow it), the
# kami theme for opencode and Claude Code's palette-only theme. `apps.sh off`
# puts the saved look back. The on-style hook calls it once you uncomment the
# lines there. The style directory's apps.env names its pieces.
set -u
here=$(dirname "${BASH_SOURCE[0]}")
cfg=${XDG_CONFIG_HOME:-$HOME/.config}
saved=${XDG_STATE_HOME:-$HOME/.local/state}/yamato/kami-apps
iface=org.gnome.desktop.interface
keys=(gtk-theme color-scheme icon-theme)
oc_cli=$cfg/opencode/cli.json
oc_kv=${XDG_STATE_HOME:-$HOME/.local/state}/opencode/kv.json
cc=$HOME/.claude.json

# jset FILE FILTER VALUE: set a JSON string atomically in place, if the file is there.
jset() {
    [[ -f $1 ]] || return 0
    local tmp
    tmp=$(mktemp "${1}.tmp.XXXXXX") && jq --arg v "$3" "$2 = \$v" "$1" > "$tmp" && mv -f "$tmp" "$1" || rm -f "${tmp:-}"
}

# jdel FILE PATH: drop a key atomically in place, if the file is there.
jdel() {
    [[ -f $1 ]] || return 0
    local tmp
    tmp=$(mktemp "${1}.tmp.XXXXXX") && jq "del($2)" "$1" > "$tmp" && mv -f "$tmp" "$1" || rm -f "${tmp:-}"
}

# One at a time: styles switched in quick succession start `on` and `off` together,
# and an `off` that reads a half-written save puts back nothing.
mkdir -p "${saved%/*}"
exec 9> "$saved.lock"
flock 9

case ${1:-} in
on)
    # shellcheck source=apps.env
    . "$here/apps.env"
    if [[ ! -d $saved ]]; then
        mkdir -p "$saved"
        for v in 3 4; do
            [[ -f $cfg/gtk-$v.0/gtk.css ]] && cp "$cfg/gtk-$v.0/gtk.css" "$saved/gtk-$v.css"
        done
        for k in "${keys[@]}"; do gsettings get $iface "$k" > "$saved/$k"; done
        kreadconfig6 --file kdeglobals --group General --key ColorScheme > "$saved/kde-scheme"
        kreadconfig6 --file kdeglobals --group Icons --key Theme > "$saved/kde-icons"
    fi
    # Saved on their own, so a look saved before opencode was dressed gets them too.
    [[ -f $oc_cli && ! -e $saved/opencode-cli ]] && jq -r '.theme.name // empty' "$oc_cli" > "$saved/opencode-cli"
    [[ -f $oc_kv && ! -e $saved/opencode-kv ]] && jq -r '.theme // empty' "$oc_kv" > "$saved/opencode-kv"
    [[ -f $cc && ! -e $saved/claude ]] && jq -r '.theme // empty' "$cc" > "$saved/claude"
    for v in 3 4; do
        mkdir -p "$cfg/gtk-$v.0"
        cp "$here/gtk.css" "$cfg/gtk-$v.0/gtk.css"
    done
    [[ -d ~/.local/share/icons/$ICONS || -d /usr/share/icons/$ICONS ]] || ICONS=$ICONS_FALLBACK
    gsettings set $iface gtk-theme "$GTK_THEME"
    gsettings set $iface color-scheme "$COLOR_SCHEME"
    gsettings set $iface icon-theme "$ICONS"
    mkdir -p ~/.local/share/color-schemes
    cp "$here/$QT_SCHEME.colors" ~/.local/share/color-schemes/
    QT_QPA_PLATFORM=offscreen plasma-apply-colorscheme "$QT_SCHEME" >/dev/null
    kwriteconfig6 --file kdeglobals --group Icons --key Theme "$ICONS"
    mkdir -p "$cfg/opencode/themes"
    cp "$here/opencode.json" "$cfg/opencode/themes/kami.json"
    jset "$oc_cli" .theme.name kami
    jset "$oc_kv" .theme kami
    jset "$cc" .theme "$CLAUDE_THEME"
    ;;
off)
    [[ -d $saved ]] || exit 0
    for v in 3 4; do
        if [[ -f $saved/gtk-$v.css ]]; then
            cp "$saved/gtk-$v.css" "$cfg/gtk-$v.0/gtk.css"
        else
            rm -f "$cfg/gtk-$v.0/gtk.css"
        fi
    done
    for k in "${keys[@]}"; do
        v=$(cat "$saved/$k" 2>/dev/null)
        # No saved value is no theme to set: an empty icon-theme leaves every app
        # with "image missing" for an icon.
        if [[ -z $v || $v == "''" ]]; then
            gsettings reset $iface "$k"
        else
            gsettings set $iface "$k" "$v"
        fi
    done
    QT_QPA_PLATFORM=offscreen plasma-apply-colorscheme "$(<"$saved/kde-scheme")" >/dev/null
    kwriteconfig6 --file kdeglobals --group Icons --key Theme "$(<"$saved/kde-icons")"
    [[ -s $saved/opencode-cli ]] && jset "$oc_cli" .theme.name "$(<"$saved/opencode-cli")"
    [[ -s $saved/opencode-kv ]] && jset "$oc_kv" .theme "$(<"$saved/opencode-kv")"
    if [[ -s $saved/claude ]]; then
        jset "$cc" .theme "$(<"$saved/claude")"
    elif [[ -e $saved/claude ]]; then
        jdel "$cc" .theme
    fi
    rm -r "$saved"
    ;;
*)
    echo "usage: apps.sh on|off" >&2
    exit 2
    ;;
esac
