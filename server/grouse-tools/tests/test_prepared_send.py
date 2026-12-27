"""Prepared send: one allowlisted action, exact recipients, honest outcome handling."""
import copy
import json
import pathlib
import sys
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
sys.path.insert(0, str(ROOT / "vendor"))

from grouse_tools import prepared_send  # noqa: E402


def result(payload, error=False):
    return {"content": [{"type": "text", "text": json.dumps(payload)}], "isError": error}


def action():
    return {
        "extensionName": "nextcloud",
        "name": "nextcloud__nc_mail_send_message",
        "arguments": {
            "account_id": 7,
            "to": json.dumps([{"label": "Pat", "email": "pat@example.org"}]),
            "cc": json.dumps([{"label": "Sam", "email": "sam@example.org"}]),
            "subject": "Re: question",
            "body": "The exact prepared body",
            "is_html": False,
            "references": "<mail@example.org>",
        },
    }


class FakeState:
    def __init__(self, prepared_action=None):
        self.prepared_action = prepared_action or action()
        self.verdicts = []

    def __call__(self, method, params):
        self.assert_method(method)
        call = params
        name = call["name"]
        arguments = call["arguments"]
        if name != "state_prepared":
            raise AssertionError(name)
        verdict = arguments["verdict"]
        self.verdicts.append(verdict)
        if verdict == "send":
            return result({"action": copy.deepcopy(self.prepared_action)})
        return result({"recorded": verdict})

    @staticmethod
    def assert_method(method):
        if method != "tools/call":
            raise AssertionError(method)


class FakeAcp:
    def __init__(self, send_reply=None, send_exception=None, new_error=False):
        self.send_reply = send_reply if send_reply is not None else {"result": result({"ok": True})}
        self.send_exception = send_exception
        self.new_error = new_error
        self.calls = []
        self.tool_request = None

    def call(self, method, params, session=""):
        self.calls.append((method, params, session))
        if method == "session/new":
            if self.new_error:
                return {"error": {"message": "no session"}}
            return {"result": {"sessionId": "hidden-1"}}
        if method == "session/set_mode":
            return {"result": {}}
        if method == "_goose/unstable/tools/call":
            self.tool_request = params
            if self.send_exception:
                raise self.send_exception
            return self.send_reply
        raise AssertionError(method)


class PreparedSend(unittest.TestCase):
    args = {"id": "item-1", "content": "hash-1",
            "to": "pat@example.org", "cc": "sam@example.org"}

    def test_success_runs_only_the_allowlisted_action_and_reports_sent(self):
        state = FakeState()
        acp = FakeAcp()
        reply = prepared_send.call_tool(self.args, state, lambda timeout: acp)
        self.assertFalse(reply["isError"])
        self.assertEqual(state.verdicts, ["send", "sent"])
        self.assertEqual([call[0] for call in acp.calls],
                         ["session/new", "session/set_mode", "_goose/unstable/tools/call"])
        self.assertEqual(acp.tool_request["extensionName"], "nextcloud")
        self.assertEqual(acp.tool_request["name"], "nextcloud__nc_mail_send_message")
        self.assertEqual(acp.tool_request["arguments"], action()["arguments"])
        self.assertEqual(acp.calls[-1][2], "hidden-1")

    def test_action_and_recipient_mismatches_never_reach_acp(self):
        bad_actions = []
        wrong_tool = action(); wrong_tool["name"] = "developer__shell"; bad_actions.append(wrong_tool)
        extra = action(); extra["arguments"]["bcc"] = "[]"; bad_actions.append(extra)
        wrong_to = action(); wrong_to["arguments"]["to"] = json.dumps(
            [{"label": "Other", "email": "other@example.org"}]); bad_actions.append(wrong_to)
        wrong_cc = action(); wrong_cc["arguments"]["cc"] = "[]"; bad_actions.append(wrong_cc)
        malformed = action(); malformed["arguments"]["to"] = json.dumps(
            [{"label": "Pat", "email": "not-an-address", "extra": True}]); bad_actions.append(malformed)

        for bad in bad_actions:
            with self.subTest(bad=bad):
                state = FakeState(bad)
                created = []
                with self.assertRaises(prepared_send.SendError):
                    prepared_send.call_tool(self.args, state,
                                            lambda timeout: created.append(True))
                self.assertEqual(created, [])
                self.assertEqual(state.verdicts, ["send", "send_failed"])

    def test_client_arguments_are_closed_before_state_is_touched(self):
        state = FakeState()
        for bad in [{**self.args, "body": "replacement"},
                    {k: v for k, v in self.args.items() if k != "content"}]:
            with self.subTest(bad=bad), self.assertRaises(prepared_send.SendError):
                prepared_send.call_tool(bad, state, lambda timeout: None)
        self.assertEqual(state.verdicts, [])

    def test_definite_send_failure_is_reported(self):
        state = FakeState()
        acp = FakeAcp(send_reply={"error": {"message": "mail refused"}})
        with self.assertRaises(prepared_send.SendError):
            prepared_send.call_tool(self.args, state, lambda timeout: acp)
        self.assertEqual(state.verdicts, ["send", "send_failed"])

    def test_session_setup_failure_is_definite_and_reported(self):
        state = FakeState()
        acp = FakeAcp(new_error=True)
        with self.assertRaises(prepared_send.SendError):
            prepared_send.call_tool(self.args, state, lambda timeout: acp)
        self.assertEqual(state.verdicts, ["send", "send_failed"])
        self.assertIsNone(acp.tool_request)

    def test_sent_bookkeeping_failure_never_claims_the_mail_was_not_sent(self):
        class BoardDown(FakeState):
            def __call__(self, method, params):
                if params["arguments"].get("verdict") == "sent":
                    self.verdicts.append("sent")
                    raise RuntimeError("board unavailable")
                return super().__call__(method, params)

        state = BoardDown()
        acp = FakeAcp()
        reply = prepared_send.call_tool(self.args, state, lambda timeout: acp)
        self.assertTrue(reply["isError"])
        message = reply["content"][0]["text"]
        self.assertIn("Sent, but the board was not updated", message)
        self.assertIn("check Sent", message)
        self.assertNotIn("Not sent", message)
        self.assertIsNotNone(acp.tool_request)

    def test_transport_timeout_is_unknown_and_not_reported_as_failure(self):
        state = FakeState()
        acp = FakeAcp(send_exception=TimeoutError("no reply"))
        with self.assertRaises(prepared_send.UnknownSendOutcome) as caught:
            prepared_send.call_tool(self.args, state, lambda timeout: acp)
        self.assertIn("check Sent", str(caught.exception))
        self.assertEqual(state.verdicts, ["send"])


if __name__ == "__main__":
    unittest.main()
