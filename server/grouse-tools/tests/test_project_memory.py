"""Project memory and instruction storage, versioning, and gates."""
import http.client
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
sys.path.insert(0, str(ROOT / "vendor"))

import grouse_tools  # noqa: E402
import mcp_http  # noqa: E402
from grouse_tools import project_memory  # noqa: E402


class ProjectMemory(unittest.TestCase):
    def setUp(self):
        self.tempdir = tempfile.TemporaryDirectory()
        self.env = mock.patch.dict(
            os.environ,
            {
                "GROUSE_PROJECT_DB": str(pathlib.Path(self.tempdir.name) / "projects.db"),
                "GROUSE_PROJECTS_ENABLED": "1",
                "GROUSE_PROJECTS_ALLOWLIST": "*",
            },
            clear=False,
        )
        self.env.start()

    def tearDown(self):
        self.env.stop()
        self.tempdir.cleanup()

    def test_memory_read_update_and_version_conflict(self):
        missing = project_memory.read_memory({"projectId": "alpha", "key": "preferences"})
        self.assertFalse(missing["found"])
        self.assertIsNone(missing["version"])

        created = project_memory.update_memory(
            {"projectId": "alpha", "key": "preferences", "value": "one"}
        )
        self.assertTrue(created["found"])
        self.assertEqual(created["version"], 1)
        self.assertEqual(created["value"], "one")

        updated = project_memory.update_memory(
            {
                "projectId": "alpha",
                "key": "preferences",
                "value": "two",
                "expectedVersion": 1,
            }
        )
        self.assertEqual(updated["version"], 2)
        self.assertEqual(updated["value"], "two")

        with self.assertRaises(project_memory.VersionConflict) as caught:
            project_memory.update_memory(
                {
                    "projectId": "alpha",
                    "key": "preferences",
                    "value": "stale",
                    "expectedVersion": 1,
                }
            )
        self.assertEqual(caught.exception.current_version, 2)
        self.assertEqual(
            project_memory.read_memory({"projectId": "alpha", "key": "preferences"})["value"],
            "two",
        )

    def test_expected_zero_only_creates_a_missing_row(self):
        created = project_memory.update_memory(
            {
                "projectId": "alpha",
                "key": "new",
                "value": "first",
                "expectedVersion": 0,
            }
        )
        self.assertEqual(created["version"], 1)
        with self.assertRaises(project_memory.VersionConflict):
            project_memory.update_memory(
                {
                    "projectId": "alpha",
                    "key": "new",
                    "value": "second",
                    "expectedVersion": 0,
                }
            )

    def test_instructions_have_independent_versions(self):
        missing = project_memory.read_instructions({"projectId": "alpha"})
        self.assertFalse(missing["found"])
        created = project_memory.update_instructions(
            {"projectId": "alpha", "content": "Be precise."}
        )
        self.assertEqual(created["version"], 1)
        updated = project_memory.update_instructions(
            {
                "projectId": "alpha",
                "content": "Be precise and concise.",
                "expectedVersion": 1,
            }
        )
        self.assertEqual(updated["version"], 2)
        self.assertEqual(
            project_memory.read_instructions({"projectId": "alpha"})["content"],
            "Be precise and concise.",
        )
        # Memory and instructions have independent version sequences.
        memory = project_memory.update_memory(
            {"projectId": "alpha", "key": "note", "value": "remember"}
        )
        self.assertEqual(memory["version"], 1)

    def test_projects_are_isolated(self):
        project_memory.update_memory(
            {"projectId": "alpha", "key": "shared", "value": "A"}
        )
        project_memory.update_memory(
            {"projectId": "beta", "key": "shared", "value": "B"}
        )
        self.assertEqual(
            project_memory.read_memory({"projectId": "alpha", "key": "shared"})["value"],
            "A",
        )
        self.assertEqual(
            project_memory.read_memory({"projectId": "beta", "key": "shared"})["value"],
            "B",
        )

    def test_source_path_project_ids_are_supported(self):
        project_id = "projects/alpha.md"
        created = project_memory.update_memory(
            {"projectId": project_id, "key": "note", "value": "path works"}
        )
        self.assertEqual(created["version"], 1)
        self.assertEqual(
            project_memory.read_memory({"projectId": project_id, "key": "note"})["value"],
            "path works",
        )

    def test_validation_is_closed_and_bounded(self):
        with self.assertRaises(project_memory.ProjectError):
            project_memory.read_memory({"projectId": "../secret", "key": "x"})
        with self.assertRaises(project_memory.ProjectError):
            project_memory.read_memory({"projectId": "alpha", "key": "bad\nkey"})
        with self.assertRaises(project_memory.ProjectError):
            project_memory.update_memory(
                {"projectId": "alpha", "key": "x", "value": "x" * 65537}
            )
        with self.assertRaises(project_memory.ProjectError):
            project_memory.update_memory(
                {
                    "projectId": "alpha",
                    "key": "x",
                    "value": "x",
                    "expectedVersion": True,
                }
            )
        with self.assertRaises(project_memory.ProjectError):
            project_memory.read_memory(
                {"projectId": "alpha", "key": "x", "unexpected": True}
            )

    def test_allowlist_is_enforced_on_every_operation(self):
        os.environ["GROUSE_PROJECTS_ALLOWLIST"] = "allowed"
        self.assertFalse(
            project_memory.read_memory({"projectId": "allowed", "key": "x"})["found"]
        )
        with self.assertRaises(project_memory.ProjectError):
            project_memory.read_memory({"projectId": "other", "key": "x"})
        with self.assertRaises(project_memory.ProjectError):
            project_memory.update_instructions({"projectId": "other", "content": "no"})

    def test_empty_allowlist_fails_closed(self):
        os.environ["GROUSE_PROJECTS_ALLOWLIST"] = ""
        with self.assertRaises(project_memory.ProjectError):
            project_memory.read_memory({"projectId": "alpha", "key": "x"})
        with self.assertRaises(project_memory.ProjectError):
            project_memory.update_instructions({"projectId": "alpha", "content": "no"})

    def test_feature_gate_hides_tools_and_rejects_calls(self):
        os.environ["GROUSE_PROJECTS_ENABLED"] = "0"
        names = {tool["name"] for tool in grouse_tools.tool_list()}
        self.assertTrue(names.isdisjoint(project_memory.TOOL_NAMES))
        self.assertNotIn("project_memory", grouse_tools.capabilities())
        self.assertNotIn("project_instructions", grouse_tools.capabilities())
        reply = grouse_tools.call_tool("project_memory_read", {"projectId": "alpha", "key": "x"})
        self.assertTrue(reply["isError"])

    def test_project_tools_default_off_when_gate_is_unset(self):
        os.environ.pop("GROUSE_PROJECTS_ENABLED")
        self.assertFalse(project_memory.available())
        names = {tool["name"] for tool in grouse_tools.tool_list()}
        self.assertTrue(names.isdisjoint(project_memory.TOOL_NAMES))
        reply = grouse_tools.call_tool("project_memory_read", {"projectId": "alpha", "key": "x"})
        self.assertTrue(reply["isError"])

    def test_json_rpc_catalog_and_call(self):
        listed = grouse_tools.handle({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
        names = {tool["name"] for tool in listed["result"]["tools"]}
        self.assertTrue(project_memory.TOOL_NAMES <= names)
        reply = grouse_tools.handle(
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "project_instructions_update",
                    "arguments": {"projectId": "alpha", "content": "Hello"},
                },
            }
        )
        self.assertNotIn("error", reply)
        payload = json.loads(reply["result"]["content"][0]["text"])
        self.assertTrue(payload["found"])
        self.assertEqual(payload["content"], "Hello")
        self.assertEqual(payload["version"], 1)

    def test_http_transport_reads_and_writes_project_records(self):
        handler = mcp_http.make_handler(
            grouse_tools.handle, "test", "0.1", lambda _line: None
        )
        server = mcp_http.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        server.daemon_threads = True
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        port = server.server_address[1]

        def post(message):
            connection = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
            connection.request(
                "POST",
                "/mcp",
                body=json.dumps(message),
                headers={"Content-Type": "application/json"},
            )
            response = connection.getresponse()
            body = response.read()
            connection.close()
            self.assertEqual(response.status, 200)
            return json.loads(body)

        updated = post({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "project_memory_update",
                "arguments": {"projectId": "alpha", "key": "http", "value": "works"},
            },
        })
        payload = json.loads(updated["result"]["content"][0]["text"])
        self.assertEqual(payload["version"], 1)
        read = post({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "project_memory_read",
                "arguments": {"projectId": "alpha", "key": "http"},
            },
        })
        payload = json.loads(read["result"]["content"][0]["text"])
        self.assertEqual(payload["value"], "works")

    def test_stdio_transport_shares_the_project_database(self):
        env = {
            **os.environ,
            "ATTACHMENTS_DIR": str(pathlib.Path(self.tempdir.name) / "attachments"),
            "ASSISTANT_STATE_URL": "",
            "GROUSE_PROJECT_DB": os.environ["GROUSE_PROJECT_DB"],
            "GROUSE_PROJECTS_ENABLED": "1",
            "GROUSE_PROJECTS_ALLOWLIST": "*",
        }
        messages = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "project_instructions_update",
                    "arguments": {"projectId": "alpha", "content": "From stdio"},
                },
            },
            {
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "project_instructions_read",
                    "arguments": {"projectId": "alpha"},
                },
            },
        ]
        proc = subprocess.run(
            [sys.executable, str(ROOT / "run_stdio.py")],
            input="\n".join(json.dumps(message) for message in messages) + "\n",
            capture_output=True,
            text=True,
            timeout=60,
            env=env,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        replies = {reply["id"]: reply for reply in map(json.loads, proc.stdout.splitlines())}
        updated = json.loads(replies[2]["result"]["content"][0]["text"])
        self.assertEqual(updated["version"], 1)
        read = json.loads(replies[3]["result"]["content"][0]["text"])
        self.assertEqual(read["content"], "From stdio")

        # A fresh stdio child sees the same shared database, not process memory.
        second = subprocess.run(
            [sys.executable, str(ROOT / "run_stdio.py")],
            input=json.dumps({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "project_instructions_read",
                    "arguments": {"projectId": "alpha"},
                },
            }) + "\n",
            capture_output=True,
            text=True,
            timeout=60,
            env=env,
        )
        self.assertEqual(second.returncode, 0, second.stderr)
        reply = json.loads(second.stdout.strip())
        payload = json.loads(reply["result"]["content"][0]["text"])
        self.assertEqual(payload["content"], "From stdio")


if __name__ == "__main__":
    unittest.main()
