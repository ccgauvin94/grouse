"""The one non-idempotent Grouse client action, kept behind grouse-tools.

The client confirms an exact prepared hash and its To/Cc envelope. This module asks
assistant-state for that exact version's action, validates the action and recipients,
then runs only the allowlisted Nextcloud Mail send through Goose's existing ACP
connection. No Nextcloud credential is copied into this process and no client-supplied
subject, body, account, or references are accepted.

A transport failure after the send request may be ambiguous. It is returned as
"outcome unknown" and is NOT reported as a definite failure, so the prepared row stays
in its bounded `sending` state and nobody is invited to retry blindly.
"""

from __future__ import annotations

import json
import os
import re
from email.utils import getaddresses

TOOL_NAME = "state_prepared_send"
SEND_EXTENSION = "nextcloud"
SEND_TOOL = "nextcloud__nc_mail_send_message"
SEND_ARGUMENTS = frozenset({
    "account_id", "to", "cc", "subject", "body", "is_html", "references",
})
ADDR_SPEC = re.compile(
    r"^[A-Za-z0-9._%+'-]+@[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}$"
)

TOOL = {
    "name": TOOL_NAME,
    "description": (
        "Send the exact prepared reply identified by id and content hash, only to the "
        "confirmed To/Cc envelope. The server revalidates freshness, the allowlisted "
        "mail action, and every recipient before sending. An ambiguous transport outcome "
        "means CHECK SENT before any retry; it is never an automatic retry."
    ),
    "inputSchema": {
        "type": "object",
        "properties": {
            "id": {"type": "string", "description": "The My Day item id."},
            "content": {"type": "string", "description": "The exact prepared hash shown."},
            "to": {"type": "string", "description": "The confirmed To addresses."},
            "cc": {"type": "string", "description": "The confirmed Cc addresses; may be empty."},
        },
        "required": ["id", "content", "to", "cc"],
        "additionalProperties": False,
    },
    "annotations": {"readOnlyHint": False, "destructiveHint": True},
}


class SendError(RuntimeError):
    """A definite refusal or failure; safe to report to assistant-state."""


class UnknownSendOutcome(RuntimeError):
    """The request may have reached the mail server; do not retry automatically."""


def _text(value) -> str:
    return " ".join(str(value or "").split())


def _tool_payload(result: dict) -> dict:
    """Decode the one JSON text block used by assistant-state and Goose tool calls."""
    if result.get("isError") or result.get("is_error"):
        message = " ".join(
            str(block.get("text") or "")
            for block in result.get("content") or [] if isinstance(block, dict)
        ).strip()
        raise SendError(message or "the tool refused the operation")
    for block in result.get("content") or []:
        if not isinstance(block, dict) or block.get("type") != "text":
            continue
        try:
            payload = json.loads(block.get("text") or "")
        except (TypeError, ValueError) as exc:
            raise SendError("the tool returned malformed JSON") from exc
        if isinstance(payload, dict):
            return payload
    structured = result.get("structuredContent") or result.get("structured_content")
    if isinstance(structured, dict):
        return structured
    raise SendError("the tool returned no JSON object")


def _recipients(raw, field: str) -> list[str]:
    try:
        rows = json.loads(raw) if isinstance(raw, str) else raw
    except (TypeError, ValueError) as exc:
        raise SendError(f"the {field} recipient list was not readable") from exc
    if not isinstance(rows, list):
        raise SendError(f"the {field} recipient list was not a list")
    addresses = []
    for row in rows:
        if not isinstance(row, dict) or set(row) - {"label", "email"}:
            raise SendError(f"the {field} recipient list had an invalid entry")
        address = row.get("email")
        if not isinstance(address, str) or not ADDR_SPEC.match(address.strip()):
            raise SendError(f"the {field} recipient list had an invalid address")
        addresses.append(address.strip())
    return addresses


def _confirmed(value: str, field: str, *, required: bool) -> str:
    addresses = [addr.strip() for _name, addr in getaddresses([value or ""])
                 if addr.strip()]
    if required and not addresses:
        raise SendError("refusing to send: no recipient")
    if any(not ADDR_SPEC.match(addr) for addr in addresses):
        raise SendError(f"the confirmed {field} envelope had an invalid address")
    return ", ".join(addresses)


def validate_action(action: dict, to: str, cc: str) -> dict:
    """Return the unchanged arguments only when every send invariant holds."""
    if not isinstance(action, dict):
        raise SendError("the server returned no send action")
    if action.get("extensionName") != SEND_EXTENSION or action.get("name") != SEND_TOOL:
        raise SendError("refusing to run an action other than the allowlisted mail send")
    arguments = action.get("arguments")
    if not isinstance(arguments, dict):
        raise SendError("the send action had no arguments")
    extra = set(arguments) - SEND_ARGUMENTS
    if extra:
        raise SendError(f"refusing to send: unexpected argument {sorted(extra)[0]}")
    expected_to = _confirmed(to, "To", required=True)
    expected_cc = _confirmed(cc, "Cc", required=False)
    if ", ".join(_recipients(arguments.get("to"), "To")) != expected_to:
        raise SendError("refusing to send: the To recipients are not the ones confirmed")
    actual_cc = ", ".join(_recipients(arguments.get("cc", []), "Cc"))
    if actual_cc != expected_cc:
        raise SendError("refusing to send: the Cc recipients are not the ones confirmed")
    return arguments


