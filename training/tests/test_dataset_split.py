import hashlib
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import dataset_split


class SplitTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dataset = Path(tmp.name)
        for folder in ("images", "labels"):
            for split in ("train", "val"):
                (self.dataset / folder / split).mkdir(parents=True)
        self.add("train", "train.jpg", b"train")
        self.add("val", "val.jpg", b"val")

    def add(self, split, name, image):
        (self.dataset / "images" / split / name).write_bytes(image)
        (self.dataset / "labels" / split / (Path(name).stem + ".txt")).write_text(
            "0 0.5 0.5 0.1 0.1\n"
        )

    def test_exact_duplicates_with_different_names_fail(self):
        self.add("val", "duplicate.png", b"train")
        with self.assertRaisesRegex(ValueError, "Exact train/val duplicate"):
            dataset_split.split_manifest(self.dataset)

    def test_reviewed_duplicate_is_excluded_but_not_deleted(self):
        self.add("val", "duplicate.png", b"train")
        digest = hashlib.sha256(b"train").hexdigest()
        with patch.dict(dataset_split.LEGACY_VAL_DUPLICATES, {"duplicate.png": digest}):
            manifest = dataset_split.split_manifest(self.dataset)
            self.assertEqual(len(manifest["val"]), 1)
            self.assertEqual(manifest["excluded"][0]["reason"], "legacy_exact_duplicate")
            self.assertEqual(manifest["class_boxes"]["val"], {"0": 1})
            with self.assertRaisesRegex(ValueError, "Exact train/val duplicate"):
                dataset_split.split_manifest(self.dataset, legacy=False)
        self.assertTrue((self.dataset / "images" / "val" / "duplicate.png").is_file())

    def test_mixed_capture_batch_fails_even_without_equal_images(self):
        self.add("train", "batch-round-2__one.jpg", b"one")
        self.add("val", "batch-round-2__two.jpg", b"two")
        with self.assertRaisesRegex(ValueError, "Capture batch round-2 crosses"):
            dataset_split.split_manifest(self.dataset)

    def test_legacy_batch_exclusion_keeps_independent_validation(self):
        self.add("train", "s20261127_one.jpg", b"one")
        self.add("val", "s20261127_two.jpg", b"two")
        manifest = dataset_split.split_manifest(self.dataset)
        self.assertEqual(len(manifest["train"]), 2)
        self.assertEqual(len(manifest["val"]), 1)
        self.assertEqual(manifest["excluded"][0]["reason"], "legacy_train_capture_batch")

    def test_planned_overlap_fails_before_copying(self):
        self.add("val", "batch-round-2__val.jpg", b"val-round-2")
        pending_frame = self.dataset / "batch-round-2__candidate.jpg"
        pending_label = pending_frame.with_suffix(".txt")
        pending_frame.write_bytes(b"candidate")
        pending_label.write_text("", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "Capture batch round-2 crosses"):
            dataset_split.split_manifest(
                self.dataset, pending=((pending_frame, pending_label, "train"),)
            )
        self.assertFalse((self.dataset / "images" / "train" / pending_frame.name).exists())

    def test_manifest_is_repeatable(self):
        first = dataset_split.manifest_json(dataset_split.split_manifest(self.dataset))
        second = dataset_split.manifest_json(dataset_split.split_manifest(self.dataset))
        self.assertEqual(first, second)

    def test_guard_rejects_empty_validation(self):
        (self.dataset / "images" / "val" / "val.jpg").unlink()
        with self.assertRaisesRegex(ValueError, "must both be nonempty"):
            dataset_split.split_manifest(self.dataset)


if __name__ == "__main__":
    unittest.main()
