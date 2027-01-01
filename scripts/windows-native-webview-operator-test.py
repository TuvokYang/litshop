"""Pure evidence validation; these tests do not run Windows or claim a GUI."""
import os
from pathlib import Path
import runpy
import unittest

gate = runpy.run_path(str(Path(__file__).with_name("windows-native-webview-operator.py")))
Process, Child = gate["Process"], gate["Child"]
owned, same_child, check_uia = gate["owned_lineage"], gate["same_child"], gate["check_uia"]


class Evidence(unittest.TestCase):
    def setUp(self):
        self.root = Process(100, 4, 10, "litshop-gui.exe")
        self.browser = Process(101, 7, 100, "msedgewebview2.exe")
        self.renderer = Process(102, 9, 101, "msedgewebview2.exe")
        self.rows = {p.pid:p for p in [self.root, self.browser, self.renderer]}
        self.child = Child(300, 301, self.renderer)

    def test_exact_live_ancestry(self):
        self.assertTrue(owned(102, self.root, self.rows))
        for changed in (
            Process(101, 12, 100, "msedgewebview2.exe"),  # reused parent
            Process(101, 7, 999, "msedgewebview2.exe"),  # foreign
            Process(101, 7, 102, "msedgewebview2.exe"),  # cycle
        ):
            self.assertFalse(owned(102, self.root, self.rows | {101:changed}))
        self.assertFalse(owned(102, self.root, {100:self.root,102:self.renderer}))
        self.assertFalse(owned(102, self.root, self.rows | {100:Process(100,3,10,"litshop-gui.exe")}))

    def test_same_child_exact_handles_and_process_creation(self):
        same_child(self.child, Child(300,301,self.renderer))
        for other in (Child(300,302,self.renderer), Child(399,301,self.renderer),
                      Child(300,301,Process(102,10,101,"msedgewebview2.exe"))):
            with self.assertRaises(RuntimeError):
                same_child(self.child,other)

    def test_uia_requires_exact_visible_document_and_real_labels(self):
        valid = {"schema":1,"hwnd":301,"pid":102,"document":True,
                 "names":list(gate["SHELL"])}
        check_uia(valid,self.child,gate["SHELL"])
        for changes in ({"document":False},{"pid":103},{"hwnd":900},
                        {"names":["File","Edit"]}, {"schema":2},
                        {"names":list(gate["SHELL"])+["C:\\private\\anything"]}):
            with self.assertRaises(RuntimeError):
                check_uia(valid | changes,self.child,gate["SHELL"])
        with self.assertRaises(RuntimeError):
            check_uia(valid,self.child,gate["SHELL"]+(gate["ATTACHMENT"],))


if __name__ == "__main__":
    unittest.main()
