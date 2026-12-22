import contextlib
import io
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import dataset_split as ds
import model_gate as gate
import train_yolo
from prepare_dataset import validate_label, sha256


class GateTests(unittest.TestCase):
    def test_readiness_exit_code_is_opt_in(self):
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / "label.txt").write_text("a", encoding="utf-8")
            for ready, flag in [(False, "--readiness"), (False, "--require-ready"), (True, "--require-ready")]:
                with patch.object(sys, "argv", ["split", str(Path(folder) / "dataset"), flag]), \
                     patch.object(ds, "dataset_readiness", return_value={"ready": ready}), \
                     contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                    if not ready and flag == "--require-ready":
                        with self.assertRaises(SystemExit) as stopped:
                            ds.main()
                        self.assertEqual(stopped.exception.code, 2)
                    else:
                        ds.main()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.data = self.root / "dataset"
        self.train = self.add(self.data, "train", "a", b"a")
        self.val = self.add(self.data, "val", "b", b"b")

    def add(self, folder, split, name, content, label=""):
        img = folder / "images" / split / (name+".png")
        txt = folder / "labels" / split / (name+".txt")
        for p in (img, txt):
            p.parent.mkdir(parents=True, exist_ok=True)
        img.write_bytes(content)
        txt.write_text(label, encoding="utf8")
        return img

    def test_move_reserved_and_siblings_without_mutating_files(self):
        reserved = self.add(self.data, "val", "batch-day__1", b"c", "4 .5 .5 .2 .2")
        self.add(self.data, "val", "batch-day__2", b"d")
        self.add(self.root/"negatives", "", "different", b"c")
        view = ds.split_manifest(self.data)
        self.assertEqual((len(view["train"]), len(view["val"])), (3, 1))
        self.assertEqual(view["class_boxes"]["train"]["4"], 1)
        self.assertTrue(reserved.exists())
        self.assertEqual((self.data/view["train"][1]["source_image"]), reserved)
        with self.assertRaises(ValueError):
            ds.split_manifest(self.data, legacy=False)
        with self.assertRaises(ValueError):
            ds.require_coverage(view, ["a"]*9)

    def test_box_checks_and_empty(self):
        p = self.root/"box.txt"
        p.write_text("")
        self.assertEqual(validate_label(p, 9), [])
        for label in ["1 .9 .5 .4 .1", "2 nan .5 .1 .1", "4 .4 .4 .1 .1\n4 .4 .4 .1 .1"]:
            p.write_text(label)
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                validate_label(p, 9)

    def test_benchmark_overlap_and_unknown_batch(self):
        view = ds.split_manifest(self.data)
        for name, content in [("batch-run__a", b"a"), ("missing", b"c")]:
            img = self.add(self.root/"bench", "", name, content)
            with self.assertRaisesRegex(ValueError, "独立批次"):
                gate.independent(view, [], [img])

    def test_mixed_positives_and_one_to_one_assignment(self):
        pos = self.add(self.root, "", "pos", b"a", "4 .5 .5 .2 .2")
        neg = self.add(self.root, "", "neg", b"b")
        hit = (.8, 4, .4, .4, .2, .2)
        ok = gate.metrics([pos, neg], [(1, [hit]), (1, [])], .45)
        self.assertEqual(ok["classes"]["4"]["ap"], 1)
        self.assertFalse(gate.compare(ok, ok, False))
        bad = gate.metrics([pos, neg], [(1, [hit, hit]), (2, [hit])], .45)
        self.assertEqual(bad["main_fp"], ["neg.png"])
        self.assertEqual(bad["classes"]["4"]["fp"], 2)
        self.assertCountEqual(bad["classes"]["4"]["extra_frames"], ["pos.png", "neg.png"])
        self.assertTrue(gate.compare(ok, bad, False))
        self.assertTrue(gate.compare(ok, ok, True))

    def test_compare_tolerances_and_strict_guards(self):
        base = {
            "p95_ms": 40.0,
            "main_fp": [],
            "main_fn": [],
            "classes": {
                "0": {"n": 10, "tp": 10, "fp": 1, "ap": 0.95},
                "4": {"n": 5, "tp": 5, "fp": 0, "ap": 1.0},
            },
        }
        # Minor AP drift (-0.02), +2 FP on non-main class, and +10% P95 pass.
        mild = {
            "p95_ms": 44.0,
            "main_fp": [],
            "main_fn": [],
            "classes": {
                "0": {"n": 10, "tp": 10, "fp": 3, "ap": 0.93},
                "4": {"n": 5, "tp": 5, "fp": 0, "ap": 0.98},
            },
        }
        self.assertEqual(gate.compare(base, mild, True), [])

        # Exceeding P95 (+20%), FP (+3), AP (-0.05), TP drop, or main_fp fails.
        too_slow = {**mild, "p95_ms": 48.0}
        self.assertTrue(any("P95" in e for e in gate.compare(base, too_slow, True)))
        too_many_fp = {
            **mild,
            "classes": {**mild["classes"], "0": {"n": 10, "tp": 10, "fp": 4, "ap": 0.93}},
        }
        self.assertTrue(gate.compare(base, too_many_fp, True))
        ap_drop = {
            **mild,
            "classes": {**mild["classes"], "0": {"n": 10, "tp": 10, "fp": 1, "ap": 0.90}},
        }
        self.assertTrue(gate.compare(base, ap_drop, True))
        tp_drop = {
            **mild,
            "classes": {**mild["classes"], "0": {"n": 10, "tp": 9, "fp": 1, "ap": 0.95}},
        }
        self.assertTrue(gate.compare(base, tp_drop, True))
        main_fp = {**mild, "main_fp": ["neg.png"]}
        self.assertTrue(gate.compare(base, main_fp, True))

    def test_zero_hit_on_trailing_classes_fails_through_metrics_and_compare(self):
        label_lines = "\n".join(
            f"{c} 0.5 0.5 0.2 0.2" for c in range(9)
        )
        frame = self.add(self.root, "", "all_nine", b"x", label_lines)
        front_six_hits = [(0.9, c, 0.4, 0.4, 0.2, 0.2) for c in range(6)]
        old = gate.metrics([frame], [(35.0, front_six_hits)], 0.45, nc=9)
        new = gate.metrics([frame], [(36.0, front_six_hits)], 0.45, nc=9)
        self.assertEqual(set(old["classes"].keys()), {str(c) for c in range(9)})
        self.assertEqual(new["classes"]["6"]["images"], 1)
        self.assertEqual(new["classes"]["6"]["n"], 1)
        self.assertEqual(new["classes"]["6"]["tp"], 0)
        self.assertEqual(new["classes"]["6"]["missed_frames"], ["all_nine.png"])
        errs = gate.compare(old, new, True)
        self.assertEqual(
            errs,
            [
                "类别 6 零命中（1 框全部漏检）",
                "类别 7 零命中（1 框全部漏检）",
                "类别 8 零命中（1 框全部漏检）",
            ],
        )

    def test_compare_handles_missing_old_keys_and_empty_samples(self):
        frame = self.add(self.root, "", "front6", b"y", "\n".join(f"{c} 0.5 0.5 0.2 0.2" for c in range(6)))
        old_front6 = gate.metrics([frame], [(30.0, [(0.9, c, 0.4, 0.4, 0.2, 0.2) for c in range(6)])], 0.45, nc=6)
        new_nine = gate.metrics([frame], [(30.0, [(0.9, c, 0.4, 0.4, 0.2, 0.2) for c in range(6)])], 0.45, nc=9)
        errs = gate.compare(old_front6, new_nine, True)
        self.assertEqual(
            errs,
            ["新增类别 6 召回不足", "新增类别 7 召回不足", "新增类别 8 召回不足"],
        )

    def test_promote_blocks_skipped_directml_and_preserves_official_hash(self):
        old, new = self.train, self.val
        old_hash = sha256(old)
        with patch.multiple(train_yolo, CANDIDATE=new, OFFICIAL_MODEL=old, OUT_DIR=self.root):
            with patch.object(gate, "run", return_value={"official": old_hash, "dml": {"skipped": True}}):
                with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                    train_yolo.promote()
            self.assertEqual(sha256(old), old_hash)

    def test_gate_blocks_half_interfaces_and_accepts_fixed_float(self):
        from types import SimpleNamespace
        from verify_model import inspect
        inp = SimpleNamespace(name="x", type="tensor(float16)", shape=[1, 3, 640, 640])
        out = SimpleNamespace(name="y", type="tensor(float)", shape=[1, 13, 8400])
        session = SimpleNamespace(get_inputs=lambda: [inp], get_outputs=lambda: [out])
        with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
            inspect(session, None, list(range(9)))
        inp.type = "tensor(float)"
        self.assertEqual(inspect(session, None, list(range(9)))[:2], (640, 640))

        for dims in ([1, 6, 300], [1, 300, 6], [1, 8400, 13]):
            out.shape = dims
            self.assertEqual(inspect(session, None, list(range(9)))[:2], (640, 640))
        for shape, head in [([1,3,640,640], [1,84,8400]), ([1,3,0,640], [1,13,8400]),
                            ([1,3,640,4097], [1,13,8400]), ([1,3,640,640], [2,300,6])]:
            inp.shape, out.shape = shape, head
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                inspect(session, None, list(range(9)))

    def test_promotion_failure_and_content_addressed_backup(self):
        old, new = self.train, self.val
        report = dict(official=sha256(old), candidate=sha256(new))
        with patch.multiple(train_yolo, CANDIDATE=new, OFFICIAL_MODEL=old, OUT_DIR=self.root):
            with patch.object(gate, "run", side_effect=ValueError("blocked")), self.assertRaises(ValueError):
                train_yolo.promote()
            self.assertEqual(old.read_bytes(), b"a")
            with patch.object(gate, "run", return_value=report):
                train_yolo.promote()
            self.assertEqual(old.read_bytes(), b"b")
            self.assertEqual((self.root/("yolo26n_"+report["official"]+".onnx")).read_bytes(), b"a")

    def test_dataset_readiness_flags_missing_classes_and_small_objects(self):
        self.add(self.data, "train", "tiny", b"t", "0 0.5 0.5 0.02 0.02\n1 0.5 0.5 0.08 0.08\n2 0.5 0.5 0.2 0.2")
        report = ds.dataset_readiness(self.data, [f"c{i}" for i in range(9)])
        self.assertFalse(report["ready"])
        self.assertEqual(report["object_sizes"], {"tiny": 1, "small": 1, "medium_large": 1})
        self.assertIn("train/c6", report["missing_classes"])
        self.assertIn("val/c8", report["missing_classes"])
