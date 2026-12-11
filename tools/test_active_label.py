"""Filesystem-only regression for preserving previous label queues."""

import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch


class OutputDirectoryTests(unittest.TestCase):
    def test_existing_directory_and_original_files_stay_intact(self):
        spec = importlib.util.spec_from_file_location(
            "active_label_under_test", Path(__file__).with_name("active_label.py")
        )
        module = importlib.util.module_from_spec(spec)
        # The filesystem helper does not use image decoding.
        with patch.dict("sys.modules", {"PIL": type("PIL", (), {"Image": object()})}):
            spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as scratch:
            first = Path(scratch) / "queue"
            self.assertEqual(Path(module.new_output_dir(first)), first)
            original = first / "keep.png"
            original.write_bytes(b"original")
            second = Path(module.new_output_dir(first))
            self.assertNotEqual(first, second)
            self.assertEqual(first.parent, second.parent)
            self.assertTrue(second.is_dir())
            self.assertEqual(original.read_bytes(), b"original")


if __name__ == "__main__":
    unittest.main()
