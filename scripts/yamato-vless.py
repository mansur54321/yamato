#!/usr/bin/python3 -I
"""On-demand VLESS for the desktop. NetworkManager owns the temporary TUN."""
import fcntl
import ipaddress
import json
import os
from pathlib import Path
import re
import pwd
import signal
import socket
import struct
import subprocess as sp
import sys
import tomllib
from urllib.parse import parse_qs, unquote, urlparse
import uuid

DEVICE = UNIT = "yamato-vless"
TABLE = 48321
RUN = Path(os.environ["XDG_RUNTIME_DIR"]) / UNIT
DIR = Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config")) / "yamato/vless"


def _language():
    """`language` under [general] in yamato's config.toml, else the locale's."""
    path = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"), "yamato/config.toml")
    try:
        with open(path, "rb") as f:
            lang = tomllib.load(f).get("general", {}).get("language", "")
    except (OSError, ValueError):
        lang = ""
    if not lang or lang == "auto":
        lang = os.environ.get("LC_ALL") or os.environ.get("LC_MESSAGES") or os.environ.get("LANG") or ""
        if lang not in ("", "C", "POSIX") and os.environ.get("LANGUAGE"):
            lang = os.environ["LANGUAGE"].split(":")[0]
    return lang.replace("-", "_").split("_")[0].split(".")[0].lower()


RU = _language() == "ru"


def L(en, ru):
    return ru if RU else en


def run(*args, timeout=12):
    return sp.check_output(args, text=True, stderr=sp.DEVNULL, timeout=timeout).strip()


def nm(*args):
    return run("nmcli", "--wait", "8", *args)


def resolve_ipv4(host):
    try:
        return ipaddress.IPv4Address(host)
    except ValueError:
        infos = socket.getaddrinfo(host, None, socket.AF_INET, socket.SOCK_STREAM)
        if not infos:
            raise ValueError(L("Could not resolve the server address", "Не удалось разрешить адрес сервера"))
        return ipaddress.IPv4Address(infos[0][4][0])


def profile(name):
    if not re.fullmatch(r"[a-zA-Z0-9_-]{1,56}", name):
        raise ValueError(L("Invalid profile name", "Имя профиля недопустимо"))
    path = DIR / (name + ".json")
    if path.is_symlink() or path.stat().st_uid != os.getuid() or path.stat().st_mode & 0o077:
        raise ValueError(L("The profile file must have mode 600", "Для файла профиля нужны права 600"))
    data = json.loads(path.read_bytes())
    outbound, = data["outbounds"]
    server, = outbound["settings"]["vnext"]
    inbound, = data["inbounds"]
    if outbound["protocol"] != "vless" or inbound["protocol"] != "tun" or inbound["settings"]["name"] != DEVICE:
        raise ValueError(L("Unsupported profile", "Неподдерживаемый профиль"))
    run("xray", "run", "-test", "-c", str(path))
    return path, resolve_ipv4(server["address"])


