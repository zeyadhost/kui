"""Release checks must fail even if the uploader omitted a manifest entry too."""
import hashlib
import json
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch

release = runpy.run_path(str(Path(__file__).with_name("release-assets.py")))


class BundleTests(unittest.TestCase):
    def test_streaming_hash(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "large"
            payload = b"a" * (1024 * 1024 + 1)
            path.write_bytes(payload)
            self.assertEqual(release["digest"](path), hashlib.sha256(payload).hexdigest())

    @patch("subprocess.check_output")
    def test_draft_identity_and_contents(self, output):
        tag = "v0.0.0"
        asset = dict(name="SHA256SUMS", id="one", state="uploaded", digest="sha256:abc")
        data = dict(databaseId=123, tagName=tag, isDraft=True, assets=[asset])
        output.return_value = json.dumps(data)
        expected = {"SHA256SUMS": "sha256:abc"}
        self.assertEqual(release["snapshot"](tag, True, expected), (123, ["one"]))
        self.assertIn("github.com/zeyadhost/kui", output.call_args[0][0])
        for changes in [dict(tagName="other"), dict(isDraft=False), dict(assets=[]),
                        dict(assets=[dict(asset, digest="sha256:changed")])]:
            output.return_value = json.dumps({**data, **changes})
            with self.assertRaises(SystemExit):
                release["snapshot"](tag, True, expected)

    @patch("subprocess.run")
    @patch("subprocess.check_output")
    def test_replaced_asset_invalidates_download(self, output, run):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            record = dict(databaseId=1, tagName="v0.0.0", isDraft=True)
            path = folder / "SHA256SUMS"
            path.write_bytes(b"test")
            asset = dict(name=path.name, state="uploaded", digest="sha256:" + release["digest"](path))
            output.side_effect = [json.dumps(dict(record, assets=[dict(asset, id=i)])) for i in (1, 2)]

            def download(args, **kwargs):
                self.assertIn("github.com/zeyadhost/kui", args)
                (Path(args[args.index("--dir") + 1]) / path.name).write_bytes(path.read_bytes())

            run.side_effect = download
            with patch.dict(release["check_upload"].__globals__, verify=lambda *_: None):
                with self.assertRaisesRegex(SystemExit, "replaced"):
                    release["check_upload"]("v0.0.0", folder, True)

    def test_incomplete_upload(self):
        tag = "v0.0.0"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            manifest = root / "SHA256SUMS"
            payloads = [root / name for name in release["names"](tag)]
            for path in payloads:
                path.write_bytes(b"test")
            for missing in [*payloads, manifest]:
                with self.subTest(asset=missing.name):
                    manifest.write_text("".join(
                        f'{release["digest"](path)}  {path.name}\n'
                        for path in payloads if path != missing
                    ))
                    missing.unlink()
                    with self.assertRaisesRegex(SystemExit, "Missing or empty"):
                        release["verify"](root, tag)
                    missing.write_bytes(b"test")
            manifest.write_text("incomplete\n")
            with self.assertRaisesRegex(SystemExit, "must cover"):
                release["verify"](root, tag)


if __name__ == "__main__":
    unittest.main()
