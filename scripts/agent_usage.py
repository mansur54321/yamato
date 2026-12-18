"""Seven local calendar days of agent activity. Only counters leave the collector."""

import datetime as dt
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import stat
import tempfile
import time
import tomllib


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


def local_day(stamp):
    if isinstance(stamp, str):
        stamp = dt.datetime.fromisoformat(stamp.replace("Z", "+00:00")).timestamp()
    return dt.date.fromtimestamp(stamp).isoformat()


def count(value):
    return value if type(value) is int and 0 <= value < 2**64 else 0


def digest(key):
    return hashlib.blake2s(key, digest_size=12).hexdigest()


def read_cache(path):
    try:
        data = json.loads(path.read_bytes())
        if isinstance(data.get("files"), dict) and data.get("zone") == [time.timezone, time.altzone, *time.tzname]:
            return data["files"]
    except (OSError, ValueError, KeyError, AttributeError):
        pass
    return {}


def write_cache(path, files):
    # No paths, messages, conversation names or raw identifiers in the cache.
    data = {"zone": [time.timezone, time.altzone, *time.tzname], "files": files}
    tmp = None
    try:
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False, mode="w") as fp:
            tmp = Path(fp.name)
            json.dump(data, fp, separators=(",", ":"))
        tmp.replace(path)
    except OSError:
        if tmp:
            try:
                tmp.unlink(missing_ok=True)
            except OSError:
                pass


def codex_event(line, state, days):
    if b"token_count" not in line[:256]:
        return
    event = json.loads(line)
    payload = event.get("payload")
    if event.get("type") != "event_msg" or payload.get("type") != "token_count":
        return
    info = payload.get("info") or {}
    total = (info.get("total_token_usage") or {}).get("output_tokens")
    last = (info.get("last_token_usage") or {}).get("output_tokens")
    prev = state.get("last")
    # Token reports can repeat verbatim. A new log can start mid-session
    # with a non-zero baseline, so prefer the first individual increment.
    if total is None:
        amount = count(last)
        if prev is not None:
            state["last"] = prev + amount
    else:
        if type(total) is not int or total < 0:
            return
        amount = total - prev if prev is not None and total >= prev else count(last if last is not None else total)
        state["last"] = total
    day = local_day(event["timestamp"])
    if day in days and amount:
        daily = state["daily"]
        daily[day] = daily.get(day, 0) + amount


def claude_event(line, state, days):
    # A Claude message can contain a large block. In the native format the
    # message id and usage are on opposite sides of it. Skip the block itself.
    if line.find(b'"assistant"', 0, 1024) < 0 and line.find(b'"assistant"', -2048) < 0:
        return
    # A long-lived session may predate this week by months. Its native records
    # end with the event timestamp. Skip older records before decoding them.
    pos = line.rfind(b'"timestamp":"', -2048)
    if pos >= 0:
        stamp = line[pos + 13:pos + 48].split(b'"', 1)[0]
        if stamp.endswith(b"Z") and local_day(stamp.decode("ascii")) not in days:
            return
    start = line.find(b'"content":[', 0, 1024)
    if start >= 0:
        end = line.rfind(b'],"container":')
        if end > start:
            line = line[:start] + b'"content":[' + line[end:]
    event = json.loads(line)
    if event.get("type") != "assistant":
        return
    msg = event["message"]
    amount = count(msg["usage"].get("output_tokens"))
    day = local_day(event["timestamp"])
    if not amount or day not in days:
        return
    message_id = msg.get("id") or event.get("uuid")
    request_id = event.get("requestId")
    if not message_id and not request_id:
        return
    key = digest(f"{message_id}\0{request_id}".encode())
    # A single request is repeated for every content block and occasionally
    # copied into another log. Keep its largest usage and earliest timestamp.
    records = state["answers"]
    earlier = records.get(key)
    records[key] = [min(day, earlier[0]), max(amount, earlier[1])] if earlier else [day, amount]


