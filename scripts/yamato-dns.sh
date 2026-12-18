#!/usr/bin/env bash
# DNS of the main NetworkManager connection (the ethernet or Wi-Fi one that holds
# the default route), for the network panel. A VPN or a captive network often
# leaves the system without working DNS; this puts chosen servers back.
#   status            mode=auto|manual, servers=<NM's list>, resolv=<resolv.conf>,
#                     owner=nm|<first comment line of resolv.conf>
#   set auto          servers from DHCP/RA again
#   set IP [IP…]      only these servers (IPv4 and IPv6 may be mixed)
# The change goes in through `nmcli device reapply`, so the link stays up.
set -euo pipefail

# The UUID and device of the main connection.
main_conn() {
    local route_dev uuid type dev first=
    route_dev=$(ip -4 route show default 2>/dev/null | awk '{for (i = 1; i < NF; i++) if ($i == "dev") { print $(i + 1); exit }}')
    while IFS=: read -r uuid type dev; do
        [[ $type == 802-3-ethernet || $type == 802-11-wireless ]] || continue
        if [[ $dev == "$route_dev" ]]; then
            printf '%s %s\n' "$uuid" "$dev"
            return
        fi
        [[ -n $first ]] || first="$uuid $dev"
    done < <(nmcli -t -f UUID,TYPE,DEVICE connection show --active)
    [[ -n $first ]] || { echo "yamato-dns: no active ethernet or Wi-Fi connection" >&2; exit 1; }
    printf '%s\n' "$first"
}

resolv_servers() {
    awk '$1 == "nameserver" { printf "%s%s", sep, $2; sep = " " } END { print "" }' /etc/resolv.conf
}

is_resolved_stub() {
    local target
    target=$(readlink -f /etc/resolv.conf 2>/dev/null || true)
    [[ $target == */systemd/resolve/* ]] && command -v resolvectl >/dev/null 2>&1
}

active_servers() {
    local dev=$1
    if is_resolved_stub; then
        resolvectl dns "$dev" 2>/dev/null | sed -E 's/^[^:]+:[[:space:]]*//' | xargs
    else
        resolv_servers
    fi
}

case ${1:-status} in
status)
    read -r uuid dev < <(main_conn)
    ignore=$(nmcli -g ipv4.ignore-auto-dns connection show "$uuid")
    servers=$(nmcli -g ipv4.dns,ipv6.dns connection show "$uuid" | sed 's/\\:/:/g' | tr ',\n' '  ' | xargs)
    owner=$(head -n 1 /etc/resolv.conf)
    if [[ $owner == *NetworkManager* ]] || is_resolved_stub; then
        owner="nm"
    fi
    printf 'mode=%s\nservers=%s\nresolv=%s\nowner=%s\n' \
        "$([[ $ignore == yes ]] && echo manual || echo auto)" "$servers" "$(active_servers "$dev")" "${owner#\# }"
    ;;
set)
    shift
    (($# > 0)) || { echo "usage: yamato-dns set auto | IP [IP…]" >&2; exit 2; }
    read -r uuid dev < <(main_conn)
    if [[ $1 == auto ]]; then
        nmcli connection modify "$uuid" ipv4.dns "" ipv4.ignore-auto-dns no ipv6.dns "" ipv6.ignore-auto-dns no
    else
        v4=() v6=()
        for ip in "$@"; do
            if [[ $ip =~ ^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$ ]] \
                && ((BASH_REMATCH[1] <= 255 && BASH_REMATCH[2] <= 255 && BASH_REMATCH[3] <= 255 && BASH_REMATCH[4] <= 255)); then
                v4+=("$ip")
            elif [[ $ip == *:* && $ip =~ ^[0-9A-Fa-f:]+$ ]]; then
                v6+=("$ip")
            else
                echo "yamato-dns: not an IP address: $ip" >&2
                exit 2
            fi
        done
        # Ignoring the automatic servers on both families, or the router's
        # (often IPv6 from RA) would still come first.
        nmcli connection modify "$uuid" ipv4.dns "${v4[*]+"${v4[*]}"}" ipv4.ignore-auto-dns yes \
            ipv6.dns "${v6[*]+"${v6[*]}"}" ipv6.ignore-auto-dns yes
    fi
    before=$(active_servers "$dev")
    nmcli device reapply "$dev" >/dev/null
    # NetworkManager updates resolv.conf / systemd-resolved a moment later; the panel reads it next.
    for _ in {1..20}; do
        [[ $(active_servers "$dev") != "$before" ]] && break
        sleep 0.1
    done
    if is_resolved_stub; then
        resolvectl flush-caches >/dev/null 2>&1 || true
    fi
    echo "resolv=$(active_servers "$dev")"
    ;;
*)
    echo "usage: yamato-dns [status | set auto | set IP [IP…]]" >&2
    exit 2
    ;;
esac
