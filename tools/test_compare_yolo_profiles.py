import itertools
import tempfile
import unittest
from pathlib import Path

import compare_yolo_profiles as profiles


class ProfileTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.csv = self.root / "sample.csv"
        self.header = "classes,device,round,frame,ms,boxes\n"
        self.rows = [f"{n},{ep},{r},0,2.50,player_card:0.9:0:0:0.5:0.5\n"
                     for n, ep, r in itertools.product((9, 10, 11), ("Cpu", "Dml"), (1, 2, 3))]

    def test_requires_complete_stable_finite_measurements(self):
        self.csv.write_text(self.header + "".join(self.rows))
        self.assertEqual(len(profiles.load(self.csv, 1)), 18)
        for rows in [self.rows[:-1], self.rows + self.rows[:1],
                     self.rows[:-1] + [self.rows[-1].replace("0.9", "0.6")],
                     [row.replace("2.50", "nan") for row in self.rows],
                     [row.replace("player_card", "other") for row in self.rows]]:
            self.csv.write_text(self.header + "".join(rows))
            with self.assertRaises(ValueError):
                profiles.load(self.csv, 1)

    def test_legacy_id_four_is_main_menu_and_unlabeled_classes_are_excluded(self):
        for sub in ["images", "labels"]:
            (self.root / sub / "val").mkdir(parents=True)
        (self.root / "images/val/frame.png").touch()
        path = self.root / "labels/val/frame.txt"
        with self.assertRaises(ValueError):
            profiles.load_labels(self.root, 1)
        path.write_text("4 0.25 0.25 0.5 0.5\n3 0.25 0.25 0.5 0.5\n")
        labels = profiles.load_labels(self.root, 1)
        self.assertEqual(labels[0][0], ("main_menu", 0, 0, .5, .5))
        boxes = [(name, score, 0, 0, .5, .5) for name, score in
                 [("main_menu", .4), ("main_menu", .95), ("popup_panel", .9)]]
        samples = {(11, "Cpu", 1, 0): (1, boxes)}
        stats = profiles.evaluate(samples, labels, 11, "Cpu", .25)
        self.assertEqual(stats["main_menu"], [1, 1, 0])
        self.assertNotIn("coin_bar", stats)
        self.assertNotIn("popup_panel", stats)
        self.assertEqual(profiles.evaluate(samples, labels, 11, "Cpu", .45)["main_menu"], [1, 0, 0])
        path.write_text("4 nan 0.25 0.5 0.5")
        with self.assertRaises(ValueError):
            profiles.load_labels(self.root, 1)

    def test_wrong_class_does_not_match_and_iou_boundary_is_inclusive(self):
        truth = [[("item_row", 0, 0, 1, 1), ("btn_confirm", 0, 0, 1, 1)]]
        samples = {(10, "Cpu", 1, 0): (1, [
            ("item_row", .8, 0, 0, .5, 1), ("btn_back", .8, 0, 0, 1, 1)])}
        counts = profiles.evaluate(samples, truth, 10, "Cpu", .25)
        self.assertEqual(counts["item_row"], [1, 0, 0])
        self.assertEqual(counts["btn_back"], [0, 1, 0])
        self.assertEqual(counts["btn_confirm"], [0, 0, 1])
