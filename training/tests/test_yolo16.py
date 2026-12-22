import contextlib
import hashlib
import io
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from yolo16.prepare import MAX_LABEL, prepare


class ReviewTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.enterContext(contextlib.redirect_stderr(io.StringIO()))

    def add(self, day, tag, text=None, width=1280):
        raw = b"\x89PNG\r\n\x1a\n" + b"\x00\x00\x00\x0dIHDR" + width.to_bytes(4) + (720).to_bytes(4) + tag.encode()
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

    def test_pending_is_unique_and_bad_ihdr_is_excluded(self):
        self.add("20261221", "pending")
        self.add("20261222", "pending")
        self.add("20261222", "broken")
        broken = self.root / "captures/20261222/broken.png"
        raw = broken.read_bytes()
        broken.write_bytes(raw[:12] + b"bad!" + raw[16:])
        self.add("20261222", "black")
        (self.root / "captures/20261222/black.meta.json").write_text('{"black":true}')
        self.assertEqual(prepare(self.root, {"20261222"}), dict(pending=1, excluded=2))

    def test_export_rejects_corrupt_snapshot_and_never_exports_changed_label(self):
        self.add("20261221", "train", "15 .5 .5 .1 .2")
        self.add("20261222", "held", "2 .5 .5 .1 .2")
        val = self.root / "captures/20261222/held.png"
        sha = hashlib.sha256(val.read_bytes()).hexdigest()
        path = self.root / "yolo16/reviews" / (sha + ".txt")
        path.write_bytes(b"x" * (MAX_LABEL + 1))
        with self.assertRaises(ValueError):
            prepare(self.root, {"20261222"})
        path.write_bytes(b"\xff")
        with self.assertRaises(ValueError):
            prepare(self.root, {"20261222"})
        path.write_text("2 .5 .5 .1 .2")
        from yolo16 import prepare as module
        original = module.read_snapshot
        reads = 0

        def changed(target, maximum):
            nonlocal reads
            if target == path:
                reads += 1
                if reads == 2:
                    path.write_text("3 .5 .5 .1 .2")
            return original(target, maximum)

        out = self.root / "tampered"
        with mock.patch.object(module, "read_snapshot", side_effect=changed):
            with self.assertRaises(ValueError):
                prepare(self.root, {"20261222"}, out)
        self.assertFalse((out / "data.yaml").exists())
        self.assertFalse((out / "labels/val" / (sha + ".txt")).exists())

    def test_orphan_archive_never_becomes_pending(self):
        self.add("20261221", "pending")
        source = self.root / "captures/20261221/pending.png"
        raw = source.read_bytes()
        sha = hashlib.sha256(raw).hexdigest()
        archive = self.root / "yolo16/originals/20261221" / (sha + ".png")
        archive.parent.mkdir(parents=True)
        archive.write_bytes(raw)
        with self.assertRaises(ValueError):
            prepare(self.root, set())
        self.assertTrue(source.exists())
        self.assertTrue(archive.exists())
    def test_bad_label(self):
        for text in ["16 .5 .5 .1 .1", "0 1 1 .2 .2"]:
            self.add("20261222", "bad", text)
            with self.assertRaises(SystemExit):
                prepare(self.root, set())

    def test_export_is_atomic_and_can_isolate_orphan(self):
        self.add("20261221", "train", "1 .5 .5 .1 .1")
        self.add("20261222", "val", "")
        self.add("20261222", "lost")
        raw = (self.root / "captures/20261222/lost.png").read_bytes()
        dest = self.root / "yolo16/originals/20261222"
        dest.mkdir(parents=True)
        (dest / (hashlib.sha256(raw).hexdigest()+".png")).write_bytes(raw)
        out = self.root / "export"
        with self.assertRaises(ValueError):
            prepare(self.root, {"20261222"}, out)
        self.assertFalse(out.exists())
        report = prepare(self.root, {"20261222"}, out, skip_invalid=True)
        self.assertEqual(report["val"], 1)
        self.assertGreater(report["quarantined"], 0)
        self.assertTrue((out / "data.yaml").exists())

    def test_cross_midnight_capture_is_not_split(self):
        for n, day in enumerate(["20261221", "20261222"]):
            self.add(day, f"000000000000000_1234_{n:016x}", "")
        with self.assertRaisesRegex(ValueError, "会话"):
            prepare(self.root, {"20261222"})