def parse_vless_input(raw):
    text = raw.strip()
    if not text:
        raise ValueError(L("Empty link or config", "Пустая ссылка или конфиг"))
    if text.startswith("{"):
        data = json.loads(text)
        if not isinstance(data, dict) or not data.get("outbounds"):
            raise ValueError(L("Invalid Xray JSON config", "Неверный JSON-конфиг Xray"))
        outbound = data["outbounds"][0]
        if outbound.get("protocol") != "vless":
            raise ValueError(L("Expected an outbound with protocol=vless", "Ожидается outbound с protocol=vless"))
        data["inbounds"] = [{"tag": "tun", "protocol": "tun", "settings": {"name": DEVICE, "MTU": 1500}}]
        data.setdefault("log", {"loglevel": "none"})
        data["outbounds"] = [outbound]
        return data
    if not text.startswith("vless://"):
        raise ValueError(L("Only vless:// links or Xray JSON are supported", "Поддерживаются ссылки vless:// или JSON Xray"))
    u = urlparse(text)
    if u.scheme != "vless" or not u.username or not u.hostname or not u.port:
        raise ValueError(L("Invalid vless:// link", "Неверная ссылка vless://"))
    qs = {k: v[0] for k, v in parse_qs(u.query, keep_blank_values=True).items() if v}
    user = {"id": unquote(u.username), "encryption": qs.get("encryption") or "none"}
    if qs.get("flow"):
        user["flow"] = qs["flow"]
    net = (qs.get("type") or "tcp").lower()
    sec = (qs.get("security") or "none").lower()
    stream = {"network": net, "security": sec}
    if sec == "reality":
        rs = {
            "serverName": qs.get("sni", ""),
            "fingerprint": qs.get("fp") or "chrome",
            "publicKey": qs.get("pbk", ""),
            "shortId": qs.get("sid", ""),
        }
        if qs.get("spx"):
            rs["spiderX"] = qs["spx"]
        stream["realitySettings"] = rs
    elif sec == "tls":
        ts = {}
        if qs.get("sni"):
            ts["serverName"] = qs["sni"]
        if qs.get("fp"):
            ts["fingerprint"] = qs["fp"]
        if qs.get("alpn"):
            ts["alpn"] = [a.strip() for a in qs["alpn"].split(",") if a.strip()]
        if qs.get("allowInsecure") in ("1", "true", "yes"):
            ts["allowInsecure"] = True
        stream["tlsSettings"] = ts
    if net == "ws":
        ws = {"path": qs.get("path", "/")}
        if qs.get("host"):
            ws["headers"] = {"Host": qs["host"]}
        stream["wsSettings"] = ws
    elif net == "grpc":
        grpc = {"serviceName": qs.get("serviceName", "")}
        if qs.get("mode") == "multi":
            grpc["multiMode"] = True
        stream["grpcSettings"] = grpc
    elif net in ("xhttp", "splithttp"):
        xh = {}
        if qs.get("path"):
            xh["path"] = qs["path"]
        if qs.get("host"):
            xh["host"] = qs["host"]
        if qs.get("mode"):
            xh["mode"] = qs["mode"]
        stream["xhttpSettings"] = xh
    elif net == "tcp" and qs.get("headerType") == "http":
        hdr = {"type": "http"}
        if qs.get("host") or qs.get("path"):
            req = {}
            if qs.get("path"):
                req["path"] = [qs["path"]]
            if qs.get("host"):
                req["headers"] = {"Host": [qs["host"]]}
            hdr["request"] = req
        stream["tcpSettings"] = {"header": hdr}
    return {
        "log": {"loglevel": "none"},
        "inbounds": [{"tag": "tun", "protocol": "tun", "settings": {"name": DEVICE, "MTU": 1500}}],
        "outbounds": [{
            "tag": "proxy",
            "protocol": "vless",
            "settings": {"vnext": [{"address": u.hostname, "port": u.port, "users": [user]}]},
            "streamSettings": stream,
        }],
    }


def add_profile(name, input_file):
    if not re.fullmatch(r"[a-zA-Z0-9_-]{1,56}", name):
        raise ValueError(L("Profile name: only Latin letters, digits, _ and -", "Имя профиля: только латиница, цифры, _ и -"))
    DIR.mkdir(parents=True, mode=0o700, exist_ok=True)
    os.chmod(DIR, 0o700)
    dst = DIR / (name + ".json")
    if dst.exists() or dst.is_symlink():
        raise ValueError(L(f"Profile “{name}” already exists", f"Профиль «{name}» уже существует"))
    raw = Path(input_file).read_text(encoding="utf-8")
    data = parse_vless_input(raw)
    tmp = DIR / f".{name}.{os.getpid()}.tmp.json"
    try:
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as fp:
            json.dump(data, fp, indent=2)
            fp.write("\n")
        run("xray", "run", "-test", "-c", str(tmp))
        os.replace(tmp, dst)
    except Exception:
        tmp.unlink(missing_ok=True)
        raise


