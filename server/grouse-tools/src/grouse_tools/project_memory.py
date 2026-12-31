"""Project-scoped memory and instructions for Grouse clients.

This module deliberately uses only the Python standard library.  The database is
opened per operation so stdio children and the HTTP server can share one store;
no database connection or project data is kept in process memory.

The public tools are intentionally small and versioned.  A read returns a
``found`` flag rather than turning a missing row into a transport error.  An
update is an upsert, but an optional ``expectedVersion`` makes it a compare-and-
swap operation: version zero means "must not exist yet". Omitting it deliberately
permits last-write-wins for compatibility; callers that need concurrency control
must supply the version they read. Project authorization fails closed unless an
allowlist (or the explicit single-user ``*``) is configured.
"""

from __future__ import annotations

import os
import sqlite3
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

MAX_VALUE_BYTES = 64 * 1024
_MEMORY = "memory"
_INSTRUCTIONS = "instructions"
_INSTRUCTIONS_KEY = ""

_PROJECT_PROPERTY = {
    "type": "string",
    "description": "Project ID or Goose source path. Project IDs are case-sensitive; source paths may contain slashes.",
}
_KEY_PROPERTY = {
    "type": "string",
    "description": "Memory key within the project.",
}
_VERSION_PROPERTY = {
    "type": "integer",
    "minimum": 0,
    "description": "Optional compare-and-swap version. Zero requires the row not to exist.",
}
_VALUE_PROPERTY = {
    "type": "string",
    "description": "UTF-8 memory value, at most 64 KiB.",
}
_CONTENT_PROPERTY = {
    "type": "string",
    "description": "UTF-8 project instruction text, at most 64 KiB.",
}


def _schema(properties: dict[str, Any], required: list[str]) -> dict[str, Any]:
    return {
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": False,
    }


TOOLS = [
    {
        "name": "project_memory_read",
        "description": "Read one project-scoped memory entry. Returns found=false when the key does not exist.",
        "inputSchema": _schema(
            {"projectId": _PROJECT_PROPERTY, "key": _KEY_PROPERTY},
            ["projectId", "key"],
        ),
        "annotations": {"readOnlyHint": True},
    },
    {
        "name": "project_memory_update",
        "description": "Create or replace one project-scoped memory entry. Optionally require the current version.",
        "inputSchema": _schema(
            {
                "projectId": _PROJECT_PROPERTY,
                "key": _KEY_PROPERTY,
                "value": _VALUE_PROPERTY,
                "expectedVersion": _VERSION_PROPERTY,
            },
            ["projectId", "key", "value"],
        ),
        "annotations": {"readOnlyHint": False, "idempotentHint": False},
    },
    {
        "name": "project_instructions_read",
        "description": "Read the current instructions for a project. Returns found=false when none exist.",
        "inputSchema": _schema({"projectId": _PROJECT_PROPERTY}, ["projectId"]),
        "annotations": {"readOnlyHint": True},
    },
    {
        "name": "project_instructions_update",
        "description": "Create or replace a project's instruction document. Optionally require the current version.",
        "inputSchema": _schema(
            {
                "projectId": _PROJECT_PROPERTY,
                "content": _CONTENT_PROPERTY,
                "expectedVersion": _VERSION_PROPERTY,
            },
            ["projectId", "content"],
        ),
        "annotations": {"readOnlyHint": False, "idempotentHint": False},
    },
]
TOOL_NAMES = {tool["name"] for tool in TOOLS}

_SCHEMA = """
CREATE TABLE IF NOT EXISTS project_records (
    project_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    version INTEGER NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (project_id, kind, key)
)
"""


class ProjectError(RuntimeError):
    """A safe, client-readable project tool failure."""


class VersionConflict(ProjectError):
    def __init__(self, current: int):
        super().__init__(f"version conflict: current version is {current}")
        self.current_version = current


def available() -> bool:
    """Whether the server-side project feature gate is explicitly enabled."""
    return os.environ.get("GROUSE_PROJECTS_ENABLED", "0").strip().lower() not in {
        "0", "false", "no", "off",
    }


def _arguments(arguments: Any, allowed: set[str], required: set[str]) -> dict[str, Any]:
    if not isinstance(arguments, dict):
        raise ProjectError("arguments must be an object")
    extra = set(arguments) - allowed
    if extra:
        raise ProjectError(f"unexpected argument: {sorted(extra)[0]}")
    missing = required - set(arguments)
    if missing:
        raise ProjectError(f"missing argument: {sorted(missing)[0]}")
    return arguments


def _project_id(value: Any) -> str:
    if not available():
        raise ProjectError("project tools are disabled")
    if (
        not isinstance(value, str)
        or not value.strip()
        or len(value) > 128
        or any(part in {".", ".."} for part in value.split("/"))
        or any(ord(char) < 32 or ord(char) == 127 for char in value)
    ):
        raise ProjectError("projectId must be a valid project ID or source path")
    configured = os.environ.get("GROUSE_PROJECTS_ALLOWLIST", "").strip()
    allowlist = {
        item.strip()
        for item in configured.split(",")
        if item.strip()
    }
    # Fail closed: an empty allowlist authorizes nothing.  The single-user
    # deployment opts in explicitly with GROUSE_PROJECTS_ALLOWLIST=*.
    if configured != "*" and value not in allowlist:
        raise ProjectError(f"project {value!r} is not authorized")
    return value


def _key(value: Any) -> str:
    if not isinstance(value, str) or not value or len(value) > 128:
        raise ProjectError("key must be a non-empty string of at most 128 characters")
    if any(ord(char) < 32 or ord(char) == 127 for char in value):
        raise ProjectError("key must not contain control characters")
    return value


