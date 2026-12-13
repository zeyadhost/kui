"""Release checks must fail even if the uploader omitted a manifest entry too."""
import hashlib
import json
import os
import shutil
import zipfile
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch

release = runpy.run_path(str(Path(__file__).with_name("release-assets.py")))


def write_bundle(folder, tag, commit):
    image = folder / f"kui-{tag}-x86_64.iso"
    image.write_bytes(b"test")
    (folder / f"kui-{tag}-desktop.png").write_bytes(b"desktop.png")
    with zipfile.ZipFile(folder / f"kui-{tag}-captures.zip", "w") as archive:
        archive.writestr("README.txt", release["capture_notes"](image, commit))
        for name in release["SCENES"]:
            archive.writestr(name, name)
    (folder / "SHA256SUMS").write_text("".join(
        f'{release["digest"](folder/name)}  {name}\n' for name in release["names"](tag)
    ))
    return image


class BundleTests(unittest.TestCase):
    def test_streaming_hash(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "large"
            payload = b"a" * (1024 * 1024 + 1)
            path.write_bytes(payload)
            self.assertEqual(release["digest"](path), hashlib.sha256(payload).hexdigest())

    @patch.dict(os.environ, KUI_BIN_DIR="/external", KUI_LINUX_ELF="/program",
                KUI_WIFI_PROBE="1", CARGO_TARGET_DIR="/shared")
    def test_standard_build_ignores_overrides(self):
        env = release["release_env"]()
        self.assertFalse(any(k.startswith("KUI_") for k in env))
        self.assertNotIn("CARGO_TARGET_DIR", env)

    @patch("subprocess.check_output")
    def test_draft_identity_and_contents(self, output):
        tag, commit = "v0.0.0", "e" * 40
        asset = dict(name="SHA256SUMS", id="one", state="uploaded", digest="sha256:abc")
        data = dict(databaseId=123, tagName=tag, isDraft=True, assets=[asset])
        output.side_effect = [commit, json.dumps(data)]
        expected = {"SHA256SUMS": "sha256:abc"}
        self.assertEqual(release["snapshot"](tag, True, expected, commit), (123, ["one"]))
        self.assertIn("repos/zeyadhost/kui/commits/refs/tags/v0.0.0", output.call_args_list[0][0][0])
        self.assertIn("github.com/zeyadhost/kui", output.call_args[0][0])
        for changes in [dict(tagName="other"), dict(isDraft=False), dict(assets=[]),
                        dict(assets=[dict(asset, digest="sha256:changed")])]:
            output.side_effect = [commit, json.dumps({**data, **changes})]
            with self.assertRaises(SystemExit):
                release["snapshot"](tag, True, expected, commit)
        output.side_effect = ["f" * 40]
        with self.assertRaisesRegex(SystemExit, "GitHub tag"):
            release["snapshot"](tag, False, expected, commit)

    @patch("subprocess.run")
    @patch("subprocess.check_output")
    def test_download_without_cli_digests(self, output, run):
        tag, commit = "v0.0.0", "c" * 40
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            image = write_bundle(folder, tag, commit)

            def record(index):
                assets = [dict(name=p.name, state="uploaded", id=f"{index}-{p.name}")
                          for p in folder.iterdir()]
                return json.dumps(dict(databaseId=1, tagName=tag, isDraft=True, assets=assets))

            def download(args, **kwargs):
                if args[0] == "sha256sum":
                    return
                self.assertIn("github.com/zeyadhost/kui", args)
                dest = Path(args[args.index("--dir") + 1])
                shutil.copytree(folder, dest, dirs_exist_ok=True)
                if corrupt:
                    (dest / image.name).write_bytes(b"changed")

            run.side_effect = download
            corrupt = False
            output.side_effect = [commit, record(1), commit, record(1)]
            with patch("builtins.print"):
                release["check_upload"](tag, folder, True)
            output.side_effect = [commit, record(1), commit, record(2)]
            with self.assertRaisesRegex(SystemExit, "replaced"):
                release["check_upload"](tag, folder, True)
            output.side_effect = [commit, record(1), "d" * 40]
            with self.assertRaisesRegex(SystemExit, "GitHub tag"):
                release["check_upload"](tag, folder, True)
            corrupt = True
            output.side_effect = [commit, record(1)]
            with self.assertRaisesRegex(SystemExit, "Downloaded asset differs"):
                release["check_upload"](tag, folder, True)

    def test_untrusted_download_is_rejected_before_opening_zip(self):
        tag, commit = "v0.0.0", "c" * 40
        for draft in (True, False):
            with self.subTest(draft=draft), tempfile.TemporaryDirectory() as tmp:
                staged, replacement = Path(tmp) / "local", Path(tmp) / "other"
                staged.mkdir()
                replacement.mkdir()
                write_bundle(staged, tag, commit)
                # Valid ZIP and matching SHA256SUMS, but for another build.
                write_bundle(replacement, tag, "d" * 40)
                assets = [dict(name=p.name, state="uploaded", id=p.name) for p in staged.iterdir()]
                record = json.dumps(dict(databaseId=1, tagName=tag, isDraft=draft, assets=assets))

                def download(args, **kwargs):
                    if args[0] == "gh":
                        dest = Path(args[args.index("--dir") + 1])
                        shutil.copytree(replacement, dest, dirs_exist_ok=True)

                with patch("subprocess.run", side_effect=download), patch(
                    "subprocess.check_output", side_effect=[commit, record]
                ), patch("zipfile.ZipFile", wraps=zipfile.ZipFile) as opened:
                    with self.assertRaisesRegex(SystemExit, "Downloaded asset differs"):
                        release["check_upload"](tag, staged, draft)
                    self.assertEqual(opened.call_count, 1, "only the trusted ZIP may be opened")

    def test_staging_replaced_after_local_validation(self):
        # GitHub already has B's assets but the tag still points to A.
        # Switch the local directory between reading A's commit and hashing.
        tag, commit = "v0.0.0", "a" * 40
        for draft in (True, False):
            with self.subTest(draft=draft), tempfile.TemporaryDirectory() as tmp:
                staged = Path(tmp) / tag
                staged.mkdir()
                write_bundle(staged, tag, commit)
                assets = [dict(name=p.name, state="uploaded", id=p.name) for p in staged.iterdir()]
                record = json.dumps(dict(databaseId=1, tagName=tag, isDraft=draft, assets=assets))
                previous = Path(tmp) / "previous"

                def swap(args, **kwargs):
                    if args[0] == "sha256sum":
                        if not previous.exists():
                            staged.rename(previous)
                            staged.mkdir()
                            write_bundle(staged, tag, "b" * 40)
                        return
                    dest = Path(args[args.index("--dir") + 1])
                    shutil.copytree(staged, dest, dirs_exist_ok=True)

                with patch("subprocess.run", side_effect=swap), patch(
                    "subprocess.check_output", side_effect=[commit, record, commit, record]
                ), self.assertRaisesRegex(SystemExit, "Downloaded asset differs|replaced"):
                    release["check_upload"](tag, staged, draft)
                self.assertTrue(previous.exists())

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
