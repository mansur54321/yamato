# Interface language for the yamato-* scripts. Sourced, not run:
#
#   . "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }
#   notify-send "$(L "Text copied" "Текст скопирован")"
#
# `L ENGLISH RUSSIAN` prints the text in the interface language. As in the shell,
# `language` under `[general]` in ~/.config/yamato/config.toml names it, and
# without it the locale decides. The language is worked out once per script.

yamato_lang() {
    local cfg=${XDG_CONFIG_HOME:-$HOME/.config}/yamato/config.toml lang=
    if [[ -r $cfg ]]; then
        lang=$(sed -n '/^\[general\]/,/^\[/{s/^[[:space:]]*language[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p}' "$cfg" | head -n 1)
    fi
    if [[ -z $lang || $lang == auto ]]; then
        lang=${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}
        case $lang in
            '' | C | POSIX) lang= ;;
            *) [[ -n ${LANGUAGE:-} ]] && lang=${LANGUAGE%%:*} ;;
        esac
    fi
    lang=${lang%%[_.@-]*}
    printf '%s' "${lang,,}"
}

YAMATO_LANG=$(yamato_lang)

L() {
    if [[ $YAMATO_LANG == ru && -n ${2:-} ]]; then
        printf '%s' "$2"
    else
        printf '%s' "$1"
    fi
}
