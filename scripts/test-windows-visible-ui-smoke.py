#!/usr/bin/env python3
"""Pure OCR predicate checks, intentionally NOT native Windows evidence."""
import runpy
from pathlib import Path
import unittest

api = runpy.run_path(str(Path(__file__).with_name("windows-visible-ui-smoke.py")))
matches, Gate = api["word_matches"], api["Gate"]


def line(text, x, y):
    words = []
    for word in text.split():
        w = len(word) * 8
        words.append({"text": word, "x": x, "y": y, "w": w, "h": 14})
        x += w + 3
    return {"text": text, "words": words}


class VisualPredicateTests(unittest.TestCase):
    def test_exact_words_and_region(self):
        data = {"lines": [line("Cedar Study", 300, 400), line("Cedar", 80, 50)]}
        self.assertEqual(len(matches(data, "Cedar Study")), 1)
        self.assertFalse(matches(data, "Cedar Study", (0, 0, 200, 100)))
        self.assertFalse(matches(data, "Cedar Studies"))
    def test_query_or_inspector_not_result(self):
        gate = object.__new__(Gate)
        gate.scale = 1; gate.width = 1280; gate.height = 800
        data = {"lines": [line("Title", 300, 350), line("Cedar Study", 300, 220),
                          line("Cedar Study", 1040, 400)]}
        self.assertFalse(gate.rows(data, ["Cedar Study"]))
        data["lines"].append(line("Cedar Study", 300, 380))
        self.assertTrue(gate.rows(data, ["Cedar Study"], ["Maple Report"]))
        data["lines"].append(line("Maple Report", 300, 405))
        self.assertFalse(gate.rows(data, ["Cedar Study"], ["Maple Report"]))
    def test_no_header_never_accepts_visible_result(self):
        gate = object.__new__(Gate)
        gate.scale = 1; gate.width = 1280; gate.height = 800
        self.assertFalse(gate.rows({"lines": [line("Cedar Study", 300, 380)]}, ["Cedar Study"]))


if __name__ == "__main__":
    unittest.main()
