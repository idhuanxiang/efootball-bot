import io
import pathlib
import struct
import tempfile
import unittest
import zipfile
from package_v2_portable import collect, make_archive, wrap_resource, unwrap_resource, require_unsigned_pe, REQUIRED, DML, VIIPER, INT8

class PackageTests(unittest.TestCase):
    def fixture(self, root):
        stage = root / "stage"
        for name in REQUIRED | DML | VIIPER:
            p = stage / name
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(name.encode())
        changelog = root / "CHANGELOG.md"
        changelog.write_text("test")
        return stage, changelog

    def test_archive_is_deterministic_and_contains_exact_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            stage, changelog = self.fixture(pathlib.Path(tmp))
            paths = collect(stage, changelog)
            a = make_archive(paths)
            b = make_archive(dict(reversed(list(paths.items()))))
            self.assertEqual(a, b)
            self.assertEqual(unwrap_resource(wrap_resource(a)), a)
            with zipfile.ZipFile(io.BytesIO(a)) as z:
                self.assertEqual(set(z.namelist()), REQUIRED | DML | VIIPER | {"CHANGELOG.md"})
                self.assertNotIn("ViGEmBusSetup.exe", z.namelist())

    def test_missing_or_unexpected_resources_fail_closed(self):
        with tempfile.TemporaryDirectory() as tmp:
            stage, changelog = self.fixture(pathlib.Path(tmp))
            stale = stage / "old.exe"
            stale.write_bytes(b"stale")
            with self.assertRaisesRegex(ValueError, "unexpected"):
                collect(stage, changelog)
            stale.unlink()
            (stage / "viiper.exe").unlink()
            with self.assertRaisesRegex(ValueError, "viiper.exe"):
                collect(stage, changelog)

    def test_corrupted_resource_rejected(self):
        data = bytearray(wrap_resource(b"example"))
        data[-1] ^= 1
        with self.assertRaisesRegex(ValueError, "digest mismatch"):
            unwrap_resource(bytes(data))

    def test_signed_base_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = pathlib.Path(tmp) / "base.exe"
            b = bytearray(400)
            b[:2] = b"MZ"
            struct.pack_into("<I", b, 0x3c, 64)
            b[64:68] = b"PE\0\0"
            struct.pack_into("<H", b, 68 + 16, 240)
            struct.pack_into("<H", b, 88, 0x20b)
            exe.write_bytes(b)
            require_unsigned_pe(exe)
            struct.pack_into("<II", b, 88+112+4*8, 350, 50)
            exe.write_bytes(b)
            with self.assertRaisesRegex(ValueError, "signed"):
                require_unsigned_pe(exe)

if __name__ == "__main__":
    unittest.main()
