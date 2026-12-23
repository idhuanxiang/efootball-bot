"""Build and verify the versioned YOLO recovery archive."""
import hashlib
import re
import sys
import zipfile
from pathlib import Path


def package(target):
    root = Path(__file__).resolve().parents[1]
    pins = (root / "v2/src-tauri/model_integrity.rs").read_text(encoding="utf8")
    files = {}
    for name, key in [("yolo26n.onnx", "ONNX"), ("classes.txt", "CLASSES")]:
        data = (root / "src/EfootballBot/models/yolo" / name).read_bytes()
        pin = re.search(rf'YOLO_{key}_SHA256: &str\s*=\s*"([a-f0-9]+)"', pins)
        if not pin or hashlib.sha256(data).hexdigest() != pin[1]:
            raise ValueError(f"Model integrity check failed for {name}")
        files[name] = data
    with zipfile.ZipFile(target, "x") as archive:
        for name, data in files.items():
            archive.writestr(zipfile.ZipInfo(name), data, zipfile.ZIP_DEFLATED, 6)
    with zipfile.ZipFile(target) as archive:
        if archive.namelist() != list(files) or any(archive.read(k) != v for k, v in files.items()):
            raise ValueError("Invalid YOLO recovery archive")


if __name__ == "__main__":
    package(sys.argv[1])
