"""Release checks must fail even if the uploader omitted a manifest entry too."""
import contextlib
import hashlib
import io
import json
import os
import runpy
import socket
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import MagicMock, patch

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


def fake_download(folder, corrupt=None):
    def download(args, **kwargs):
        if args[-2:] != ["--output", "-"] or args[args.index("--repo") + 1] != release["REPOSITORY"]:
            raise AssertionError(args)
        name = args[args.index("--pattern") + 1]
        proc = MagicMock()
        proc.__enter__.return_value = proc
        proc.stdout = io.BytesIO(b"xxxx" if name == corrupt else (folder / name).read_bytes())
        proc.wait.return_value = 0
        return proc
    return download


class BundleTests(unittest.TestCase):
    def test_capture_under_long_checkout_and_tmpdir(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp).resolve() / ("x" * 120)
            folder.mkdir()
            image = folder / "release.iso"
            runtime = []

            @contextlib.contextmanager
            def boot(temp, label, *, captures, boot_iso):
                runtime.append(temp)
                self.assertEqual(captures, folder)
                self.assertEqual(boot_iso, image)
                self.assertTrue((temp / "state").is_file())

                def snap(name):
                    (captures / f"{name}.png").write_bytes(b"\x89PNG\r\n\x1a\n" + name.encode())

                with socket.socket(socket.AF_UNIX) as sock:
                    sock.bind(str(temp / "qmp"))
                    yield lambda *keys: None, snap

            with patch("runpy.run_path", return_value={"boot": boot}), patch(
                "tempfile.tempdir", str(folder)
            ):
                release["capture"](image, folder)
            self.assertFalse(runtime[0].exists())
            self.assertEqual(sorted(p.name for p in folder.iterdir()), sorted(release["SCENES"]))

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
        asset = {"name": "SHA256SUMS", "id": "one", "state": "uploaded", "digest": "sha256:abc"}
        data = {"databaseId": 123, "tagName": tag, "isDraft": True, "assets": [asset]}
        output.side_effect = [commit, json.dumps(data)]
        expected = {"SHA256SUMS": (10, "sha256:abc")}
        self.assertEqual(release["snapshot"](tag, True, expected, commit), (123, ["one"]))
        self.assertIn("repos/zeyadhost/kui/commits/refs/tags/v0.0.0", output.call_args_list[0][0][0])
        self.assertIn("github.com/zeyadhost/kui", output.call_args[0][0])
        for changes in [{"tagName": "other"}, {"isDraft": False}, {"assets": []},
                        {"assets": [dict(asset, size=11)]},
                        {"assets": [dict(asset, digest="sha256:changed")]}]:
            output.side_effect = [commit, json.dumps({**data, **changes})]
            with self.assertRaises(SystemExit):
                release["snapshot"](tag, True, expected, commit)
        output.side_effect = ["f" * 40]
        with self.assertRaisesRegex(SystemExit, "GitHub tag"):
            release["snapshot"](tag, False, expected, commit)

    @patch("subprocess.run")
    @patch("subprocess.check_output")
    @patch("subprocess.Popen")
    def test_download_without_cli_digests(self, popen, output, run):
        tag, commit = "v0.0.0", "c" * 40
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            image = write_bundle(folder, tag, commit)

            def record(index):
                assets = [{"name": p.name, "state": "uploaded", "id": f"{index}-{p.name}"}
                          for p in folder.iterdir()]
                return json.dumps({"databaseId": 1, "tagName": tag, "isDraft": True, "assets": assets})

            popen.side_effect = fake_download(folder)
            output.side_effect = [commit, record(1), commit, record(1)]
            with patch("builtins.print"):
                release["check_upload"](tag, folder, True)
            output.side_effect = [commit, record(1), commit, record(2)]
            with self.assertRaisesRegex(SystemExit, "replaced"):
                release["check_upload"](tag, folder, True)
            output.side_effect = [commit, record(1), "d" * 40]
            with self.assertRaisesRegex(SystemExit, "GitHub tag"):
                release["check_upload"](tag, folder, True)
            popen.side_effect = fake_download(folder, corrupt=image.name)
            output.side_effect = [commit, record(1)]
            with self.assertRaisesRegex(SystemExit, "Downloaded asset differs"):
                release["check_upload"](tag, folder, True)

    @patch("subprocess.Popen")
    def test_download_stops_at_first_excess_byte(self, popen):
        proc = popen.return_value.__enter__.return_value
        limit = 65540
        proc.stdout = io.BytesIO(b"x" * (limit * 2))
        with self.assertRaisesRegex(SystemExit, "exceeds staged size"):
            release["check_stream"]("v0.0.0", "SHA256SUMS", limit, "unused")
        self.assertEqual(proc.stdout.tell(), limit + 1)
        proc.kill.assert_called_once()

    @patch("subprocess.Popen")
    def test_short_or_failed_download(self, popen):
        proc = popen.return_value.__enter__.return_value
        expected = "sha256:" + hashlib.sha256(b"test").hexdigest()
        for payload, status, reason in [(b"tes", 0, "differs"), (b"test", 1, "failed")]:
            with self.subTest(status=status):
                proc.stdout = io.BytesIO(payload)
                proc.wait.return_value = status
                with self.assertRaisesRegex(SystemExit, reason):
                    release["check_stream"]("v0.0.0", "SHA256SUMS", 4, expected)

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
                assets = [{"name": p.name, "state": "uploaded", "id": p.name} for p in staged.iterdir()]
                record = json.dumps({"databaseId": 1, "tagName": tag, "isDraft": draft, "assets": assets})

                with patch("subprocess.run"), patch(
                    "subprocess.Popen", side_effect=fake_download(replacement)
                ), patch(
                    "subprocess.check_output", side_effect=[commit, record]
                ), patch("zipfile.ZipFile", wraps=zipfile.ZipFile) as opened:
                    with self.assertRaisesRegex(SystemExit, "Downloaded asset differs"):
                        release["check_upload"](tag, staged, draft)
                    self.assertEqual(opened.call_count, 1, "only the trusted ZIP may be opened")

    def test_local_replacement_before_checksum(self):
        tag, commit = "v0.0.0", "a" * 40
        with tempfile.TemporaryDirectory() as tmp:
            staged = Path(tmp) / tag
            staged.mkdir()
            image = write_bundle(staged, tag, commit)
            run = subprocess.run

            def swap(args, **kwargs):
                # The archive has passed. A replacement with only an ISO
                # and its own one-line manifest also passes sha256sum alone.
                self.assertEqual(args, ["sha256sum", "-c", "SHA256SUMS"])
                staged.rename(Path(tmp) / "previous")
                staged.mkdir()
                image.write_bytes(b"replacement")
                (staged / "SHA256SUMS").write_text(f'{release["digest"](image)}  {image.name}\n')
                return run(args, **kwargs, stdout=subprocess.PIPE)

            with patch("subprocess.run", side_effect=swap) as checksum:
                with self.assertRaisesRegex(SystemExit, "replaced"):
                    release["verify"](staged, tag)
                checksum.assert_called_once()
                self.assertNotEqual(checksum.call_args.kwargs["cwd"], staged)

    def test_staging_replaced_after_local_validation(self):
        # GitHub already has B's assets but the tag still points to A.
        # Switch the local directory between reading A's commit and hashing.
        tag, commit = "v0.0.0", "a" * 40
        for draft in (True, False):
            with self.subTest(draft=draft), tempfile.TemporaryDirectory() as tmp:
                staged = Path(tmp) / tag
                staged.mkdir()
                write_bundle(staged, tag, commit)
                assets = [{"name": p.name, "state": "uploaded", "id": p.name} for p in staged.iterdir()]
                record = json.dumps({"databaseId": 1, "tagName": tag, "isDraft": draft, "assets": assets})
                previous = Path(tmp) / "previous"

                def swap(args, previous=previous, staged=staged, **kwargs):
                    if args[0] == "sha256sum":
                        if not previous.exists():
                            staged.rename(previous)
                            staged.mkdir()
                            write_bundle(staged, tag, "b" * 40)
                        return

                with patch("subprocess.run", side_effect=swap), patch(
                    "subprocess.Popen", side_effect=fake_download(staged)
                ), patch(
                    "subprocess.check_output", side_effect=[commit, record, commit, record]
                ), self.assertRaisesRegex(SystemExit, "Downloaded asset differs|replaced"):
                    release["check_upload"](tag, staged, draft)
                self.assertTrue(previous.exists())

    def test_xbox_release_uses_same_commit_and_requires_all_media(self):
        tag, commit = "v0.5.0", "a" * 40
        name = f"kui-{tag}-xbox360.zip"
        self.assertIn(name, release["names"](tag))
        self.assertEqual(len(release["names"]("v0.4.0")), 3)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / "media"
            source.mkdir()
            for filename in release["XBOX_FILES"]:
                (source / filename).write_text(filename)
            bundle = root / "bundle"
            bundle.mkdir()
            archive = bundle / name
            release["package_xbox"](source, archive, commit)
            write_bundle(bundle, tag, commit)
            self.assertEqual(release["verify"](bundle, tag), commit)
            release["package_xbox"](source, archive, "b" * 40)
            write_bundle(bundle, tag, commit)
            with self.assertRaisesRegex(SystemExit, "Xbox 360"):
                release["verify"](bundle, tag)
            with zipfile.ZipFile(archive, "w") as partial:
                partial.writestr("COMMIT.txt", commit + "\n")
                for filename in release["XBOX_FILES"]:
                    if filename != "se98.bin":
                        partial.write(source / filename, filename)
            write_bundle(bundle, tag, commit)
            with self.assertRaisesRegex(SystemExit, "Xbox 360"):
                release["verify"](bundle, tag)
            archive.unlink()
            with self.assertRaisesRegex(SystemExit, "Missing or empty"):
                release["verify"](bundle, tag)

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
