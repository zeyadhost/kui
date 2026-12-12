"""Host coverage for the offline decoder, including hostile paths and bad slots."""
from pathlib import Path
import runpy
import io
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

    def test_link_safety(self):
        def v2(name, data, aliases=(), mode=0o100600):
            item = record(name, data, mode)
            links = b"".join(bytes([len(a)]) + a for a in aliases)
            return item[:20] + struct.pack("<3qI", 1, 2, 3, len(aliases)) + item[20:] + links

        for alias in [b"/home/../escape", b"/home/a", b"/home/missing/a", b"/etc/passwd"]:
            with self.subTest(alias=alias), self.assertRaises(ValueError):
                recover["entries"](v2("/home/a", b"x", [alias]), True)
        item = v2("/home/z", b"ok", [b"/home/a"])
        symbolic = v2("/home/link", b"../../outside", mode=0o120777)
        with self.assertRaises(ValueError):
            recover["entries"](item[:-1], True)
        with self.assertRaises(ValueError):
            recover["entries"](symbolic + v2("/home/link/escape", b"x"), True)
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "saved"
            recover["extract"](recover["entries"](item + symbolic, True), out)
            self.assertTrue((out / "z").samefile(out / "a"))
            self.assertFalse((out / "link").is_symlink())
            self.assertEqual((out / "link").read_bytes(), b"../../outside")

    def test_indexed_pages(self):
        page = b"P" * 4096
        crc = zlib.crc32(page)
        name = b"/home/big"

        def read(*refs):
            catalog = struct.pack("<5I3qI", 0o100600, 1000, 1000, len(name),
                                  len(refs) * 4096 + 1, 0, 0, 0, 0) + name
            catalog += b"".join(struct.pack("<II", index, checksum) for index, checksum in refs)
            return recover["entries"](catalog + b"!", True, io.BytesIO(page), 4096, 4096)

        self.assertEqual(read((0, crc))["/home/big"], page + b"!")
        for refs in [[(1, crc)], [(0, crc + 1)], [(0, crc), (0, crc)]]:
            with self.subTest(refs=refs), self.assertRaises(ValueError):
                read(*refs)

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
