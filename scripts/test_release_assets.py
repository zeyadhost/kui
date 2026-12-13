"""Release checks must fail even if the uploader omitted a manifest entry too."""
from pathlib import Path
import runpy
import tempfile
import unittest

release = runpy.run_path(str(Path(__file__).with_name("release-assets.py")))


class BundleTests(unittest.TestCase):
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
