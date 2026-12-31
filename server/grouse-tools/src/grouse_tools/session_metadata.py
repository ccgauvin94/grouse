"""Grouse-owned session metadata mutations in Goose's sessions database.

Goose owns the database and the session/tag schemas. grouse-tools supplies the
mutation surface while Goose does not expose one. Project records use the same
database through project_memory; session tags use session_tags here.
"""

from __future__ import annotations

import os
import sqlite3
from pathlib import Path
from typing import Any

from . import project_memory as _project_memory

_MAX_KEY_BYTES = 128
_MAX_VALUE_BYTES = 1024
_MAX_SESSION_ID_BYTES = 256


class MetadataError(RuntimeError):
    """A safe, client-readable metadata mutation failure."""


def _arguments(arguments: Any, allowed: set[str], required: set[str]) -> dict[str, Any]:
    if not isinstance(arguments, dict):
        raise MetadataError("arguments must be an object")
    extra = set(arguments) - allowed
    if extra:
        raise MetadataError(f"unexpected argument: {sorted(extra)[0]}")
    missing = required - set(arguments)
    if missing:
        raise MetadataError(f"missing argument: {sorted(missing)[0]}")
    return arguments


def _session_id(value: Any) -> str:
    if not isinstance(value, str) or not value or value != value.strip():
        raise MetadataError("sessionId must be a non-empty, untrimmed ACP session ID")
    if len(value.encode("utf-8")) > _MAX_SESSION_ID_BYTES:
        raise MetadataError("sessionId is too long")
    if value.startswith("roam:"):
        raise MetadataError("sessionId must be a raw ID on the configured Goose server")
    if any(ord(char) < 32 or ord(char) == 127 for char in value):
        raise MetadataError("sessionId must not contain control characters")
    return value


def _key(value: Any) -> str:
    if not isinstance(value, str) or not value.startswith("grouse."):
        raise MetadataError("key must use the grouse. namespace")
    suffix = value[len("grouse."):]
    if not suffix or len(value.encode("utf-8")) > _MAX_KEY_BYTES:
        raise MetadataError("key must be non-empty and at most 128 bytes")
    if any(not (char.isalnum() or char in "_.-") for char in suffix):
        raise MetadataError("key contains unsupported characters")
    return value


def _value(value: Any) -> str:
    if not isinstance(value, str):
        raise MetadataError("value must be a string")
    if len(value.encode("utf-8")) > _MAX_VALUE_BYTES:
        raise MetadataError("value must not exceed 1024 bytes")
    if any(ord(char) < 32 or ord(char) == 127 for char in value):
        raise MetadataError("value must not contain control characters")
    return value


def _database_path() -> Path:
    configured = os.environ.get("GOOSE_SESSIONS_DB")
    if not configured:
        raise MetadataError("GOOSE_SESSIONS_DB is required for metadata mutation")
    path = Path(configured)
    if not path.is_file():
        raise MetadataError(f"Goose sessions database does not exist: {path}")
    return path


def _connect() -> sqlite3.Connection:
    connection = sqlite3.connect(str(_database_path()), timeout=30)
    connection.execute("PRAGMA busy_timeout=30000")
    connection.execute("PRAGMA foreign_keys=ON")
    return connection


def _mutate(arguments: Any, delete: bool) -> dict[str, Any]:
    if not _project_memory.available():
        raise MetadataError("metadata tools are disabled")
    if delete:
        args = _arguments(arguments, {"sessionId", "key"}, {"sessionId", "key"})
    else:
        args = _arguments(
            arguments,
            {"sessionId", "key", "value"},
            {"sessionId", "key", "value"},
        )
    session_id = _session_id(args["sessionId"])
    key = _key(args["key"])
    value = None if delete else _value(args["value"])
    if key == "grouse.project" and value is not None:
        # Project IDs use the same authorization boundary as project memory.
        _project_memory._project_id(value)
    # Grouse projects are tag-only. Never leave Goose's legacy project_id behind.
    clears_legacy = key == "grouse.project"

    connection = _connect()
    try:
        connection.execute("BEGIN IMMEDIATE")
        exists = connection.execute(
            "SELECT 1 FROM sessions WHERE id=?", (session_id,)
        ).fetchone()
        if exists is None:
            raise MetadataError("session not found")
        if clears_legacy:
            # A project tag is the Grouse-owned association. Clear Goose's legacy
            # column in the SAME transaction so the two sources cannot disagree
            # or inject the old project's instructions alongside ours.
            connection.execute(
                "UPDATE sessions SET project_id=NULL WHERE id=?", (session_id,)
            )
        if delete:
            connection.execute(
                "DELETE FROM session_tags WHERE session_id=? AND key=?",
                (session_id, key),
            )
        else:
            connection.execute(
                "INSERT INTO session_tags(session_id, key, value) VALUES (?, ?, ?) "
                "ON CONFLICT(session_id, key) DO UPDATE SET value=excluded.value",
                (session_id, key, value),
            )
        stored = connection.execute(
            "SELECT value FROM session_tags WHERE session_id=? AND key=?",
            (session_id, key),
        ).fetchone()
        if delete:
            if stored is not None:
                raise MetadataError("tag deletion did not persist")
        elif stored is None or stored[0] != value:
            raise MetadataError("tag update did not persist")
        if clears_legacy:
            legacy = connection.execute(
                "SELECT project_id FROM sessions WHERE id=?", (session_id,)
            ).fetchone()
            if legacy is None or legacy[0] is not None:
                raise MetadataError("legacy project association did not clear")
        connection.commit()
    except Exception:
        connection.rollback()
        raise
    finally:
        connection.close()
    return {"sessionId": session_id, "key": key, "value": value, "deleted": delete}


TOOLS = [
    {
        "name": "session_tag_set",
        "description": "Set one Grouse-owned session metadata tag in Goose's sessions database.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "sessionId": {"type": "string"},
                "key": {"type": "string", "description": "A grouse.* metadata key."},
                "value": {"type": "string", "description": "UTF-8 value, at most 1024 bytes."},
            },
            "required": ["sessionId", "key", "value"],
            "additionalProperties": False,
        },
        "annotations": {"readOnlyHint": False, "idempotentHint": False},
    },
    {
        "name": "session_tag_delete",
        "description": "Delete one Grouse-owned session metadata tag from Goose's sessions database.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "sessionId": {"type": "string"},
                "key": {"type": "string", "description": "A grouse.* metadata key."},
            },
            "required": ["sessionId", "key"],
            "additionalProperties": False,
        },
        "annotations": {"readOnlyHint": False, "idempotentHint": False},
    },
]
TOOL_NAMES = {tool["name"] for tool in TOOLS}


def call_tool(name: str, arguments: Any) -> dict[str, Any]:
    if name == "session_tag_set":
        return _mutate(arguments, delete=False)
    if name == "session_tag_delete":
        return _mutate(arguments, delete=True)
    raise MetadataError(f"unknown metadata tool: {name}")
