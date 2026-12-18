import datetime as dt
import json
import os
from pathlib import Path
import sqlite3
import sys
from tempfile import TemporaryDirectory
import time
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import agent_usage as usage


TODAY = dt.date(2026, 5, 10)
BEFORE = "2026-05-09T18:59:59Z"
AFTER = "2026-05-09T19:00:01Z"


def codex(total, last, stamp=AFTER):
    return {"timestamp": stamp, "type": "event_msg", "payload": {"type": "token_count", "info": {
        "total_token_usage": {"output_tokens": total, "reasoning_output_tokens": 12, "input_tokens": 10000},
        "last_token_usage": {"output_tokens": last},
    }}}


def claude(mid, amount, stamp=AFTER):
    return {"type": "assistant", "message": {
        "id": mid, "content": [{"text": "not persisted"}], "container": None,
        "usage": {"output_tokens": amount, "cache_read_input_tokens": 5000},
    }, "requestId": "private-id", "timestamp": stamp}


def append(path, *objects):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a", encoding="utf-8") as fp:
        for obj in objects:
            fp.write(json.dumps(obj, separators=(",", ":")) + "\n")
    # Keep fixed fixtures independent of the wall clock.
    stamp = dt.datetime.combine(TODAY, dt.time(12)).timestamp()
    os.utime(path, (stamp, stamp))


