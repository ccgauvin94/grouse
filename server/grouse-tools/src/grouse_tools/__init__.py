"""grouse-tools — every Grouse-owned server capability behind ONE MCP extension.

One process, one URL, one install. The catalog groups are:

  identity  grouse_tools_info (shared release + contract/capability handshake)
  files     attachment_* (in-process)
  notify    notify, thread_note, compact_thread, tidy_sessions, … (in-process)
  ask       ask_user (MCP form elicitation, mid-tool-call; in-process)
  projects  project_memory_*, project_instructions_* (Goose sessions DB)
  metadata  session_tag_set, session_tag_delete (Goose sessions DB)
  state     state_*, task_*, thread_* (proxied), plus the narrow prepared send

Third-party stores and integrations remain backend implementation details. In particular,
assistant-state owns its SQLite schema and Nextcloud owns mail; Grouse clients see only the
`grouse-tools__*` namespace. See docs/TOOLS.md and ../../docs/GROUSE_TOOLS_CONTRACT.md
for ownership and compatibility rules.
"""

from __future__ import annotations

import json
import os
import pathlib
import sys
import urllib.error
import urllib.request


def _default_paths() -> None:
    """Give a machine that is NOT a goose container sane paths.

    Set deployment-independent defaults BEFORE importing the vendored modules: their
    module-level constants are computed at import. Never override an explicit value.
    """
    data = pathlib.Path(os.environ.get("XDG_DATA_HOME")
                        or pathlib.Path.home() / ".local" / "share")
    if not os.environ.get("ATTACHMENTS_DIR") and not os.path.isdir("/workspace"):
        os.environ["ATTACHMENTS_DIR"] = str(data / "grouse-tools" / "attachments")
    if not os.environ.get("GOOSE_SESSIONS_DB"):
        candidate = data / "goose" / "sessions" / "sessions.db"
        if candidate.exists():
            os.environ["GOOSE_SESSIONS_DB"] = str(candidate)


_default_paths()

import attachments_mcp as _attachments  # noqa: E402  (env must be set first)
import notify_mcp as _notify  # noqa: E402
from . import ask_user as _ask_user  # noqa: E402
from . import prepared_send as _prepared_send  # noqa: E402
from . import project_memory as _project_memory  # noqa: E402
from . import session_metadata as _session_metadata  # noqa: E402
from ._version import CONTRACT_VERSION, VERSION  # noqa: E402

STATE_URL = os.environ.get("ASSISTANT_STATE_URL", "").rstrip("/")
STATE_TOKEN = os.environ.get("ASSISTANT_STATE_TOKEN", "")

INFO_TOOL_NAME = "grouse_tools_info"
INFO_TOOL = {
    "name": INFO_TOOL_NAME,
    "description": (
        "Return the grouse-tools release version, client contract version, and available "
        "capability groups. Clients use this before calling a versioned capability."
    ),
    "inputSchema": {"type": "object", "properties": {}, "additionalProperties": False},
    "annotations": {"readOnlyHint": True},
}

_local_tools = (list(_attachments.TOOLS) + list(_notify.TOOLS)
                + [_ask_user.TOOL, INFO_TOOL])
_local_names = {t["name"] for t in _local_tools}
if len(_local_names) != len(_local_tools):
    raise RuntimeError("grouse-tools: local tool name collision")

# Filled at startup from the state server's tools/list. tool_list() reads this dynamically;
# discovery must always change what the NEXT tools/list advertises.
STATE_TOOLS: list[dict] = []


def log(line: str) -> None:
    sys.stderr.write(f"grouse-tools: {line}\n")
    sys.stderr.flush()


def _text(text: str, error: bool = False) -> dict:
    return {"content": [{"type": "text", "text": text}], "isError": error}


def _state_rpc(method: str, params: dict | None = None, timeout: float = 30.0) -> dict:
    """One JSON-RPC round trip to the state store. The transport there is stateless."""
    url = STATE_URL + "/mcp" if not STATE_URL.endswith("/mcp") else STATE_URL
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method,
                       "params": params or {}}).encode()
    headers = {"Content-Type": "application/json"}
    if STATE_TOKEN:
        headers["Authorization"] = f"Bearer {STATE_TOKEN}"
    req = urllib.request.Request(url, data=body, headers=headers)
    with urllib.request.urlopen(req, timeout=timeout) as reply:
        payload = json.loads(reply.read() or b"{}")
    if "error" in payload:
        raise RuntimeError(payload["error"].get("message", "state error"))
    return payload.get("result") or {}