def read_log(path, entry, event, days):
    with path.open("rb", buffering=1024 * 1024) as fp:
        st = os.fstat(fp.fileno())
        offset = entry.get("offset", 0)
        if offset and st.st_size >= offset:
            fp.seek(max(0, offset - 96))
            if digest(fp.read(min(96, offset))) != entry.get("tail"):
                offset = 0
        else:
            offset = 0
        if not offset:
            entry = {"daily": {}, "answers": {}}
        else:
            entry = dict(entry)
        fp.seek(offset)
        for line in fp:
            if offset + len(line) > st.st_size:
                break
            if not line.endswith(b"\n"):
                # Also accept an exported log with no final newline.
                try:
                    json.loads(line)
                except (ValueError, RecursionError):
                    break
            offset += len(line)
            try:
                event(line, entry, days)
            except (AttributeError, KeyError, TypeError, ValueError, OSError, OverflowError, RecursionError):
                continue
        fp.seek(max(0, offset - 96))
        entry.update(offset=offset, size=st.st_size, mtime=st.st_mtime_ns, tail=digest(fp.read(min(96, offset))))
    return entry


def from_logs(root, event, days, since, cache, fresh):
    if not root.is_dir():
        return None
    totals = dict.fromkeys(days, 0)
    answers = {}
    for path in root.rglob("*.jsonl"):
        try:
            st = path.lstat()
            if not stat.S_ISREG(st.st_mode) or st.st_mtime < since:
                continue
            key = f"{event.__name__}:{st.st_dev}:{st.st_ino}"
            if key in fresh:
                continue
            entry = cache.get(key, {})
            if not isinstance(entry, dict) or not all(isinstance(entry.get(k), dict) for k in ("daily", "answers")):
                entry = {}
            if entry.get("mtime") != st.st_mtime_ns or entry.get("size") != st.st_size:
                if st.st_size <= entry.get("size", 0):
                    entry = {}
                entry = read_log(path, entry, event, days)
        except OSError:
            continue
        if any(day not in totals for day in entry["daily"]) or any(
            day not in totals for day, _ in entry["answers"].values()
        ):
            entry = dict(entry)
            entry["daily"] = {d: n for d, n in entry["daily"].items() if d in totals}
            entry["answers"] = {k: v for k, v in entry["answers"].items() if v[0] in totals}
        fresh[key] = entry
        for day, amount in entry["daily"].items():
            if day in totals:
                totals[day] += amount
        for key, (day, amount) in entry["answers"].items():
            if day not in totals:
                continue
            old = answers.get(key)
            answers[key] = (min(old[0], day), max(old[1], amount)) if old else (day, amount)
    for day, amount in answers.values():
        totals[day] += amount
    return list(totals.values())


def connect(path):
    # Read through the WAL when present. For closed databases avoid creating
    # auxiliary -shm and -wal files solely to display the dashboard.
    flags = "?mode=ro" if Path(str(path) + "-wal").exists() else "?mode=ro&immutable=1"
    db = sqlite3.connect(path.as_uri() + flags, uri=True, timeout=0.25)
    db.execute("PRAGMA query_only=ON")
    db.execute("PRAGMA trusted_schema=OFF")
    return db