def delete_profile(name):
    if not re.fullmatch(r"[a-zA-Z0-9_-]{1,56}", name):
        raise ValueError(L("Invalid profile name", "Имя профиля недопустимо"))
    dst = DIR / (name + ".json")
    if not dst.exists() and not dst.is_symlink():
        raise ValueError(L(f"Profile “{name}” not found", f"Профиль «{name}» не найден"))
    state = RUN / "connection"
    if state.exists() and len(state.read_text().splitlines()) >= 2 and state.read_text().splitlines()[1] == name:
        run("systemctl", "--user", "stop", UNIT)
        clean()
    dst.unlink()


def connection_id(name):
    return f"Yamato VLESS {name}"


def clean():
    state = RUN / "connection"
    if not state.is_file():
        return
    ident, name = state.read_text().splitlines()
    # Never remove a different connection, even if its interface name matches.
    if ident in nm("-g", "UUID", "connection", "show").splitlines():
        actual = nm("-g", "connection.id", "connection", "show", "uuid", ident)
        if actual != connection_id(name):
            raise ValueError(L("The identifier is used by another connection", "Идентификатор занят другим подключением"))
        nm("connection", "delete", "uuid", ident)
    state.unlink(missing_ok=True)


def ipv6_enabled():
    try:
        return Path("/proc/sys/net/ipv6/conf/all/disable_ipv6").read_text().strip() == "0"
    except OSError:
        return False


def routing(endpoint, use_v6):
    # Prefer existing specific routes (LAN and WireGuard). Preserve kernel
    # UDP sockets used by WireGuard, the server uplink and forwarded traffic.
    args = []
    families = [
        (4, "0.0.0.0/1,128.0.0.0/1", "198.18.218.1/32",
         [f"{endpoint}/32", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16",
          "100.64.0.0/10", "169.254.0.0/16", "224.0.0.0/4", "255.255.255.255/32"]),
    ]
    if use_v6:
        families.append((6, "::/1,8000::/1", "fd44:4475:a:7c14::1/128", ["fc00::/7", "fe80::/10", "ff00::/8"]))
    for version, routes, tun_src, local in families:
        rules = ["priority 32600 table 254 suppress_prefixlength 0",
                 "priority 32601 ipproto 17 uidrange 0-0 table 254"]
        rules.extend(f"priority {i} to {addr} table 254" for i, addr in enumerate(local, 32602))
        rules.append(f"priority 32610 iif lo table {TABLE}")
        # Ensure strict rp_filter=1 reverse-path checks for replies to the TUN address match TABLE.
        rules.append(f"priority 32611 from {tun_src} table {TABLE}")
        args.extend([f"ipv{version}.routes", routes, f"ipv{version}.routing-rules", ",".join(rules)])
    return args


