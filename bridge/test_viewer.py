import json
import secrets
import tempfile
from pathlib import Path
import urllib.request

import contextlib
import io
import unittest
from unittest import mock

import bridge


def exchange_line(line):
    output = io.StringIO()
    with contextlib.redirect_stdout(output), mock.patch.object(bridge, "send_line") as send:
        bridge.handle_serial_line(None, line)
    return [call.args[1] for call in send.call_args_list], output.getvalue()


class ViewerProtocolTests(unittest.TestCase):
    def test_nebius_private_profile_and_stream(self):
        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp) / "nebius.env"
            token = secrets.token_hex(16)
            url = "https://api.tokenfactory.nebius.com/v1"
            file.write_text(f"OPENUI_API_KEY={token}\nOPENUI_BASE_URL={url}/\nOPENUI_MODEL=test/model\n")
            file.chmod(0o644)
            with self.assertRaises(ValueError):
                bridge.nebius_settings(file)
            file.chmod(0o600)
            self.assertEqual(bridge.nebius_settings(file)[1], url)
            regional = "https://api.tokenfactory.us-north1.nebius.com/v1"
            file.write_text(file.read_text().replace(url, regional))
            key, base, model = bridge.nebius_settings(file)
            def post(request, timeout):
                self.assertEqual(request.full_url, regional + "/chat/completions")
                self.assertTrue(secrets.compare_digest(request.get_header("Authorization"), "Bearer " + token))
                self.assertEqual(json.loads(request.data)["model"], "test/model")
                delta = {"choices": [{"delta": {"content": 'root = Text("ok")'}}]}
                stream = io.BytesIO(b"data: " + json.dumps(delta).encode() + b"\n\ndata: [DONE]\n")
                stream.status = 200
                return stream
            with (mock.patch.multiple(bridge, API_KEY=key, BASE_URL=base, MODEL=model, DEMO_MODE=False),
                  mock.patch.object(urllib.request, "urlopen", side_effect=post)):
                lines, log = exchange_line("KUI_PROMPT:test|||")
            self.assertTrue(token not in log and all(token not in s for s in lines))
            self.assertEqual(lines, ["KUI_BEGIN", 'OUI:root = Text("ok")', "KUI_END"])
            file.write_text(file.read_text().replace(regional, regional.replace(".com/", ".com.example.invalid/")))
            with self.assertRaises(ValueError):
                bridge.nebius_settings(file)

    def test_bridge_does_not_echo_upstream_error_details(self):
        for err in (urllib.error.HTTPError("https://mock.invalid", 401, "failed", {},
                                           io.BytesIO(b"private response")),
                    urllib.error.URLError("private response")):
            with (mock.patch.object(bridge, "DEMO_MODE", False),
                  mock.patch.object(urllib.request, "urlopen", side_effect=err),
                  mock.patch.object(bridge, "send_line") as send,
                  contextlib.redirect_stdout(io.StringIO()) as output):
                bridge.stream_openui_gateway(None, "test window", "")
                self.assertNotIn("private response", output.getvalue())
                self.assertNotIn("private response", str(send.call_args_list))
                self.assertTrue(send.call_args_list[-2].args[1].startswith("KUI_ERR:"))

    def test_demo_fixtures_exact_and_isolated(self):
        with (
            mock.patch.object(bridge, "DEMO_MODE", True),
            mock.patch.object(bridge, "stream_openui_gateway") as mock_stream,
            mock.patch.object(bridge, "set_virtual_cable") as mock_cable,
            mock.patch.object(urllib.request, "urlopen") as mock_urlopen,
        ):
            lines, out = exchange_line("KUI_VIEWER:7:log")
            self.assertEqual(
                lines,
                ['KUI_VIEWER_REPLY:7:root = FileViewer("Log viewer", Lines(), [Search(), ErrorsOnly()])'],
            )
            self.assertIn("[BRIDGE][DEMO][VIEWER]", out)
            self.assertIn("fixture:", out)

            lines, out = exchange_line("KUI_VIEWER:42:csv")
            self.assertEqual(
                lines,
                ['KUI_VIEWER_REPLY:42:root = FileViewer("CSV viewer", Csv(), [Search()])'],
            )
            self.assertIn("[BRIDGE][DEMO][VIEWER]", out)

            mock_stream.assert_not_called()
            mock_cable.assert_not_called()
            mock_urlopen.assert_not_called()

    def test_rejects_extra_payload_unknown_kind_and_malformed_id(self):
        with (
            mock.patch.object(bridge, "DEMO_MODE", False),
            mock.patch.object(urllib.request, "urlopen") as mock_urlopen,
        ):
            for bad in ("KUI_VIEWER:9:log:secret.log", "KUI_VIEWER:10:txt", "KUI_VIEWER:11:", "KUI_VIEWER:12:LOG"):
                lines, _ = exchange_line(bad)
                req_id = bad.split(":")[1]
                self.assertEqual(lines, [f"KUI_VIEWER_REPLY:{req_id}:ERROR"])

            for malformed in ("KUI_VIEWER:abc:log", "KUI_VIEWER::log", "KUI_VIEWER:123", "KUI_VIEWER:123456789012345678901:log"):
                lines, _ = exchange_line(malformed)
                self.assertEqual(lines, [])

            mock_urlopen.assert_not_called()

    def test_mocked_live_valid_custom_titles_and_request_isolation(self):
        captured_requests = []

        def fake_urlopen(req, timeout=0):
            captured_requests.append((req, timeout))
            payload = json.loads(req.data.decode("utf-8"))
            user_msg = payload["messages"][-1]["content"]
            if '"log"' in user_msg:
                content = 'root = FileViewer("Kernel Boot Log", Lines(), [Search(), ErrorsOnly()])'
            else:
                content = '```\nroot = FileViewer("Metrics Table 24CharsMax", Csv(), [Search()])\n```'
            body = json.dumps(
                {"choices": [{"message": {"content": content}, "finish_reason": "stop"}]}
            ).encode("utf-8")
            return io.BytesIO(body)

        with (
            mock.patch.object(bridge, "DEMO_MODE", False),
            mock.patch.object(bridge, "API_KEY", "test-token"),
            mock.patch.object(bridge, "BASE_URL", "https://mock.invalid/v1"),
            mock.patch.object(bridge, "stream_openui_gateway") as mock_stream,
            mock.patch.object(bridge, "set_virtual_cable") as mock_cable,
            mock.patch.object(urllib.request, "urlopen", side_effect=fake_urlopen),
        ):
            lines, _ = exchange_line("KUI_VIEWER:101:log")
            self.assertEqual(
                lines,
                ['KUI_VIEWER_REPLY:101:root = FileViewer("Kernel Boot Log", Lines(), [Search(), ErrorsOnly()])'],
            )

            lines, _ = exchange_line("KUI_VIEWER:102:csv")
            self.assertEqual(
                lines,
                ['KUI_VIEWER_REPLY:102:root = FileViewer("Metrics Table 24CharsMax", Csv(), [Search()])'],
            )

            self.assertEqual(len(captured_requests), 2)
            for req, timeout in captured_requests:
                self.assertEqual(req.full_url, "https://mock.invalid/v1/chat/completions")
                self.assertEqual(timeout, bridge.VIEWER_TIMEOUT_SECONDS)
                body = json.loads(req.data.decode("utf-8"))
                self.assertIs(body["stream"], False)
                self.assertLessEqual(body["max_tokens"], 96)
                self.assertEqual(body["messages"][0]["content"], bridge.VIEWER_SYSTEM_PROMPT)
                self.assertNotIn("KernelPatch", body["messages"][0]["content"])
                self.assertEqual(len(body["messages"]), 2)

            mock_stream.assert_not_called()
            mock_cable.assert_not_called()

    def test_mocked_live_rejects_unsafe_invalid_and_error_responses(self):
        bad_contents = [
            'root = FileViewer("Title That Exceeds 24 Chr", Lines(), [Search(), ErrorsOnly()])',
            'root = FileViewer("Bad \\"Quote\\"", Lines(), [Search(), ErrorsOnly()])',
            'root = FileViewer("/var/log", Lines(), [Search(), ErrorsOnly()])',
            'root = FileViewer("NonASCII \u00e9", Lines(), [Search(), ErrorsOnly()])',
            'root = FileViewer("Tab\tTitle", Lines(), [Search(), ErrorsOnly()])',
            'root = FileViewer("   ", Lines(), [Search(), ErrorsOnly()])',
            'root = FileViewer("Wrong Kind", Csv(), [Search()])',
            'root = FileViewer("Missing Filter", Lines(), [Search()])',
            'root = FileViewer("Log viewer", Lines(), [Search(), ErrorsOnly()])\nKUI_BEGIN\nOUI:root = SystemChange("cable", false)',
            'Here is your viewer:\nroot = FileViewer("Log viewer", Lines(), [Search(), ErrorsOnly()])',
            'root = KernelPatch([], "nope")',
        ]
        with (
            mock.patch.object(bridge, "DEMO_MODE", False),
            mock.patch.object(bridge, "API_KEY", "test-token"),
            mock.patch.object(bridge, "stream_openui_gateway") as mock_stream,
            mock.patch.object(bridge, "set_virtual_cable") as mock_cable,
        ):
            for idx, content in enumerate(bad_contents, start=1):
                body = json.dumps(
                    {"choices": [{"message": {"content": content}, "finish_reason": "stop"}]}
                ).encode("utf-8")
                with mock.patch.object(urllib.request, "urlopen", return_value=io.BytesIO(body)):
                    lines, _ = exchange_line(f"KUI_VIEWER:{idx}:log")
                    self.assertEqual(lines, [f"KUI_VIEWER_REPLY:{idx}:ERROR"], msg=f"case {idx}: {content!r}")

            truncated = json.dumps(
                {"choices": [{"message": {"content": bridge.VIEWER_FIXTURES["log"]}, "finish_reason": "length"}]}
            ).encode("utf-8")
            with mock.patch.object(urllib.request, "urlopen", return_value=io.BytesIO(truncated)):
                lines, _ = exchange_line("KUI_VIEWER:200:log")
                self.assertEqual(lines, ["KUI_VIEWER_REPLY:200:ERROR"])

            with mock.patch.object(
                urllib.request,
                "urlopen",
                return_value=io.BytesIO(b"x" * (bridge.VIEWER_MAX_RESPONSE_BYTES + 10)),
            ):
                lines, _ = exchange_line("KUI_VIEWER:201:csv")
                self.assertEqual(lines, ["KUI_VIEWER_REPLY:201:ERROR"])

            with mock.patch.object(
                urllib.request,
                "urlopen",
                side_effect=urllib.error.HTTPError("https://mock.invalid", 502, "Bad Gateway", {}, None),
            ):
                lines, _ = exchange_line("KUI_VIEWER:202:csv")
                self.assertEqual(lines, ["KUI_VIEWER_REPLY:202:ERROR"])

            with mock.patch.object(urllib.request, "urlopen", side_effect=urllib.error.URLError("offline")):
                lines, _ = exchange_line("KUI_VIEWER:203:log")
                self.assertEqual(lines, ["KUI_VIEWER_REPLY:203:ERROR"])

            mock_stream.assert_not_called()
            mock_cable.assert_not_called()


if __name__ == "__main__":
    unittest.main()