def opencode(path, days, since, until):
    if not path.is_file():
        return None
    totals = dict.fromkeys(days, 0)
    seen = set()
    with closing(connect(path)) as db:
        tables = {row[0] for row in db.execute("SELECT name FROM sqlite_schema WHERE type IN ('view','table')")}
        if not ({"session_message", "message"} & tables):
            return None
        for table, parent in (("session_message", "session_v2"), ("message", "session")):
            if table not in tables:
                continue
            # Current clients index time_created directly. Older clients only
            # index (session_id, time_created). Avoid a full transcript scan.
            timed = db.execute(
                "SELECT 1 FROM pragma_index_list(?) AS i JOIN pragma_index_info(i.name) AS k "
                "WHERE k.seqno=0 AND k.name='time_created' LIMIT 1", (table,)
            ).fetchone()
            if timed:
                source = table + " AS m WHERE "
            elif parent in tables:
                source = (parent + " AS s CROSS JOIN " + table + " AS m "
                          "WHERE s.time_updated >= :start AND m.session_id=s.id AND ")
            else:
                return None
            role = "m.type" if table == "session_message" else "json_extract(m.data, '$.role')"
            query = ("SELECT m.id, m.time_created, json_extract(m.data, '$.tokens.output') FROM "
                     + source + "m.time_created >= :start AND m.time_created < :stop "
                     "AND json_valid(m.data) AND " + role + " = 'assistant'")
            for mid, stamp, amount in db.execute(query, {"start": since * 1000, "stop": until * 1000}):
                if mid not in seen and count(amount):
                    totals[local_day(stamp / 1000)] += amount
                    seen.add(mid)
        return list(totals.values())


def hermes(path, days, since, until):
    if not path.is_file():
        return None
    totals = dict.fromkeys(days, 0)
    with closing(connect(path)) as db:
        for stamp, amount in db.execute(
            "SELECT started_at, output_tokens FROM sessions WHERE started_at >= ? AND started_at < ?",
            (since, until),
        ):
            totals[local_day(stamp)] += count(amount)
        return list(totals.values())


def proto_numbers(blob, wanted):
    # Only look at the requested protobuf fields. A memoryview skips text,
    # headers and tool arguments without decoding or copying them.
    view = memoryview(blob)
    pos = 0

    def varint():
        nonlocal pos
        value = 0
        for shift in range(0, 64, 7):
            byte = view[pos]
            pos += 1
            value |= (byte & 127) << shift
            if byte < 128:
                return value
        raise ValueError("invalid varint")

    result = {}
    while pos < len(view):
        field, wire = divmod(varint(), 8)
        if not field:
            raise ValueError("invalid field")
        if wire == 0:
            value = varint()
        elif wire == 2:
            size = varint()
            value = view[pos:pos + size] if field in wanted else None
            pos += size
        elif wire in (1, 5):
            pos += 8 if wire == 1 else 4
            value = None
        else:
            raise ValueError("invalid wire type")
        if pos > len(view):
            raise ValueError("truncated field")
        if field in wanted:
            result[field] = value
    return result


ANTIGRAVITY = ("antigravity", "antigravity-cli", "antigravity-ide")


def antigravity_tokens(home, days, since):
    # CortexStepMetadata: created_at=1, model_usage=9. ModelUsageStats:
    # output_tokens=3 already includes thinking and response. gen_metadata
    # repeats the same requests; never add those a second time.
    answers = {}
    for client in ANTIGRAVITY:
        for path in (home / ".gemini" / client / "conversations").glob("*.db"):
            try:
                wal = path.with_name(path.name + "-wal")
                if path.is_symlink() or (path.stat().st_mtime < since and
                                         (not wal.exists() or wal.stat().st_mtime < since)):
                    continue
                with closing(connect(path)) as db:
                    for idx, meta in db.execute("SELECT idx, metadata FROM steps WHERE metadata IS NOT NULL"):
                        try:
                            step = proto_numbers(meta, (1, 9))
                            if 9 not in step:
                                continue
                            timestamp = proto_numbers(step[1], (1,))[1]
                            day = local_day(timestamp)
                            if day not in days:
                                continue
                            usage = proto_numbers(step[9], (3, 7, 11, 12))
                            amount = count(usage.get(3))
                            if not amount:
                                continue
                            ident = usage.get(11) or usage.get(7) or usage.get(12)
                            key = digest(ident) if ident else (path.stem, idx)
                        except (KeyError, IndexError, ValueError, TypeError, OverflowError, OSError):
                            continue
                        old = answers.get(key)
                        answers[key] = (min(old[0], day), max(old[1], amount)) if old else (day, amount)
            except (sqlite3.Error, OSError):
                continue
    if not answers:
        return None
    totals = dict.fromkeys(days, 0)
    for day, amount in answers.values():
        totals[day] += amount
    return list(totals.values())