def discover_state_tools() -> None:
    """Ask the store what it has. Absent/unreachable is not fatal: no tools, one log line."""
    global STATE_TOOLS
    if not STATE_URL:
        STATE_TOOLS = []
        log("no ASSISTANT_STATE_URL — state tools not advertised")
        return
    try:
        discovered = list(_state_rpc("tools/list", timeout=5.0).get("tools") or [])
        reserved = (_local_names | _project_memory.TOOL_NAMES
                    | _session_metadata.TOOL_NAMES | {_prepared_send.TOOL_NAME})
        STATE_TOOLS = [tool for tool in discovered
                       if isinstance(tool, dict) and tool.get("name") not in reserved]
        log(f"state: {len(STATE_TOOLS)} tools from {STATE_URL}")
    except Exception as exc:  # noqa: BLE001 - startup must not depend on the store
        STATE_TOOLS = []
        log(f"state unreachable ({type(exc).__name__}: {exc}) — state tools not advertised")


def prepared_send_available() -> bool:
    """Whether the narrow send has both backends it needs and the state operation exists."""
    has_acp = bool(os.environ.get("GOOSE_SERVER__SECRET_KEY")
                   or os.environ.get("GOOSE_SECRET_KEY"))
    has_state_operation = any(tool.get("name") == "state_prepared" for tool in STATE_TOOLS)
    return bool(STATE_URL and has_acp and has_state_operation)


def capabilities() -> list[str]:
    found = ["identity", "attachments", "notify", "ask_user"]
    if _project_memory.available():
        found.extend(["project_memory", "project_instructions", "session_metadata"])
    if STATE_TOOLS:
        found.append("state")
    if prepared_send_available():
        found.append("prepared_send")
    return found


def info() -> dict:
    return {
        "name": "grouse-tools",
        "version": VERSION,
        "contractVersion": CONTRACT_VERSION,
        "capabilities": capabilities(),
        "stateToolCount": len(STATE_TOOLS),
        "transports": ["stdio", "streamable_http"],
    }


def tool_list() -> list[dict]:
    """The current catalog; never a snapshot taken before state discovery."""
    tools = list(_local_tools)
    if _project_memory.available():
        tools.extend(_project_memory.TOOLS)
        tools.extend(_session_metadata.TOOLS)
    tools.extend(STATE_TOOLS)
    if prepared_send_available():
        tools.append(_prepared_send.TOOL)
    return tools


def _acp_factory(timeout: int = 60):
    from acp_client import Acp
    return Acp(timeout=timeout)


def call_tool(name: str, arguments: dict, ctx=None, meta: dict | None = None) -> dict | None:
    if name == INFO_TOOL_NAME:
        return _text(json.dumps(info(), sort_keys=True))
    if name in _project_memory.TOOL_NAMES:
        if not _project_memory.available():
            return _text("project tools are disabled", error=True)
        payload = _project_memory.call_tool(name, arguments or {})
        return _text(json.dumps(payload, sort_keys=True))
    if name in _session_metadata.TOOL_NAMES:
        if not _project_memory.available():
            return _text("metadata tools are disabled", error=True)
        payload = _session_metadata.call_tool(name, arguments or {})
        return _text(json.dumps(payload, sort_keys=True))
    if name == _prepared_send.TOOL_NAME and prepared_send_available():
        return _prepared_send.call_tool(arguments or {}, _state_rpc, _acp_factory)
    if name == _ask_user.TOOL_NAME:
        return _ask_user.call_tool(arguments or {}, ctx=ctx, meta=meta)
    if name in _local_names:
        if name in {t["name"] for t in _attachments.TOOLS}:
            return _attachments.call_tool(name, arguments or {})
        return _notify.call_tool(name, arguments or {})
    if any(t["name"] == name for t in STATE_TOOLS):
        return _state_rpc("tools/call", {"name": name, "arguments": arguments or {}})
    return None


def handle(msg: dict, ctx=None) -> dict | None:
    method, msg_id = msg.get("method"), msg.get("id")
    if msg_id is None:
        return None
    if method == "initialize":
        return {"jsonrpc": "2.0", "id": msg_id, "result": {
            "protocolVersion": (msg.get("params") or {}).get("protocolVersion", "2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "grouse-tools", "version": VERSION},
            "_meta": {"grouse": {
                "contractVersion": CONTRACT_VERSION,
                "capabilities": capabilities(),
            }},
        }}
    if method == "tools/list":
        return {"jsonrpc": "2.0", "id": msg_id, "result": {"tools": tool_list()}}
    if method == "tools/call":
        params = msg.get("params") or {}
        name = params.get("name", "")
        try:
            result = call_tool(name, params.get("arguments") or {}, ctx=ctx,
                               meta=params.get("_meta") or {})
        except Exception as exc:  # noqa: BLE001 - the transport must answer something
            log(f"{name} raised {type(exc).__name__}: {exc}")
            result = _text(f"{type(exc).__name__}: {exc}", error=True)
        if result is None:
            return {"jsonrpc": "2.0", "id": msg_id,
                    "error": {"code": -32602, "message": f"unknown tool {name}"}}
        return {"jsonrpc": "2.0", "id": msg_id, "result": result}
    if method == "ping":
        return {"jsonrpc": "2.0", "id": msg_id, "result": {}}
    return {"jsonrpc": "2.0", "id": msg_id,
            "error": {"code": -32601, "message": f"method not found: {method}"}}
