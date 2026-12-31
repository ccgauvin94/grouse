"""Session metadata mutation and Goose-database ownership tests."""

import json
import os
import pathlib
import sqlite3
import sys
import tempfile
import unittest
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
sys.path.insert(0, str(ROOT / "vendor"))

import grouse_tools  # noqa: E402
from grouse_tools import project_memory, session_metadata  # noqa: E402


class SessionMetadata(unittest.TestCase):
    def setUp(self):
        self.tempdir = tempfile.TemporaryDirectory()
        self.db = pathlib.Path(self.tempdir.name) / "goose.db"
        con = sqlite3.connect(self.db)
        con.executescript(
            """
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                project_id TEXT,
                system_prompt_extras_json TEXT
            );
            CREATE TABLE session_tags (
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                key TEXT NOT NULL,
                value TEXT NOT NULL,
                PRIMARY KEY (session_id, key)
            );
            INSERT INTO sessions(id, project_id) VALUES ('s1', 'alpha'), ('s2', 'beta');
            """
        )
        con.commit()
        con.close()
        self.env = mock.patch.dict(
            os.environ,
            {
                "GOOSE_SESSIONS_DB": str(self.db),
                "GROUSE_PROJECTS_ENABLED": "1",
                "GROUSE_PROJECTS_ALLOWLIST": "alpha,beta",
            },
            clear=False,
        )
        self.env.start()
        os.environ.pop("GROUSE_PROJECT_DB", None)
        self.next_id = 1

    def tearDown(self):
        self.env.stop()
        self.tempdir.cleanup()

    def rpc(self, method, params):
        self.next_id += 1
        return grouse_tools.handle(
            {"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params}
        )

    def call(self, name, arguments):
        reply = self.rpc("tools/call", {"name": name, "arguments": arguments})
        result = reply.get("result") or {}
        text = (result.get("content") or [{}])[0].get("text", "")
        try:
            payload = json.loads(text)
        except json.JSONDecodeError:
            payload = {"raw": text}
        return result.get("isError", False), payload

    def tag(self, session="s1", key="grouse.project"):
        con = sqlite3.connect(self.db)
        row = con.execute(
            "SELECT value FROM session_tags WHERE session_id=? AND key=?", (session, key)
        ).fetchone()
        con.close()
        return row[0] if row else None

    def legacy_project(self, session="s1"):
        con = sqlite3.connect(self.db)
        row = con.execute("SELECT project_id FROM sessions WHERE id=?", (session,)).fetchone()
        con.close()
        return row[0] if row else None

    def test_set_update_delete_and_read_back(self):
        error, payload = self.call(
            "session_tag_set",
            {"sessionId": "s1", "key": "grouse.project", "value": "alpha"},
        )
        self.assertFalse(error)
        self.assertEqual(payload["value"], "alpha")
        self.assertEqual(self.tag(), "alpha")
        self.assertIsNone(self.legacy_project())

        error, _ = self.call(
            "session_tag_set",
            {"sessionId": "s1", "key": "grouse.project", "value": "beta"},
        )
        self.assertFalse(error)
        self.assertEqual(self.tag(), "beta")

        con = sqlite3.connect(self.db)
        con.execute("UPDATE sessions SET project_id='alpha' WHERE id='s1'")
        con.commit()
        con.close()
        error, payload = self.call(
            "session_tag_delete",
            {"sessionId": "s1", "key": "grouse.project"},
        )
        self.assertFalse(error)
        self.assertTrue(payload["deleted"])
        self.assertIsNone(self.tag())
        self.assertIsNone(self.legacy_project())

    def test_non_project_tags_do_not_clear_legacy_project_id(self):
        error, _ = self.call(
            "session_tag_set",
            {"sessionId": "s1", "key": "grouse.mode", "value": "dev"},
        )
        self.assertFalse(error)
        self.assertEqual(self.legacy_project(), "alpha")

    def test_project_tag_never_preserves_legacy_project_id(self):
        error, _ = self.call(
            "session_tag_set",
            {"sessionId": "s2", "key": "grouse.project", "value": "beta"},
        )
        self.assertFalse(error)
        self.assertIsNone(self.legacy_project("s2"))
        con = sqlite3.connect(self.db)
        con.execute("UPDATE sessions SET project_id='beta' WHERE id='s2'")
        con.commit()
        con.close()
        error, _ = self.call(
            "session_tag_delete", {"sessionId": "s2", "key": "grouse.project"}
        )
        self.assertFalse(error)
        self.assertIsNone(self.legacy_project("s2"))

    def test_validation_and_authorization_fail_closed(self):
        for arguments in [
            {"sessionId": "s1", "key": "projectId", "value": "alpha"},
            {"sessionId": "roam:peer:s1", "key": "grouse.project", "value": "alpha"},
            {"sessionId": "missing", "key": "grouse.project", "value": "alpha"},
            {"sessionId": "s1", "key": "grouse.project", "value": "other"},
            {"sessionId": "s1", "key": "grouse.project", "value": "bad\nvalue"},
        ]:
            error, _ = self.call("session_tag_set", arguments)
            self.assertTrue(error, arguments)
        self.assertIsNone(self.tag())

    def test_project_records_share_goose_database(self):
        os.environ.pop("GROUSE_PROJECT_DB", None)
        created = project_memory.update_instructions(
            {"projectId": "alpha", "content": "Be precise", "expectedVersion": 0}
        )
        self.assertEqual(created["version"], 1)
        con = sqlite3.connect(self.db)
        row = con.execute(
            "SELECT value, version FROM project_records WHERE project_id=? AND kind=? AND key=?",
            ("alpha", "instructions", ""),
        ).fetchone()
        con.close()
        self.assertEqual(row, ("Be precise", 1))
        self.assertEqual(session_metadata._database_path(), self.db)
        self.assertEqual(project_memory._database_path(), self.db)

    def test_default_off_hides_and_rejects_metadata_tools(self):
        os.environ["GROUSE_PROJECTS_ENABLED"] = "0"
        names = {tool["name"] for tool in grouse_tools.tool_list()}
        self.assertNotIn("session_tag_set", names)
        self.assertNotIn("project_instructions_read", names)
        error, _ = self.call(
            "session_tag_set",
            {"sessionId": "s1", "key": "grouse.project", "value": "alpha"},
        )
        self.assertTrue(error)


if __name__ == "__main__":
    unittest.main()