class AgentUsage(unittest.TestCase):
    def setUp(self):
        sandbox = TemporaryDirectory()
        self.addCleanup(sandbox.cleanup)
        self.home = Path(sandbox.name)
        self.cache = self.home / "cache"
        previous = os.environ.get("TZ")
        def restore():
            if previous is None:
                os.environ.pop("TZ", None)
            else:
                os.environ["TZ"] = previous
            time.tzset()
        self.addCleanup(restore)
        os.environ["TZ"] = "UTC-5"
        time.tzset()

    def read(self, day=TODAY):
        result = usage.collect(self.home, self.cache, day)
        self.assertEqual(len(result["days"]), 7)
        self.assertEqual(result["days"][-1], day.isoformat())
        self.assertEqual(len(result["agents"]), 5)
        for row in result["agents"]:
            self.assertEqual(len(row["values"]), 7)
            self.assertTrue(all(type(n) is int and n >= 0 for n in row["values"]))
        return {r["name"]: r for r in result["agents"]}

    def database(self, path, schema):
        path = self.home / path
        path.parent.mkdir(parents=True, exist_ok=True)
        db = sqlite3.connect(path)
        db.executescript(schema)
        db.close()
        return path

    def test_codex_first_increment_partial_line_reset_and_rollover(self):
        path = self.home / ".codex/sessions/d/log.jsonl"
        append(path, codex(100, 7, BEFORE), codex(100, 7, BEFORE), codex(121, 21), codex(4, 4))
        with path.open("a") as fp:
            fp.write('not-json\n{"broken":null}\n' + json.dumps(codex(9, 5))[:10])
        self.assertEqual(self.read()["Codex"]["values"][-2:], [7, 25])
        with path.open("a") as fp:
            fp.write(json.dumps(codex(9, 5))[10:] + "\n")
        self.assertEqual(self.read()["Codex"]["values"][-2:], [7, 30])
        with patch.object(usage, "read_log", side_effect=AssertionError("unchanged log reread")):
            self.assertEqual(self.read(TODAY + dt.timedelta(days=1))["Codex"]["values"][-3:], [7, 30, 0])
        path.write_text("")
        append(path, codex(2, 2))
        self.assertEqual(self.read()["Codex"]["values"][-2:], [0, 2])

    def test_claude_blocks_across_files_and_privacy(self):
        path = self.home / ".claude/projects/confidential/fake.jsonl"
        append(path, claude("first", 10), claude("first", 10), claude("second", 11, BEFORE))
        path.with_suffix(".broken.jsonl").symlink_to(self.home / "missing")
        append(path.parent / "other.jsonl", claude("first", 10), claude("second", 11, BEFORE))
        self.assertEqual(self.read()["Claude Code"]["values"][-2:], [11, 10])
        append(path, claude("first", 21), claude("third", 3))
        self.assertEqual(self.read()["Claude Code"]["values"][-2:], [11, 24])
        cached = next(self.cache.rglob("*.json"))
        self.assertEqual(cached.stat().st_mode & 0o777, 0o600)
        for private in ["first", "private-id", "confidential", "not persisted", str(self.home)]:
            self.assertNotIn(private, cached.read_text())

    def test_all_sql_sources_and_duplicate_antigravity_ids(self):
        before = int(dt.datetime.fromisoformat(BEFORE).timestamp())
        after = int(dt.datetime.fromisoformat(AFTER).timestamp())
        self.database(".local/share/opencode/opencode.db", f"""
            CREATE TABLE session_message(id,type,time_created,data);
            CREATE INDEX t ON session_message(time_created);
            INSERT INTO session_message VALUES
            ('1', 'assistant', {before*1000}, '{{"tokens":{{"output":8,"reasoning":40}}}}'),
            ('2', 'assistant', {after*1000}, 'broken'),
            ('3', 'user', {after*1000}, '{{"tokens":{{"output":18}}}}');
            CREATE TABLE session(id,time_updated);
            CREATE TABLE message(id,session_id,time_created,data);
            CREATE INDEX owner ON message(session_id,time_created);
            INSERT INTO session VALUES ('s',{after*1000});
            INSERT INTO message VALUES
            ('1','s',{before*1000},'{{"role":"assistant","tokens":{{"output":8}}}}'),
            ('4','s',{after*1000},'{{"role":"assistant","tokens":{{"output":2}}}}');
        """)
        self.database(".hermes/state.db", f"""
            CREATE TABLE sessions(started_at, output_tokens);
            INSERT INTO sessions VALUES ({before},123),({after},456), (0,99);
        """)
        for app, stamp in [("antigravity", BEFORE), ("antigravity-cli", AFTER)]:
            self.database(f".gemini/{app}/conversation_summaries.db", f"""
                CREATE TABLE conversation_summaries(conversation_id,last_modified_time);
                INSERT INTO conversation_summaries VALUES ('same','{stamp}'), ('bad','?');
            """)
        result = self.read()
        self.assertEqual(result["OpenCode"]["values"][-2:], [8, 2])
        self.assertEqual(result["Hermes"]["values"][-2:], [123, 456])
        self.assertEqual(result["Antigravity"]["unit"], "sessions")
        self.assertEqual(result["Antigravity"]["values"][-2:], [0, 1])
        self.assertEqual(result["Codex"]["unit"], "unavailable")

    def test_missing_sources_never_create_databases(self):
        self.assertEqual({a["unit"] for a in self.read().values()}, {"unavailable"})
        self.assertEqual(list(self.home.iterdir()), [])

    def test_antigravity_step_totals_ignore_copies_and_malformed_records(self):
        def varint(n):
            return bytes([n]) if n < 128 else bytes([128 | (n & 127)]) + varint(n >> 7)

        def field(number, data):
            return varint(8 * number + 2) + varint(len(data)) + data

        def step(stamp, output, response):
            seconds = int(dt.datetime.fromisoformat(stamp).timestamp())
            stats = b"\x18" + varint(output) + b"\x48\x07\x50\x03" + field(11, response)
            return field(1, b"\x08" + varint(seconds)) + field(4, b"skip" * 80) + field(9, stats)

        for app in ("antigravity-cli", "antigravity", "antigravity-ide"):
            path = self.database(f".gemini/{app}/conversations/sample.db", "CREATE TABLE steps(idx,metadata);")
            with sqlite3.connect(path) as db:
                db.executemany("INSERT INTO steps VALUES (?,?)", enumerate([
                    step(BEFORE, 300, b"one"), step(AFTER, 150, b"one"), step(AFTER, 10, b"two"),
                    b"\x0a\xff", b"\x10\x80", b"\x04", None, step(AFTER, 0, b"three"),
                ]))
            db.close()
        record = self.read()["Antigravity"]
        self.assertEqual(record["unit"], "tokens")
        self.assertEqual(record["values"][-2:], [300, 10])
        self.assertNotIn("skip", json.dumps(record))

    def test_corrupt_cache_and_missing_snapshot_do_not_double_count(self):
        path = self.home / ".codex/sessions/test.jsonl"
        append(path, codex(10, 10), codex(None, 6))
        with path.open("a") as fp:
            fp.write(json.dumps(codex(20, 4)))
        self.assertEqual(self.read()["Codex"]["values"][-1], 20)
        cache = next(self.cache.rglob("*.json"))
        cache.write_text('{"incomplete"')
        self.assertEqual(self.read()["Codex"]["values"][-1], 20)

    def test_antigravity_ignores_broken_second_install(self):
        self.database(".gemini/antigravity/conversation_summaries.db", f"""
            CREATE TABLE conversation_summaries(conversation_id,last_modified_time);
            INSERT INTO conversation_summaries VALUES ('id','{AFTER}');
        """)
        self.database(".gemini/antigravity-cli/conversation_summaries.db", "CREATE TABLE incomplete(id);")
        self.assertEqual(self.read()["Antigravity"]["values"][-1], 1)


if __name__ == "__main__":
    unittest.main()