def antigravity(home, days):
    seen = {}
    found = False
    for client in ANTIGRAVITY:
        path = home / ".gemini" / client / "conversation_summaries.db"
        if not path.is_file():
            continue
        try:
            with closing(connect(path)) as db:
                for cid, stamp in db.execute("SELECT conversation_id, last_modified_time FROM conversation_summaries"):
                    if not cid or not stamp or str(stamp).startswith("0001-"):
                        continue
                    try:
                        day = local_day(stamp)
                    except (ValueError, TypeError, OverflowError, OSError):
                        continue
                    seen[cid] = max(day, seen.get(cid, day))
                found = True
        except sqlite3.Error:
            continue
    return [list(seen.values()).count(day) for day in days] if found else None


def collect(home, cache_root, today):
    dates = [today + dt.timedelta(days=i) for i in range(-6, 1)]
    days = [d.isoformat() for d in dates]
    since = int(dt.datetime.combine(dates[0], dt.time()).timestamp())
    until = int(dt.datetime.combine(today + dt.timedelta(days=1), dt.time()).timestamp())
    path = cache_root / "yamato" / "agent-usage-v1.json"
    cache = read_cache(path)
    fresh = {}
    agents = []

    def add(name, unit, note, fn, *args):
        try:
            values = fn(*args)
        except (OSError, sqlite3.Error, ValueError, KeyError, TypeError, AttributeError, OverflowError):
            values = None
        if values is None:
            unit, values, note = "unavailable", [0] * 7, L("Source unavailable.", "Источник недоступен.")
        agents.append(dict(name=name, unit=unit, values=values, note=note))

    add("Codex", "tokens",
        L("Output tokens from the daily increments of the Codex counter.",
          "Выходные токены по приращениям счётчика Codex за день."),
        from_logs, home / ".codex/sessions", codex_event, days, since, cache, fresh)
    add("Claude Code", "tokens",
        L("Claude Code output tokens. Repeated blocks of one reply are counted once.",
          "Выходные токены Claude Code. Повторные блоки одного ответа учтены один раз."),
        from_logs, home / ".claude/projects", claude_event, days, since, cache, fresh)
    add("OpenCode", "tokens",
        L("Output tokens of OpenCode replies, without a separate reasoning counter.",
          "Выходные токены ответов OpenCode без отдельного счётчика рассуждений."),
        opencode, home / ".local/share/opencode/opencode.db", days, since, until)
    tokens = antigravity_tokens(home, days, since)
    if tokens is None:
        add("Antigravity", "sessions",
            L("Only conversations are available for this week, by date of last activity.",
              "За эту неделю доступны только диалоги по дате последней активности."),
            antigravity, home, days)
    else:
        agents.append(dict(name="Antigravity", unit="tokens", values=tokens,
                           note=L("Antigravity output tokens from steps with metrics, including reasoning.",
                                  "Выходные токены Antigravity по шагам с метриками, включая рассуждения.")))
    add("Hermes", "tokens",
        L("Hermes output tokens for a whole session count toward the day it started.",
          "Выходные токены Hermes за всю сессию относятся ко дню её начала."),
        hermes, home / ".hermes/state.db", days, since, until)
    if fresh and fresh != cache:
        write_cache(path, fresh)
    return {"days": days, "agents": agents}


if __name__ == "__main__":
    root = Path.home()
    cache_dir = Path(os.getenv("XDG_CACHE_HOME") or root / ".cache")
    print(json.dumps(collect(root, cache_dir, dt.date.today()), ensure_ascii=False))
