"""Tests of the fail-closed audit tooling, not browser isolation tests."""
import hashlib
import importlib.util
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1]/"audit-interactive-native-runtime.py"
spec = importlib.util.spec_from_file_location("artifact_audit", SCRIPT)
audit = importlib.util.module_from_spec(spec)
spec.loader.exec_module(audit)

class ArtifactSourceAuditTests(unittest.TestCase):
    def lock(self, payload):
        return {"package":[{"name":"wry", "version":audit.PINNED["wry"],
            "source":"registry+https://github.com/rust-lang/crates.io-index",
            "checksum":hashlib.sha256(payload).hexdigest()}]}
    def test_only_exact_archive_matches(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache=Path(tmp)
            lock=self.lock(b"reviewed")
            with self.assertRaisesRegex(audit.AuditError,"missing_wry_archive"):
                audit.verified_archive(lock,cache,"wry")
            archive=cache/f"wry-{audit.PINNED['wry']}.crate"
            archive.write_bytes(b"changed")
            with self.assertRaisesRegex(audit.AuditError,"mismatched_wry_checksum"):
                audit.verified_archive(lock,cache,"wry")
            archive.write_bytes(b"reviewed")
            self.assertEqual(audit.verified_archive(lock,cache,"wry"),archive)
            # Even a matching arbitrary file is not accepted as crate source.
            with self.assertRaisesRegex(audit.AuditError,"unreadable_wry_source_member"):
                audit.member_text(archive,"wry","src/webview2/mod.rs")
    def test_changed_pin_and_unknown_source_fail(self):
        with tempfile.TemporaryDirectory() as tmp:
            lock=self.lock(b"reviewed")
            lock["package"][0]["version"]="99.0.0"
            with self.assertRaisesRegex(audit.AuditError,"unknown_wry_pin"):
                audit.verified_archive(lock,Path(tmp),"wry")
            lock["package"][0]["version"]=audit.PINNED["wry"]
            lock["package"][0]["source"]="git+https://invalid.example"
            with self.assertRaisesRegex(audit.AuditError,"unverified_wry_pin"):
                audit.verified_archive(lock,Path(tmp),"wry")
    def test_changed_request_callback_contract_is_held(self):
        # This synthetic changed API only demonstrates audit fail-closed;
        # actual pinned method inventory is checked separately from real archive.
        changed="impl ICoreWebView2WebResourceRequestedEventArgs {\n    pub unsafe fn FrameId(&self) {}\n}"
        with self.assertRaisesRegex(audit.AuditError,"changed_ICoreWebView2WebResourceRequestedEventArgs_contract"):
            audit.method_inventory(changed)
    def test_missing_lock_and_bad_toml_fail(self):
        with tempfile.TemporaryDirectory() as tmp:
            path=Path(tmp)/"Cargo.lock"
            with self.assertRaisesRegex(audit.AuditError,"invalid_lock"):
                audit.audit(path,Path(tmp))
            path.write_text("invalid=[",encoding="utf-8")
            with self.assertRaisesRegex(audit.AuditError,"invalid_lock"):
                audit.audit(path,Path(tmp))

if __name__=="__main__":
    unittest.main()
