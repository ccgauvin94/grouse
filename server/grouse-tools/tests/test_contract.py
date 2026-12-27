"""The public tool and version contract, pinned by behaviour."""
import json
import os
import pathlib
import sys
import unittest
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
sys.path.insert(0, str(ROOT / "vendor"))

import grouse_tools  # noqa: E402


class Contract(unittest.TestCase):
    def setUp(self):
        self.state_tools = grouse_tools.STATE_TOOLS
        self.state_url = grouse_tools.STATE_URL
        grouse_tools.STATE_TOOLS = []

    def tearDown(self):
        grouse_tools.STATE_TOOLS = self.state_tools
        grouse_tools.STATE_URL = self.state_url

    def names(self):
        return {tool["name"] for tool in grouse_tools.tool_list()}

    def test_files_and_notify_do_not_collide(self):
        self.assertFalse({t["name"] for t in grouse_tools._attachments.TOOLS}
                         & {t["name"] for t in grouse_tools._notify.TOOLS})

    def test_attachment_tools_are_the_contract(self):
        self.assertLessEqual({
            "attachment_begin", "attachment_chunk", "attachment_commit", "attachment_share",
            "attachment_read", "attachment_list", "attachment_extract", "describe_image",
        }, self.names())

    def test_notify_tools_are_the_contract(self):
        self.assertLessEqual({
            "notify", "thread_note", "compact_thread", "tidy_sessions", "purge_sessions", "now",
        }, self.names())

    def test_ask_user_is_part_of_the_contract(self):
        self.assertIn("ask_user", self.names())
        tool = next(t for t in grouse_tools.tool_list() if t["name"] == "ask_user")
        self.assertTrue(tool["annotations"]["readOnlyHint"])
        self.assertLessEqual({"question", "options"}, set(tool["inputSchema"]["required"]))

    def test_identity_is_part_of_the_contract(self):
        self.assertIn("grouse_tools_info", self.names())
        reply = grouse_tools.handle({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                                     "params": {"name": "grouse_tools_info", "arguments": {}}})
        payload = json.loads(reply["result"]["content"][0]["text"])
        self.assertEqual(payload["version"], grouse_tools.VERSION)
        self.assertEqual(payload["contractVersion"], grouse_tools.CONTRACT_VERSION)
        self.assertIn("identity", payload["capabilities"])
        self.assertEqual(payload["transports"], ["stdio", "streamable_http"])

    def test_starts_without_a_state_server(self):
        grouse_tools.STATE_URL = ""
        grouse_tools.discover_state_tools()
        self.assertEqual(grouse_tools.STATE_TOOLS, [])
        self.assertNotIn("state_items", self.names())
        self.assertNotIn("state", grouse_tools.capabilities())

    def test_discovery_changes_the_next_tools_list(self):
        grouse_tools.STATE_URL = "http://state.test"
        discovered = [{"name": "state_items", "inputSchema": {"type": "object"}},
                      {"name": "state_prepared", "inputSchema": {"type": "object"}},
                      {"name": "notify", "inputSchema": {"type": "object"}}]
        with mock.patch.object(grouse_tools, "_state_rpc", return_value={"tools": discovered}):
            grouse_tools.discover_state_tools()
        self.assertEqual([t["name"] for t in grouse_tools.STATE_TOOLS],
                         ["state_items", "state_prepared"])
        listed = grouse_tools.handle({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
        names = {t["name"] for t in listed["result"]["tools"]}
        self.assertIn("state_items", names)
        self.assertIn("state_prepared", names)
        self.assertEqual(len([n for n in names if n == "notify"]), 1)

    def test_prepared_send_requires_state_and_acp(self):
        grouse_tools.STATE_URL = "http://state.test"
        grouse_tools.STATE_TOOLS = [{"name": "state_prepared"}]
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("GOOSE_SERVER__SECRET_KEY", None)
            os.environ.pop("GOOSE_SECRET_KEY", None)
            self.assertFalse(grouse_tools.prepared_send_available())
            self.assertNotIn("state_prepared_send", self.names())
        with mock.patch.dict(os.environ, {"GOOSE_SERVER__SECRET_KEY": "test"}):
            self.assertTrue(grouse_tools.prepared_send_available())
            self.assertIn("state_prepared_send", self.names())
            self.assertIn("prepared_send", grouse_tools.capabilities())

    def test_unknown_tool_is_an_error_not_a_crash(self):
        reply = grouse_tools.handle({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
                                     "params": {"name": "no_such_tool", "arguments": {}}})
        self.assertEqual(reply["error"]["code"], -32602)
        self.assertIn("unknown tool", reply["error"]["message"])

    def test_initialize_and_list_answer_with_the_contract_handshake(self):
        init = grouse_tools.handle({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                                    "params": {"protocolVersion": "2025-06-18"}})
        self.assertEqual(init["result"]["serverInfo"]["name"], "grouse-tools")
        self.assertEqual(init["result"]["serverInfo"]["version"], grouse_tools.VERSION)
        self.assertEqual(init["result"]["_meta"]["grouse"]["contractVersion"],
                         grouse_tools.CONTRACT_VERSION)
        listed = grouse_tools.handle({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
        self.assertEqual(len(listed["result"]["tools"]), len(grouse_tools.tool_list()))
        self.assertGreater(len(listed["result"]["tools"]), 5)


if __name__ == "__main__":
    unittest.main()
