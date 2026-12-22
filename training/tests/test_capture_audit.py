import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("audit_captures", Path(__file__).resolve().parents[1] / "audit_captures.py")
audit = importlib.util.module_from_spec(spec)
spec.loader.exec_module(audit)


class CaptureAudit(unittest.TestCase):
    def test_reasons_and_different_sessions_survive_near_match(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for i, name in enumerate(("a/one", "a/two", "b/one")):
                path = root / (name + ".png")
                path.parent.mkdir(exist_ok=True)
                path.write_bytes(bytes([i]))
            (root / "a/one.meta.json").write_text('{"labels":{"ocr_hard":["a"],"review":1},"unchanged_focus":true}')
            rows = list(audit.audit(root, 3, lambda _: (1280,720,88,22,10,100,7)))
            self.assertTrue(all(row["selected"] for row in rows))
            self.assertEqual(rows[0]["review_reasons"], ["ocr_review","detection_review","navigation_review"])

    def test_quality(self):
        for width, mean, contrast, edges, blur, expected in [
            (1280, 0, 0, 0, 0, "black"),
            (640, 80, 35, 10, 100, "thumbnail"),
            (1920, 80, 35, 1, 100, "low_detail"),
            (1920, 80, 35, 10, 5, "blurry"),
            (1280, 80, 35, 10, 100, "check_labels"),
        ]:
            self.assertEqual(audit.classify(width, mean, contrast, edges, "clean", blur), expected)

    def test_roles_and_near_duplicate(self):
        self.assertEqual(audit.classify_role("captures/20261217/a.png", 1280), "training_raw")
        self.assertEqual(audit.classify_role("captures/20261217/a.png", 640), "preview_thumb")
        self.assertEqual(audit.classify_role("diagnostics/unpaired-sampling/a.png", 1280), "fault_feedback")
        self.assertEqual(audit.classify_role("ocr_regression/a.png", 1280), "ocr_regression")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "a.png").write_bytes(b"first")
            (root / "b.png").write_bytes(b"second")
            fake = lambda p: (1920, 1080, 88, 22, 10, 120.0, 0b1010 if p.name == "a.png" else 0b1011)
            a, b = list(audit.audit(root, 1024, fake))
            self.assertTrue(a["selected"])
            self.assertEqual(b["near_duplicate_of"], "a.png")
            self.assertEqual(b["dhash_distance"], 1)

    def test_no_implicit_negatives_or_deletion(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name, image in [("a", b"one"), ("b", b"one"), ("c", b"two")]:
                (root / (name + ".png")).write_bytes(image)
                (root / (name + ".meta.json")).write_text('{"labels":{"verdict":"clean"}}')
            (root / "a.txt").touch()
            a, b, c = list(audit.audit(root, 3, lambda _: (1920, 1080, 88, 22, 10)))
            self.assertEqual(a["quality"], "review")
            self.assertTrue(a["selected"])
            self.assertEqual(b["duplicate_of"], "a.png")
            self.assertTrue(c["over_budget"])
            self.assertEqual(len(list(root.glob("*.png"))), 3)
