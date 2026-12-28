"""Evidence validator tests, synthetic receipt only; not Windows runtime evidence."""
from pathlib import Path
import copy
import hashlib
import json
import runpy
import tempfile
import unittest

G = runpy.run_path(str(Path(__file__).resolve().parents[1] / "package-windows-verified.py"))
VERIFY = G["verify_proof"]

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
