"""Host coverage for the offline decoder, including hostile paths and bad slots."""
from pathlib import Path
import runpy
import struct
import tempfile
import unittest
import zlib

recover = runpy.run_path(str(Path(__file__).with_name("recover-home.py")))


def record(path, data=b"", mode=0o100600):
    name = path.encode()
    return struct.pack("<5I", mode, 1000, 1000, len(name), len(data)) + name + data


class RecoveryTests(unittest.TestCase):
    def test_reject_ambiguous_or_escaping_paths(self):
        note = record("/home/note")
        for data in [note + note, note[:-1], record("/home/../escape"),
                     record("/home//other"), record("/home/missing/child"),
                     note + record("/home/note/child"), record("/home/a", b"x", 0o40755),
                     record("/home/link", b"/etc", 0o120777)]:
            with self.subTest(data=data), self.assertRaises(ValueError):
                recover["entries"](data)

    def test_no_clobber(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "saved"
            files = recover["entries"](record("/home/d/a", b"ok") + record("/home/d", mode=0o40755))
            recover["extract"](files, out)
            with self.assertRaises(FileExistsError):
                recover["extract"]({"/home/d/a": b"wrong"}, out)
            self.assertEqual((out / "d/a").read_bytes(), b"ok")

    def test_bad_newer_tree_with_valid_crc(self):
        with tempfile.TemporaryDirectory() as tmp:
            disk = Path(tmp) / "home"
            with disk.open("wb") as image:
                image.write(recover["MARKER"])
                image.truncate(4096 * 512)
                for gen, payload in [(1, record("/home/a", b"intact")), (2, record("/home/../b"))]:
                    image.seek((1 + (gen % 2) * 2047) * 512)
                    header = struct.pack("<8sQI", b"KUIHOME1", gen, len(payload))
                    crc = zlib.crc32(header + payload)
                    image.write((header + struct.pack("<I", crc)).ljust(512, b"\0") + payload)
            self.assertEqual(recover["snapshots"](disk), {1: {"/home/a": b"intact"}})


if __name__ == "__main__":
    unittest.main()
