import unittest

from compare_ocr_matrix import MODES, compare, summarize, validate


def fixtures():
    return [dict(mode=mode, fixture=str(i), tier="Tiny", identical="true", digest=str(i),
                 hits="1", expected="1", total_us=str(i+1), lines="2", reused="1", **{"pass": "1"})
            for mode, n in MODES.items() for i in range(n)]


class MatrixTests(unittest.TestCase):
    def test_reordered_valid_results_compare_by_key(self):
        rows = fixtures()
        compare(validate(rows, "tiny", 1), validate(rows[::-1], "tiny", 1))
        self.assertEqual(summarize(rows, "full"), [20, 10.5, 10.5, 19, 20, 40, 20, 20])

    def test_reject_missing_duplicate_fallback_or_stale(self):
        rows = fixtures()
        for invalid in (rows[1:], rows + [rows[0]],
                        [dict(rows[0], tier="Small")] + rows[1:],
                        [dict(rows[0], identical="false")] + rows[1:]):
            with self.assertRaises(ValueError):
                validate(invalid, "tiny", 1)

    def test_switch_only_requires_exact_samples_and_complete_hits(self):
        modes = {"switch": MODES["switch"]}
        rows = [r for r in fixtures() if r["mode"] == "switch"]
        self.assertEqual(len(validate(rows, "tiny", 1, modes)), 20)
        for invalid in (rows[:-1], fixtures(), [dict(rows[0], hits="0")] + rows[1:]):
            with self.assertRaises(ValueError):
                validate(invalid, "tiny", 1, modes)

    def test_cross_version_changes_fail_even_within_version_parity(self):
        for edit in ({"digest": "different"}, {"hits": "0"}, {"fixture": "other"}):
            rows = fixtures()
            original = validate(rows, "tiny", 1)
            rows[0].update(edit)
            with self.assertRaises(ValueError):
                compare(original, validate(rows, "tiny", 1))