def _value(value: Any, field: str) -> str:
    if not isinstance(value, str):
        raise ProjectError(f"{field} must be a string")
    if len(value.encode("utf-8")) > MAX_VALUE_BYTES:
        raise ProjectError(f"{field} must not exceed 64 KiB")
    return value


def _expected(value: Any) -> int | None:
    if value is None:
        return None
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise ProjectError("expectedVersion must be a non-negative integer")
    return value


def _database_path() -> Path:
    configured = os.environ.get("GROUSE_PROJECT_DB")
    if configured:
        return Path(configured).expanduser()
    # Grouse metadata belongs in Goose's sessions database. An explicit
    # GROUSE_PROJECT_DB remains available for isolated tests and migrations.
    goose_db = os.environ.get("GOOSE_SESSIONS_DB")
    if goose_db:
        return Path(goose_db).expanduser()
    data = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local" / "share")
    return data / "grouse-tools" / "projects.db"


@contextmanager
def _database():
    path = _database_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    connection = sqlite3.connect(str(path), timeout=30)
    try:
        connection.execute("PRAGMA busy_timeout=30000")
        connection.execute("PRAGMA journal_mode=WAL")
        connection.executescript(_SCHEMA)
        yield connection
    finally:
        connection.close()


def _now() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def _read(kind: str, project_id: str, key: str) -> tuple[int, str, str] | None:
    with _database() as connection:
        row = connection.execute(
            "SELECT value, version, updated_at FROM project_records "
            "WHERE project_id=? AND kind=? AND key=?",
            (project_id, kind, key),
        ).fetchone()
    if row is None:
        return None
    return row[0], row[1], row[2]


def _write(
    kind: str,
    project_id: str,
    key: str,
    value: str,
    expected: int | None,
) -> tuple[int, str]:
    with _database() as connection:
        try:
            connection.execute("BEGIN IMMEDIATE")
            row = connection.execute(
                "SELECT version FROM project_records "
                "WHERE project_id=? AND kind=? AND key=?",
                (project_id, kind, key),
            ).fetchone()
            current = row[0] if row else 0
            if expected is not None and expected != current:
                raise VersionConflict(current)
            version = current + 1
            updated = _now()
            if row is None:
                connection.execute(
                    "INSERT INTO project_records "
                    "(project_id, kind, key, value, version, updated_at) "
                    "VALUES (?, ?, ?, ?, ?, ?)",
                    (project_id, kind, key, value, version, updated),
                )
            else:
                connection.execute(
                    "UPDATE project_records SET value=?, version=?, updated_at=? "
                    "WHERE project_id=? AND kind=? AND key=?",
                    (value, version, updated, project_id, kind, key),
                )
            connection.commit()
            return version, updated
        except Exception:
            connection.rollback()
            raise


def _memory_result(project_id: str, key: str, row: tuple[str, int, str] | None) -> dict[str, Any]:
    if row is None:
        return {
            "projectId": project_id,
            "key": key,
            "found": False,
            "value": None,
            "version": None,
            "updatedAt": None,
        }
    value, version, updated = row
    return {
        "projectId": project_id,
        "key": key,
        "found": True,
        "value": value,
        "version": version,
        "updatedAt": updated,
    }


def _instructions_result(project_id: str, row: tuple[str, int, str] | None) -> dict[str, Any]:
    if row is None:
        return {
            "projectId": project_id,
            "found": False,
            "content": None,
            "version": None,
            "updatedAt": None,
        }
    content, version, updated = row
    return {
        "projectId": project_id,
        "found": True,
        "content": content,
        "version": version,
        "updatedAt": updated,
    }


def read_memory(arguments: Any) -> dict[str, Any]:
    args = _arguments(arguments, {"projectId", "key"}, {"projectId", "key"})
    project_id = _project_id(args["projectId"])
    key = _key(args["key"])
    return _memory_result(project_id, key, _read(_MEMORY, project_id, key))


def update_memory(arguments: Any) -> dict[str, Any]:
    args = _arguments(
        arguments,
        {"projectId", "key", "value", "expectedVersion"},
        {"projectId", "key", "value"},
    )
    project_id = _project_id(args["projectId"])
    key = _key(args["key"])
    value = _value(args["value"], "value")
    expected = _expected(args.get("expectedVersion"))
    version, updated = _write(_MEMORY, project_id, key, value, expected)
    return _memory_result(project_id, key, (value, version, updated))


def read_instructions(arguments: Any) -> dict[str, Any]:
    args = _arguments(arguments, {"projectId"}, {"projectId"})
    project_id = _project_id(args["projectId"])
    return _instructions_result(project_id, _read(_INSTRUCTIONS, project_id, _INSTRUCTIONS_KEY))


def update_instructions(arguments: Any) -> dict[str, Any]:
    args = _arguments(
        arguments,
        {"projectId", "content", "expectedVersion"},
        {"projectId", "content"},
    )
    project_id = _project_id(args["projectId"])
    content = _value(args["content"], "content")
    expected = _expected(args.get("expectedVersion"))
    version, updated = _write(_INSTRUCTIONS, project_id, _INSTRUCTIONS_KEY, content, expected)
    return _instructions_result(project_id, (content, version, updated))


def call_tool(name: str, arguments: Any) -> dict[str, Any]:
    if not available():
        raise ProjectError("project tools are disabled")
    if name == "project_memory_read":
        return read_memory(arguments)
    if name == "project_memory_update":
        return update_memory(arguments)
    if name == "project_instructions_read":
        return read_instructions(arguments)
    if name == "project_instructions_update":
        return update_instructions(arguments)
    raise ProjectError(f"unknown project tool: {name}")
