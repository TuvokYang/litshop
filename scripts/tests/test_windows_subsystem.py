"""Header-only unit fixtures. Not evidence of a native Windows desktop test."""
import runpy
import struct
from pathlib import Path
import tempfile
import unittest

V = runpy.run_path(str(Path(__file__).resolve().parents[1] / "verify-windows-manifest.py"))

def pe(subsystem=2, magic=0x20b, characteristics=0x0002, optional_size=0xf0):
    b = bytearray(0x80 + 24 + optional_size + 40)
    b[:2] = b"MZ"
    struct.pack_into("<I", b, 0x3c, 0x80)
    b[0x80:0x84] = b"PE\x00\x00"
    struct.pack_into("<HH", b, 0x84, 0x8664, 1)
    struct.pack_into("<HH", b, 0x80 + 20, optional_size, characteristics)
    struct.pack_into("<H", b, 0x80 + 24, magic)
    struct.pack_into("<H", b, 0x80 + 24 + 68, subsystem)
    return b

class Subsystem(unittest.TestCase):
    def test_gui_pe32_plus(self):
        self.assertEqual(V["pe_header"](pe(), 2)[-1], {"subsystem": 2, "subsystem_name": "Windows GUI"})

    def test_gui_pe32(self):
        self.assertEqual(V["pe_header"](pe(magic=0x10b, optional_size=0xe0), 2)[-1]["subsystem"], 2)

    def test_gui_cui_rejected(self):
        with self.assertRaisesRegex(ValueError, "expected Windows GUI subsystem 2, got 3"):
            V["pe_header"](pe(subsystem=3), 2)

    def test_cli_cui(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "cli.exe"
            path.write_bytes(pe(subsystem=3))
            self.assertEqual(V["verify_cli"](path)["subsystem"], 3)

    def test_cli_gui_rejected(self):
        with self.assertRaisesRegex(ValueError, "expected Windows CUI subsystem 3, got 2"):
            V["pe_header"](pe(), 3)

    def test_bad_magic(self):
        with self.assertRaises(ValueError):
            V["pe_header"](pe(magic=0x9999), 2)

    def test_truncated(self):
        with self.assertRaises(ValueError):
            V["pe_header"](pe()[:0x80 + 24 + 69], 2)

    def test_dll_rejected(self):
        with self.assertRaises(ValueError):
            V["pe_header"](pe(characteristics=0x2002), 2)

    def test_section_table_required(self):
        with self.assertRaises(ValueError):
            V["pe_header"](pe()[:-1], 2)

    def test_wrong_header_signature(self):
        b = pe()
        b[0x80:0x84] = b"FAIL"
        with self.assertRaises(ValueError):
            V["pe_header"](b, 2)

    def test_manifest_still_required(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "gui.exe"
            path.write_bytes(pe())
            with self.assertRaisesRegex(ValueError, "no embedded resource directory"):
                V["verify"](path)

if __name__ == "__main__":
    unittest.main()
