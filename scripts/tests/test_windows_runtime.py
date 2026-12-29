"""Independent runtime-profile mutation cases; no network or real DLLs."""
import hashlib
from pathlib import Path
import runpy
import tempfile
import unittest

M = runpy.run_path(str(Path(__file__).resolve().parents[1] / "verify-windows-runtime.py"))
RuntimePin = M["RuntimePin"]
verify_runtime = M["verify_runtime"]


def sha(data):
    return hashlib.sha256(data).hexdigest()


class RuntimeVerification(unittest.TestCase):
    def fixture(self, root, key):
        dll = "pdfium.dll" if key == "pdfium" else "libmpv-2.dll"
        dll_data = b"synthetic DLL"
        notices = {"LICENSE": b"synthetic license", "include/x.h": b"header"}
        if key == "mpv":
            notices["libbluray.jar"] = b"synthetic companion"
        manifest = root / "pin.sha256"
        entries = dict(notices)
        if key == "mpv":
            entries[dll] = dll_data
        manifest.write_text("".join(f"{sha(data)}  {name}\n"
                                    for name, data in sorted(entries.items())), encoding="ascii")
        pin = RuntimePin(key, dll, sha(dll_data), sha(b"archive"), "https://example.invalid/pin",
                         manifest, len(entries))
        profile = root / "profile"
        profile.mkdir()
        (profile / dll).write_bytes(dll_data)
        notice_root = profile / pin.notices
        for name, data in notices.items():
            path = notice_root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        (notice_root / "SOURCE.txt").write_bytes(M["source_record"](pin))
        (notice_root / "UPSTREAM-SHA256SUMS.txt").write_bytes(manifest.read_bytes())
        runtime = {dll: pin.dll_sha}
        if key == "mpv":
            (profile / "libbluray.jar").write_bytes(notices["libbluray.jar"])
            runtime["libbluray.jar"] = sha(notices["libbluray.jar"])
        (profile / pin.reference).write_bytes(M["reference_record"](pin, runtime))
        return profile, pin

    def test_verifies_pins_and_detects_dll_and_companion_tamper(self):
        for key in ("pdfium", "mpv"):
            with tempfile.TemporaryDirectory() as tmp:
                profile, pin = self.fixture(Path(tmp), key)
                self.assertEqual(verify_runtime(profile, pin)["dll_sha256"], pin.dll_sha)
                member = profile / ("libbluray.jar" if key == "mpv" else pin.dll)
                member.write_bytes(b"tampered")
                with self.assertRaises(ValueError):
                    verify_runtime(profile, pin)

    def test_rejects_missing_or_changed_notices_reference_and_unexpected_member(self):
        for rel, value in (("LICENSE", b"changed"), ("include/x.h", None),
                           ("SOURCE.txt", b"false provenance"), ("extra", b"extra"),
                           ("../REFERENCE", b"wrong ref")):
            with tempfile.TemporaryDirectory() as tmp:
                profile, pin = self.fixture(Path(tmp), "pdfium")
                file = profile / pin.reference if rel == "../REFERENCE" else profile / pin.notices / rel
                if value is None:
                    file.unlink()
                else:
                    file.write_bytes(value)
                with self.assertRaises((ValueError, OSError)):
                    verify_runtime(profile, pin)

    def test_manifest_rejects_duplicate_case_alias_and_traversal(self):
        for name in ("../bad", "A/../bad", "bad//member", "/absolute", "path\\outside", "license"):
            text = f"{sha(b'x')}  LICENSE\n{sha(b'y')}  {name}\n"
            with self.assertRaises(ValueError):
                M["parse_manifest"](text.encode("ascii"), 2)
