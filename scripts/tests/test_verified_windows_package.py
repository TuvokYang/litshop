"""Evidence validator tests, synthetic receipt only; not Windows runtime evidence."""
from pathlib import Path
import copy
import hashlib
import json
import runpy
import tempfile
import struct
import zipfile
import unittest

G = runpy.run_path(str(Path(__file__).resolve().parents[1] / "package-windows-verified.py"))
VERIFY = G["verify_proof"]
R = runpy.run_path(str(Path(__file__).resolve().parents[1] / "verify-windows-runtime.py"))
V = runpy.run_path(str(Path(__file__).resolve().parents[1] / "verify-windows-manifest.py"))
from test_windows_subsystem import pe
import test_windows_runtime as runtime_fixtures


def synthetic_gui_pe():
    """Construct a synthetic PE with actual Common Controls XML resource tree."""
    xml = (b'<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">'
           b'<dependency><dependentAssembly><assemblyIdentity type="win32" '
           b'name="Microsoft.Windows.Common-Controls" version="6.0.0.0" '
           b'processorArchitecture="*" publicKeyToken="6595b64144ccf1df"/>'
           b'</dependentAssembly></dependency></assembly>')
    section = bytearray(88) + xml
    for directory, name, target in ((0, 24, 0x80000000 | 24),
                                    (24, 1, 0x80000000 | 48), (48, 1033, 72)):
        struct.pack_into("<H", section, directory + 14, 1)
        struct.pack_into("<II", section, directory + 16, name, target)
    struct.pack_into("<IIII", section, 72, 0x1000 + 88, len(xml), 0, 0)
    b = pe()
    opt = 0x80 + 24
    struct.pack_into("<II", b, opt + 112 + 16, 0x1000, len(section))
    tab = opt + 0xf0
    b[tab:tab + 8] = b".rsrc\x00\x00\x00"
    struct.pack_into("<IIII", b, tab + 8, len(section), 0x1000, len(section), 0x200)
    b.extend(bytes(0x200 - len(b)))
    b.extend(section)
    return b