def _rpc_result(reply: dict, method: str) -> dict:
    if not isinstance(reply, dict):
        raise SendError(f"{method} returned no response")
    if reply.get("error"):
        error = reply["error"]
        message = error.get("message", str(error)) if isinstance(error, dict) else str(error)
        raise SendError(f"{method}: {message}")
    result = reply.get("result")
    if not isinstance(result, dict):
        raise SendError(f"{method} returned no result")
    return result


def _report(state_rpc, item_id: str, content: str, verdict: str, error: str = "") -> None:
    arguments = {"id": item_id, "content": content, "verdict": verdict}
    if error:
        arguments["error"] = _text(error)[:300]
    result = state_rpc("tools/call", {"name": "state_prepared", "arguments": arguments})
    _tool_payload(result)


def call_tool(arguments: dict, state_rpc, acp_factory) -> dict:
    """Execute one confirmed send, or raise SendError/UnknownSendOutcome.

    `state_rpc` and `acp_factory` are injected so the security boundaries and outcome
    handling are tested without a live mail server. The production wiring is in
    `grouse_tools.__init__`.
    """
    if not isinstance(arguments, dict) or set(arguments) != {"id", "content", "to", "cc"}:
        raise SendError("id, content, to and cc are required; no other arguments are accepted")
    item_id = str(arguments.get("id") or "").strip()
    content = str(arguments.get("content") or "").strip()
    to = str(arguments.get("to") or "").strip()
    cc = str(arguments.get("cc") or "").strip()
    if not item_id or not content:
        raise SendError("id and content are required")
    # Validate the confirmed envelope before assistant-state marks the row `sending`.
    _confirmed(to, "To", required=True)
    _confirmed(cc, "Cc", required=False)

    prepared = state_rpc("tools/call", {"name": "state_prepared", "arguments": {
        "id": item_id, "content": content, "verdict": "send",
    }})
    payload = _tool_payload(prepared)
    try:
        send_arguments = validate_action(payload.get("action"), to, cc)
    except SendError as exc:
        # assistant-state marked the row `sending` when it returned the action. A
        # definite validation refusal must clear that state; an ambiguous outcome may not.
        _report(state_rpc, item_id, content, "send_failed", str(exc))
        raise

    try:
        acp = acp_factory(timeout=60)
        created = _rpc_result(acp.call("session/new", {
            "cwd": os.environ.get("GOOSE_WORKING_DIR", "/workspace"),
            "mcpServers": [],
            "_meta": {"hidden": True, "client": "grouse-tools"},
        }), "session/new")
        session_id = created.get("sessionId")
        if not isinstance(session_id, str) or not session_id:
            raise SendError("session/new returned no session id")
        _rpc_result(acp.call("session/set_mode", {
            "sessionId": session_id, "modeId": "auto",
        }, session=session_id), "session/set_mode")
    except UnknownSendOutcome:
        raise
    except Exception as exc:
        _report(state_rpc, item_id, content, "send_failed", str(exc))
        raise SendError(f"not sent: {exc}") from exc

    request = {
        "sessionId": session_id,
        "extensionName": SEND_EXTENSION,
        "name": SEND_TOOL,
        "arguments": send_arguments,
    }
    try:
        reply = acp.call("_goose/unstable/tools/call", request, session=session_id)
    except Exception as exc:
        # No response is not proof of failure. Leave the row `sending` and make the
        # user check Sent; assistant-state's existing bounded timeout governs retry.
        raise UnknownSendOutcome(
            f"the send outcome is unknown ({exc}); check Sent before trying again"
        ) from exc

    try:
        result = _rpc_result(reply, "mail send")
        _tool_payload(result)
    except SendError as exc:
        _report(state_rpc, item_id, content, "send_failed", str(exc))
        raise

    try:
        _report(state_rpc, item_id, content, "sent")
    except Exception as exc:
        # The mail IS sent; only the bookkeeping failed. Never let that become a
        # "Not sent" answer that invites a duplicate. The client sees CHECK SENT.
        return {
            "content": [{"type": "text", "text":
                f"Sent, but the board was not updated ({exc}); check Sent before trying again"}],
            "isError": True,
        }
    return {
        "content": [{"type": "text", "text": json.dumps({
            "sent": True, "id": item_id, "to": to, "cc": cc,
        })}],
        "isError": False,
    }
