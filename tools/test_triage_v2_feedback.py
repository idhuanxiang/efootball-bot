import json
import struct
import tempfile
import unittest
import warnings
from pathlib import Path
from zipfile import ZipFile

from triage_v2_feedback import PNG, inspect


class TriageTests(unittest.TestCase):
    def review(self, *entries):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "feedback.zip"
            with warnings.catch_warnings(), ZipFile(path, "w") as archive:
                warnings.simplefilter("ignore", UserWarning)
                for name, content in entries:
                    archive.writestr(name, content)
            return inspect(path)

    def test_log_only_is_never_a_replay(self):
        result = self.review(
            ("env.txt", "efootball-bot v2 2.1.5\n"),
            ("navigation.json", json.dumps([{"observed": "wrong"}])),
            ("runtime-log.txt", "frame report"),
        )
        self.assertEqual(result["status"], "clue_only")
        self.assertEqual(result["version"], "2.1.5")
        self.assertFalse(result["sequence_verified"])

    def test_png_header_and_log_still_require_manual_review(self):
        result = self.review(
            ("env.txt", "efootball-bot v2 2.2.3\n"),
            ("navigation.json", "[{}]"),
            ("runtime-log.txt", "frame report"),
            ("screenshot.png", PNG + struct.pack(">I4sII", 13, b"IHDR", 1280, 720)),
        )
        self.assertEqual(result["status"], "single_frame_manual_review")
        self.assertEqual(result["snapshot_header_size"], [1280, 720])
        self.assertFalse(result["sequence_verified"])

    def test_extra_private_payload_is_not_read_or_exported(self):
        result = self.review(("note.txt", "SECRET"), ("config.json", "SECRET"))
        self.assertNotIn("SECRET", str(result))
        self.assertEqual(result["status"], "clue_only")

    def test_traversal_duplicate_and_excessive_members_rejected(self):
        for entries in [
            (("../screenshot.png", "x"),),
            (("env.txt", "1"), ("env.txt", "2")),
            tuple((str(i), "x") for i in range(129)),
        ]:
            with self.subTest(entries=len(entries)), self.assertRaises(ValueError):
                self.review(*entries)


if __name__ == "__main__":
    unittest.main()