class PackageGate(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.exe = self.root / "gui.exe"
        self.cli = self.root / "cli.exe"
        self.exe.write_bytes(b"synthetic test gui")
        self.cli.write_bytes(b"synthetic test cli")
        self.receipt = self.root / "ui-smoke.json"
        run_id = "test-0123456789"
        self.report = dict(schema=1,test="native-windows-visible-ui-v1",passed=True,
                           platform="win32", windows=[10,0,26100,2,""], interactive_session_id=1,
                           exe_sha256=G["digest"](self.exe), cli_sha256=G["digest"](self.cli),
                           run_id=run_id, library_name="ui-smoke-"+run_id,
                           synthetic=dict(seed_title="Seed",distractor_title="Other",added_title="Added"),
                           stages=[],artifacts=[])
        window={"title":"litshop · "+self.report["library_name"],"class":"Zed::Window","responsive":True}
        observations={"startup":{"window":window,"rows":2},
                      "initial_search":{"found":"Seed","excluded":"Other"},
                      "add":{"entered":"Added"},
                      "save":{"created":"Added","persisted_count":3,"clean_exit":True},
                      "reopen":{"window":window,"rows":3},
                      "persisted_search":{"found":"Added","excluded":["Seed","Other"],"clean_exit":True}}
        for stage in G["STAGES"]:
            f = self.root / (stage + ".png")
            # Synthetic mock file deliberately not usable as an actual screenshot.
            f.write_bytes(G["PNG"] + stage.encode().ljust(128,b"X"))
            image = dict(path=f.name,sha256=G["digest"](f))
            self.report["artifacts"].append(image)
            self.report["stages"].append(dict(name=stage,passed=True,screenshots=[image],
                                               observations=observations[stage]))
        for name in ("synthetic.ocr.json", "stdout.log"):
            f=self.root/name
            f.write_text("synthetic")
            self.report["artifacts"].append(dict(path=name,sha256=G["digest"](f)))
    def verify(self):
        self.receipt.write_text(json.dumps(self.report))
        return VERIFY(self.exe,self.cli,self.receipt)
    def prepare_bundle(self):
        # Actual verifier, synthetic pins. No mocked native Windows receipt
        # can satisfy main() on Linux or become a production release artifact.
        profile = self.root / "portable"
        profile.mkdir()
        pins = []
        for kind in ("pdfium", "mpv"):
            staging = self.root / kind
            staging.mkdir()
            files, pin = runtime_fixtures.RuntimeVerification.fixture(self, staging, kind)
            pins.append(pin)
            for member in files.iterdir():
                member.rename(profile / member.name)
        self.pins = tuple(pins)
        self.runtime = dict(R, verify_profile=lambda path: R["verify_profile"](path, self.pins))
        self.exe = profile / "litshop-gui.exe"
        self.cli = profile / "litshop.exe"
        self.exe.write_bytes(synthetic_gui_pe())
        self.cli.write_bytes(pe(subsystem=3))
        self.report["exe_sha256"] = G["digest"](self.exe)
        self.report["cli_sha256"] = G["digest"](self.cli)
        self.report["runtime_profile"] = self.runtime["verify_profile"](profile)
        self.out = self.root / "local-candidate.zip"

    def bundle(self):
        self.receipt.write_text(json.dumps(self.report))
        return G["create_local_candidate"](self.exe, self.cli, self.receipt,
                                            self.out, self.runtime, V)

    def test_local_bundle_exact_closed_runtime_members_and_pe_receipt(self):
        self.prepare_bundle()
        # Do not copy arbitrary profile files, private data or extra DLLs.
        (self.exe.parent / "not-reviewed.dll").write_bytes(b"not a pinned runtime")
        receipt = self.bundle()
        self.assertTrue(receipt["redistribution_review_required"])
        self.assertEqual(receipt["distribution"], "local_verified_candidate_only")
        with zipfile.ZipFile(self.out) as zip:
            expected = self.report["runtime_profile"]["package_members"]
            self.assertNotIn("not-reviewed.dll", zip.namelist())
            self.assertIn("pdfium.dll", expected)
            self.assertIn("libmpv-2.dll", expected)
            self.assertIn("libbluray.jar", expected)
            self.assertTrue(any(name.endswith("/LICENSE") for name in expected))
            for name, sha in expected.items():
                self.assertEqual(hashlib.sha256(zip.read(name)).hexdigest(), sha)
            runtime = json.loads(zip.read("evidence/runtime-verification.json"))
            self.assertEqual(runtime, self.report["runtime_profile"])
            self.assertFalse(runtime["native_pdf_media_load_verified"])
            manifest = json.loads(zip.read("evidence/manifest-verification.json"))
            self.assertEqual(manifest["subsystem"], 2)
            self.assertEqual(manifest["cli"]["subsystem"], 3)
            self.assertEqual(manifest["common_controls"], "6.0.0.0")
            sums = dict((name, sha) for sha, name in (line.split("  ", 1) for line in zip.read("SHA256SUMS.txt").decode().splitlines()))
            self.assertEqual(set(sums), set(zip.namelist()) - {"SHA256SUMS.txt"})
            self.assertEqual(len(zip.namelist()), len(sums) + 1)
            for name, sha in sums.items():
                self.assertEqual(hashlib.sha256(zip.read(name)).hexdigest(), sha)

    def test_missing_runtime_dll_blocks(self):
        self.prepare_bundle()
        (self.exe.parent / "pdfium.dll").unlink()
        with self.assertRaises(OSError): self.bundle()
        self.assertFalse(self.out.exists())

    def test_changed_companion_jar_blocks(self):
        self.prepare_bundle()
        (self.exe.parent / "libbluray.jar").write_bytes(b"changed")
        with self.assertRaises(ValueError): self.bundle()
        self.assertFalse(self.out.exists())

    def test_missing_original_notice_blocks(self):
        self.prepare_bundle()
        (self.exe.parent / self.pins[0].notices / "LICENSE").unlink()
        with self.assertRaises(OSError): self.bundle()
        self.assertFalse(self.out.exists())

    def test_changed_generated_reference_blocks(self):
        self.prepare_bundle()
        (self.exe.parent / self.pins[1].reference).write_text("changed")
        with self.assertRaises(ValueError): self.bundle()
        self.assertFalse(self.out.exists())

    def test_old_or_mismatched_runtime_receipt_blocks(self):
        self.prepare_bundle()
        saved = self.report.pop("runtime_profile")
        with self.assertRaisesRegex(ValueError, "receipt predates runtime binding"): self.bundle()
        self.report["runtime_profile"] = saved
        saved["package_members"]["pdfium.dll"] = "0" * 64
        with self.assertRaisesRegex(ValueError, "receipt predates runtime binding"): self.bundle()
        self.assertFalse(self.out.exists())

    def test_runtime_release_hold_cannot_be_changed_by_receipt(self):
        self.prepare_bundle()
        self.report["runtime_profile"]["redistribution_review_required"] = False
        with self.assertRaises(ValueError): self.bundle()
        self.assertFalse(self.out.exists())

    def test_gui_or_cli_wrong_subsystem_or_common_controls_still_blocks(self):
        self.prepare_bundle()
        self.cli.write_bytes(pe(subsystem=2))
        self.report["cli_sha256"] = G["digest"](self.cli)
        with self.assertRaisesRegex(ValueError, "subsystem 3"): self.bundle()
        self.cli.write_bytes(pe(subsystem=3))
        self.report["cli_sha256"] = G["digest"](self.cli)
        self.exe.write_bytes(pe())
        self.report["exe_sha256"] = G["digest"](self.exe)
        with self.assertRaisesRegex(ValueError, "no embedded resource directory"): self.bundle()
        self.assertFalse(self.out.exists())

    def test_packaged_tamper_missing_or_duplicate_member_blocks(self):
        content = b"a"
        hashes = {"one": hashlib.sha256(content).hexdigest()}
        sums = f"{hashes['one']}  one\n".encode()
        archive = self.root / "bad.zip"
        for files in ([('one', b'changed')], [], [('one', content), ('unexpected', b'x')]):
            with zipfile.ZipFile(archive, "w") as zip:
                for name, data in files:
                    zip.writestr(name, data)
                zip.writestr("SHA256SUMS.txt", sums)
            with self.assertRaises(ValueError): G["verify_archive"](archive, hashes, sums)

    def test_complete_synthetic_structure(self):
        self.assertEqual(self.verify()[0]["passed"],True)
    def test_session_zero(self):
        self.report["interactive_session_id"]=0
        with self.assertRaises(ValueError):self.verify()
    def test_persistence_result_mismatch(self):
        self.report["stages"][3]["observations"]["persisted_count"]=2
        with self.assertRaises(ValueError):self.verify()
    def test_reopen_window_wrong(self):
        self.report["stages"][4]["observations"]["window"]={"title":"Failed to launch","class":"#32770"}
        with self.assertRaises(ValueError):self.verify()
    def test_declined(self):
        self.report["passed"]=False
        with self.assertRaises(ValueError):self.verify()
    def test_cross_platform(self):
        self.report["platform"]="linux"
        with self.assertRaises(ValueError):self.verify()
    def test_mismatched_gui(self):
        self.exe.write_bytes(b"changed")
        with self.assertRaises(ValueError):self.verify()
    def test_mismatched_cli(self):
        self.cli.write_bytes(b"changed")
        with self.assertRaises(ValueError):self.verify()
    def test_missing_stage(self):
        self.report["stages"].pop()
        with self.assertRaises(ValueError):self.verify()
    def test_failed_stage(self):
        self.report["stages"][2]["passed"]=False
        with self.assertRaises(ValueError):self.verify()
    def test_missing_screenshot(self):
        self.report["stages"][0]["screenshots"]=[]
        with self.assertRaises(ValueError):self.verify()
    def test_reused_screenshot(self):
        self.report["stages"][1]["screenshots"]=self.report["stages"][0]["screenshots"]
        with self.assertRaises(ValueError):self.verify()
    def test_artifact_tamper(self):
        (self.root / "save.png").write_bytes(b"changed")
        with self.assertRaises(ValueError):self.verify()
    def test_relative_escape(self):
        self.report["artifacts"][0]["path"]="../escape.png"
        with self.assertRaises(ValueError):self.verify()
    def test_unisolated_library(self):
        self.report["library_name"]="real-library"
        with self.assertRaises(ValueError):self.verify()
    def test_missing_logs(self):
        self.report["artifacts"]=[a for a in self.report["artifacts"] if not a["path"].endswith(".log")]
        with self.assertRaises(ValueError):self.verify()
    def test_duplicate_case_variant(self):
        source=self.report["artifacts"][0]
        dest=self.root/source["path"].upper()
        dest.write_bytes((self.root/source["path"]).read_bytes())
        self.report["artifacts"].append(dict(path=dest.name,sha256=source["sha256"]))
        with self.assertRaises(ValueError):self.verify()
if __name__ == "__main__":unittest.main()
