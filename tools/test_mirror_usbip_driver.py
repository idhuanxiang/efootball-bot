import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
import mirror_usbip_driver as mirror

class MirrorTests(unittest.TestCase):
    def test_existing_different_object_never_overwritten(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "driver"
            p.write_bytes(b"original")
            with patch.object(mirror, "fetch", return_value=b"unexpected"), patch.object(mirror.subprocess, "run") as command:
                with self.assertRaisesRegex(RuntimeError, "Refusing"):
                    mirror.publish("https://example.test", "driver", p, mirror.digest(b"original"), "application/octet-stream")
                command.assert_not_called()

    def test_already_verified_object_is_not_written(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "driver"
            p.write_bytes(b"same")
            with patch.object(mirror, "fetch", return_value=b"same"), patch.object(mirror.subprocess, "run") as command:
                mirror.publish("https://example.test", "driver", p, mirror.digest(b"same"), "application/octet-stream")
                command.assert_not_called()

    def test_upload_is_conditional_and_verified_by_public_readback(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "driver"
            p.write_bytes(b"same")
            with patch.object(mirror, "fetch", side_effect=[None, b"same"]), patch.object(mirror.subprocess, "run") as command, patch.dict(mirror.os.environ, {"R2_BUCKET":"fixture","R2_ENDPOINT":"https://example.test"}):
                mirror.publish("https://example.test", "driver", p, mirror.digest(b"same"), "application/octet-stream")
                args = command.call_args.args[0]
                self.assertIn("--if-none-match", args)
                self.assertIn(mirror.PREFIX + "driver", args)
                self.assertNotIn("latest.json", args)

if __name__ == "__main__":
    unittest.main()
