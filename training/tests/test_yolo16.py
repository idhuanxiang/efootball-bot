import contextlib
import hashlib
import io
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from yolo16.prepare import prepare


class ReviewTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.enterContext(contextlib.redirect_stderr(io.StringIO()))

    def add(self, day, tag, text=None, width=1280):
        raw = b"\x89PNG\r\n\x1a\n" + b"1234IHDR" + width.to_bytes(4) + (720).to_bytes(4) + tag.encode()
        image = self.root / "captures" / day / (tag + ".png")
        image.parent.mkdir(parents=True, exist_ok=True)
        image.write_bytes(raw)
        if text is not None:
            label = self.root / "yolo16/reviews" / (hashlib.sha256(raw).hexdigest() + ".txt")
            label.parent.mkdir(parents=True, exist_ok=True)
            label.write_text(text)

    def test_export(self):
        self.add("20261221", "pending")
        self.add("20261221", "preview", "", 640)
        self.add("20261221", "negative", "")
        self.add("20261222", "loading", "15 .5 .5 .1 .2")
        out = self.root / "dataset"
        result = prepare(self.root, {"20261222"}, out)
        self.assertEqual(result, dict(train=1, val=1, excluded=1, pending=1, negative=1))
        self.assertEqual(next((out/"labels/val").glob("*.txt")).read_text(), "15 .5 .5 .1 .2")
        with self.assertRaises(FileExistsError):
            prepare(self.root, {"20261222"}, out)
        with self.assertRaises(ValueError):
            prepare(self.root, {"20261222"}, require_ready=True)

    def test_split(self):
        for day in ("20261221", "20261222"):
            self.add(day, "same", "")
        self.assertEqual(prepare(self.root, set())["duplicates"], 1)
        with self.assertRaises(ValueError):
            prepare(self.root, {"20261222"})

    def test_archived_frame_and_latest_revision_survive_source_removal(self):
        self.add("20261221", "train", "15 .5 .5 .1 .2")
        self.add("20261222", "checked", "2 .5 .5 .1 .2")
        original = self.root / "captures/20261222/checked.png"
        raw = original.read_bytes()
        sha = hashlib.sha256(raw).hexdigest()
        archive = self.root / "yolo16/originals/20261222" / (sha + ".png")
        archive.parent.mkdir(parents=True)
        archive.write_bytes(raw)
        history = self.root / "yolo16/revisions" / sha
        history.mkdir(parents=True)
        (history / "00000001.txt").write_text("9 .5 .5 .1 .2")
        (history / "00000002.txt").write_text("10 .5 .5 .1 .2")
        (history / "00000003.tmp").write_text("11 .5 .5 .1 .2")
        self.assertEqual(prepare(self.root, {"20261222"})["val"], 1)
        original.unlink()
        out = self.root / "archived"
        stats = prepare(self.root, {"20261222"}, out)
        self.assertEqual(stats["train"], 1)
        self.assertEqual(stats["val"], 1)
        self.assertEqual((out / "images/val" / (sha + ".png")).read_bytes(), raw)
        self.assertEqual((out / "labels/val" / (sha + ".txt")).read_text(), "10 .5 .5 .1 .2")
        self.assertEqual((self.root / "yolo16/reviews" / (sha + ".txt")).read_text(), "2 .5 .5 .1 .2")
        archive.write_bytes(raw + b"tampered")
        with self.assertRaisesRegex(ValueError, "摘要"):
            prepare(self.root, {"20261222"})

    def test_bad_label(self):
        for text in ["16 .5 .5 .1 .1", "0 1 1 .2 .2"]:
            self.add("20261222", "bad", text)
            with self.assertRaises(SystemExit):
                prepare(self.root, set())
