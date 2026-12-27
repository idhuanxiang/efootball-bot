import unittest

from compare_v2_actions import parse


class ReplayTest(unittest.TestCase):
    header = "frame,scenario,page,action,boxes,neutral_writes\n"
    row = '0,intl,联赛主页,"WaitAfter(Confirm, 700)",1,2\n'

    def test_preserves_arguments_and_detects_action_changes(self):
        baseline = parse(self.header + self.row, 1, "intl")
        self.assertEqual(baseline[0][1], "WaitAfter(Confirm, 700)")
        self.assertNotEqual(baseline, parse(self.header + self.row.replace("Confirm", "Back"), 1, "intl"))

    def test_fail_closed(self):
        for rows, count in [("", 0), (self.row, 2), (self.row * 2, 2),
                            (self.row.replace("intl", "intlweekly"), 1),
                            ("0,intl,,,,\n", 1)]:
            with self.assertRaises(ValueError):
                parse(self.header + rows, count, "intl")
