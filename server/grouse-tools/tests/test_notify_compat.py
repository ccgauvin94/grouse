"""Live notifier compatibility: cards and the configured sessions database."""
import json
import pathlib
import sqlite3
import sys
import tempfile
import unittest
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
sys.path.insert(0, str(ROOT / "vendor"))

import notify_mcp  # noqa: E402


class CardCompatibility(unittest.TestCase):
    def test_notify_schema_keeps_the_optional_card(self):
        tool = next(tool for tool in notify_mcp.TOOLS if tool["name"] == "notify")
        card = tool["inputSchema"]["properties"]["card"]
        self.assertEqual(card["properties"]["type"]["enum"],
                         ["briefing", "update", "call"])
        self.assertEqual(card["required"], ["type"])

    def test_canonical_form_matches_the_core(self):
        block = notify_mcp.card_block(
            {"items": [{"id": "itm_p"}], "title": "Pat answered", "type": "update"})
        self.assertEqual(
            block,
            '```grouse-card\n{"v":1,"type":"update","id":"","title":"Pat answered",'
            '"body":"","at":"","items":[{"id":"itm_p","title":""}]}\n```')

    def test_non_ascii_and_quotes_match_the_core(self):
        block = notify_mcp.card_block({"type": "briefing", "title": 'Café "today"\n'})
        self.assertIn('"title":"Café \\"today\\""', block)

    def test_invalid_cards_are_not_written(self):
        self.assertEqual(notify_mcp.card_block({"type": "launch"}), "")
        self.assertEqual(notify_mcp.card_block({"type": "call", "items": []}), "")
        self.assertEqual(notify_mcp.card_block("not a dict"), "")

    def test_limits_match_the_core(self):
        block = notify_mcp.card_block({
            "type": "update", "title": "x" * 500,
            "items": [{"id": f"itm_{i}"} for i in range(30)] + [{"id": "y" * 81}],
        })
        self.assertIn('"title":"' + "x" * 160 + '"', block)
        self.assertEqual(block.count('{"id":'), 12)

    def test_notify_pushes_plain_text_and_relays_the_card(self):
        acp = mock.Mock()
        card = {"type": "call", "items": [{"id": "itm_s", "title": "Book the room"}]}
        with (mock.patch.object(notify_mcp, "Acp", return_value=acp),
              mock.patch.object(notify_mcp, "assistant_session_id", return_value="sid"),
              mock.patch.object(notify_mcp, "push", return_value="pushed (201)") as push,
              mock.patch.object(notify_mcp, "relay", return_value="relayed") as relay):
            result = notify_mcp.call_tool(
                "notify", {"text": "Sam answered.", "card": card})
        self.assertFalse(result["isError"])
        self.assertEqual(push.call_args.args[:3], ("Sam answered.", "sid"))
        relayed = relay.call_args.args[2]
        self.assertTrue(relayed.startswith("Sam answered.\n\n```grouse-card\n"))
        payload = json.loads(relayed.split("```grouse-card\n", 1)[1].rsplit("\n```", 1)[0])
        self.assertEqual(payload["type"], "call")
        self.assertEqual(payload["items"], [{"id": "itm_s", "title": "Book the room"}])
        self.assertNotIn("```grouse-card", push.call_args.args[0])

    def test_notify_without_a_card_keeps_the_plain_relay(self):
        acp = mock.Mock()
        with (mock.patch.object(notify_mcp, "Acp", return_value=acp),
              mock.patch.object(notify_mcp, "assistant_session_id", return_value="sid"),
              mock.patch.object(notify_mcp, "push", return_value="pushed (201)"),
              mock.patch.object(notify_mcp, "relay", return_value="relayed") as relay):
            notify_mcp.call_tool("notify", {"text": "plain"})
        self.assertEqual(relay.call_args.args[2], "plain")


class SessionsDbCompatibility(unittest.TestCase):
    def test_compaction_verification_uses_the_configured_database(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "sessions.db"
            db = sqlite3.connect(path)
            db.execute("CREATE TABLE usage_ledger (session_id TEXT, is_compaction INTEGER)")
            db.executemany("INSERT INTO usage_ledger VALUES (?, ?)",
                           [("sid", 1), ("sid", 0), ("other", 1)])
            db.commit()
            db.close()
            with mock.patch.object(notify_mcp, "SESSIONS_DB", str(path)):
                self.assertEqual(notify_mcp.compaction_row_count("sid"), 1)


if __name__ == "__main__":
    unittest.main()
