#!/usr/bin/env bash
# Manages systemd wg-quick@<name>.service profiles for yamato's VPN panel.
#   yamato-wg-profile add <name> <conf_file> [--autostart]
#   yamato-wg-profile delete <name>
set -euo pipefail
# shellcheck source=scripts/i18n.sh
. "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/i18n.sh" 2>/dev/null || L() { printf '%s' "$1"; }

SELF=$(readlink -f -- "$0")
META_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/yamato/wg-meta"

die() {
    printf '%s\n' "$1" >&2
    exit 1
}

valid_name() {
    [[ "$1" =~ ^[A-Za-z0-9._-]{1,15}$ && "$1" != "." && "$1" != ".." ]]
}

if [[ "${1:-}" == "--root-add" ]]; then
    [[ $EUID -eq 0 ]] || die "$(L "Root privileges are required" "Требуются права root")"
    name=${2:-}
    src=${3:-}
    autostart=${4:-0}
    # pkexec drops HOME, so the caller hands its interface language over.
    [[ ${5:-} =~ ^[a-z]{2,3}$ ]] && YAMATO_LANG=$5
    valid_name "$name" || die "$(L "Profile name: 1–15 characters (Latin letters, digits, . _ -)" "Имя профиля: 1–15 символов (латиница, цифры, . _ -)")"
    [[ -f "$src" && ! -L "$src" ]] || die "$(L "Config file not found" "Файл конфига не найден")"
    dst="/etc/wireguard/${name}.conf"
    # shellcheck disable=SC1111
    [[ ! -e "$dst" && ! -L "$dst" ]] || die "$(L "Profile “${name}” already exists" "Профиль «${name}» уже существует")"

    install -d -m 0700 -o root -g root /etc/wireguard
    install -m 0600 -o root -g root -- "$src" "$dst"

    if ! wg-quick strip "$dst" >/dev/null 2>&1; then
        rm -f -- "$dst"
        die "$(L "WireGuard config syntax error" "Ошибка синтаксиса WireGuard-конфига")"
    fi

    if [[ "$autostart" == "1" ]]; then
        systemctl enable "wg-quick@${name}.service" >/dev/null
    else
        install -d -m 0755 /etc/systemd/system/wg-quick.target.wants
        ln -sfn /usr/lib/systemd/system/wg-quick@.service \
            "/etc/systemd/system/wg-quick.target.wants/wg-quick@${name}.service"
        systemctl daemon-reload
    fi
    exit 0
fi

if [[ "${1:-}" == "--root-delete" ]]; then
    [[ $EUID -eq 0 ]] || die "$(L "Root privileges are required" "Требуются права root")"
    name=${2:-}
    [[ ${3:-} =~ ^[a-z]{2,3}$ ]] && YAMATO_LANG=$3
    valid_name "$name" || die "$(L "Invalid profile name" "Недопустимое имя профиля")"
    unit="wg-quick@${name}.service"
    systemctl disable --now "$unit" >/dev/null 2>&1 || true
    rm -f -- \
        "/etc/systemd/system/multi-user.target.wants/${unit}" \
        "/etc/systemd/system/wg-quick.target.wants/${unit}" \
        "/etc/wireguard/${name}.conf" \
        "/etc/wireguard/${name}.postup.rules" \
        "/etc/wireguard/${name}.postup.rules".bak.* \
        "/etc/wireguard/${name}.postdown.rules" \
        "/etc/wireguard/${name}.postdown.rules".bak.*
    systemctl daemon-reload
    exit 0
fi

cmd=${1:-}
case "$cmd" in
    add)
        name=${2:-}
        src=${3:-}
        autostart=0
        [[ "${4:-}" == "--autostart" ]] && autostart=1
        valid_name "$name" || die "$(L "Profile name: 1–15 characters (Latin letters, digits, . _ -)" "Имя профиля: 1–15 символов (латиница, цифры, . _ -)")"
        [[ -f "$src" && ! -L "$src" ]] || die "$(L "Config file not found" "Файл конфига не найден")"
        grep -qi '^\[Interface\]' "$src" || die "$(L "The config has no [Interface] section" "В конфиге нет секции [Interface]")"
        grep -qi '^\[Peer\]' "$src" || die "$(L "The config has no [Peer] section" "В конфиге нет секции [Peer]")"

        # Parse non-secret metadata before root consumes the temp file.
        meta=$(python3 - "$src" <<'PY'
import json, re, sys
text = open(sys.argv[1], encoding="utf-8", errors="replace").read()
addr, ep, allowed = [], [], []
for line in text.splitlines():
    line = line.split("#", 1)[0].strip()
    if "=" not in line:
        continue
    k, v = (x.strip() for x in line.split("=", 1))
    kl = k.lower()
    if kl == "address":
        addr.append(v)
    elif kl == "endpoint":
        ep.append(v)
    elif kl == "allowedips":
        allowed.extend(x.strip() for x in v.split(",") if x.strip())
is_global = any(a in ("0.0.0.0/0", "::/0") for a in allowed)
print(json.dumps({
    "scope": "global" if is_global else "local",
    "address": ", ".join(addr),
    "endpoint": ", ".join(ep),
    "allowed_ips": ", ".join(allowed),
}, ensure_ascii=False))
PY
)
        pkexec "$SELF" --root-add "$name" "$src" "$autostart" "${YAMATO_LANG:-}"
        mkdir -p -m 0700 "$META_DIR"
        printf '%s\n' "$meta" > "${META_DIR}/${name}.json"
        chmod 0600 "${META_DIR}/${name}.json"
        ;;
    delete)
        name=${2:-}
        valid_name "$name" || die "$(L "Invalid profile name" "Недопустимое имя профиля")"
        pkexec "$SELF" --root-delete "$name" "${YAMATO_LANG:-}"
        rm -f -- "${META_DIR}/${name}.json"
        ;;
    *)
        die "$(L "Usage: yamato-wg-profile <add NAME FILE [--autostart]|delete NAME>" "Использование: yamato-wg-profile <add NAME FILE [--autostart]|delete NAME>")"
        ;;
esac
