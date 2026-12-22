import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("audit_captures", Path(__file__).resolve().parents[1] / "audit_captures.py")
audit = importlib.util.module_from_spec(spec)
spec.loader.exec_module(audit)


class CaptureAudit(unittest.TestCase):
    def test_quality(self):
        for width, mean, contrast, edges, expected in [
            (1280, 0, 0, 0, "black"), (640, 80, 35, 10, "thumbnail"),
            (1920, 80, 35, 1, "low_detail"), (1280, 80, 35, 10, "check_labels")
        ]:
            self.assertEqual(audit.classify(width, mean, contrast, edges, "clean"), expected)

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