def start(name):
    path, endpoint = profile(name)
    use_v6 = ipv6_enabled()
    clean()
    for family in ("-4", "-6"):
        rules = json.loads(run("ip", "-j", family, "rule"))
        if any(32600 <= r["priority"] <= 32611 or str(r.get("table")) == str(TABLE) for r in rules):
            raise ValueError(L("The routing table is already in use", "Таблица маршрутизации уже используется"))
        if any(str(r.get("table")) == str(TABLE) for r in json.loads(run("ip", "-j", family, "route", "show", "table", "all"))):
            raise ValueError(L("The routing table is occupied", "Таблица маршрутизации занята"))
    if Path("/sys/class/net", DEVICE).exists():
        raise ValueError(L("The interface is already in use", "Интерфейс уже используется"))
    ident = str(uuid.uuid4())
    (RUN / "connection").write_text(f"{ident}\n{name}\n")
    v6_args = (
        ["ipv6.method", "manual", "ipv6.addresses", "fd44:4475:a:7c14::1/126",
         "ipv6.never-default", "yes", "ipv6.route-table", str(TABLE)]
        if use_v6 else ["ipv6.method", "disabled"]
    )
    nm("connection", "add", "save", "no", "type", "tun", "mode", "tun", "owner", str(os.getuid()),
       "ifname", DEVICE, "con-name", connection_id(name), "connection.uuid", ident,
       "connection.autoconnect", "no", "connection.permissions", "user:" + pwd.getpwuid(os.getuid()).pw_name,
       "ipv4.method", "manual", "ipv4.addresses", "198.18.218.1/30",
       "ipv4.never-default", "yes", "ipv4.route-table", str(TABLE),
       *v6_args)
    nm("connection", "up", "uuid", ident)
    # TUNSETIFF on the interface owned by this user. Xray stays unprivileged.
    with open("/dev/net/tun", "r+b", buffering=0) as tun:
        fcntl.ioctl(tun.fileno(), 0x400454ca, struct.pack("16sH", DEVICE.encode(), 0x1001))
        env = dict(os.environ, XRAY_TUN_FD=str(tun.fileno()))
        env.pop("NOTIFY_SOCKET", None)
        xray = sp.Popen(["xray", "run", "-c", str(path)], env=env,
                        pass_fds=[tun.fileno()], stdout=sp.DEVNULL, stderr=sp.DEVNULL)
    try:
        try:
            xray.wait(timeout=0.38)
        except sp.TimeoutExpired:
            pass
        if xray.poll() is not None:
            raise ValueError(L("Xray did not start", "Xray не запустился"))
        nm("device", "modify", DEVICE, *routing(endpoint, use_v6))
        probes = ("1.1.1.1", "2606:4700:4700::1111") if use_v6 else ("1.1.1.1",)
        for addr in probes:
            route = json.loads(run("ip", "-j", "route", "get", addr, "ipproto", "6"))
            if xray.poll() is not None or route[0]["dev"] != DEVICE:
                raise ValueError(L("The tunnel did not take the route", "Туннель не принял маршрут"))
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as client:
            client.sendto(b"READY=1", os.environ["NOTIFY_SOCKET"].replace("@", "\0", 1))
        return xray.wait()
    finally:
        if xray.poll() is None:
            xray.terminate()
            xray.wait(timeout=3)


def main(cmd, name="", extra=""):
    os.umask(0o077)
    RUN.mkdir(mode=0o700, exist_ok=True)
    if cmd == "cleanup":
        clean()
        return
    if cmd == "add":
        add_profile(name, extra)
        return
    if cmd == "delete":
        with (RUN / "change.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            delete_profile(name)
        return
    if cmd == "run":
        signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
        try:
            return start(name)
        finally:
            clean()
    if cmd not in ("up", "down"):
        raise ValueError(L("Expected up, down, add or delete", "Ожидается up, down, add или delete"))
    with (RUN / "change.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if cmd == "up":
            profile(name)
        state = RUN / "connection"
        if state.exists():
            if cmd == "down" and state.read_text().splitlines()[1] != name:
                return
            run("systemctl", "--user", "stop", UNIT)
            clean()
        if cmd == "up":
            tool = str(Path(__file__).resolve())
            run("systemd-run", "--user", "--quiet", "--collect", "--service-type=notify",
                "--unit=" + UNIT, "-p", "TimeoutStartSec=25", "-p", "TimeoutStopSec=14",
                "-p", "KillMode=mixed", "-p", "ExecStopPost=" + tool + " cleanup",
                tool, "run", name, timeout=30)


if __name__ == "__main__":
    try:
        sys.exit(main(*sys.argv[1:]))
    except ValueError as err:
        sys.exit(str(err))
    except (OSError, KeyError, sp.SubprocessError, IndexError, TypeError):
        sys.exit(L("The VLESS operation failed. Check NetworkManager and Xray.",
                   "Не удалось выполнить операцию VLESS. Проверь NetworkManager и Xray."))
