"""Build and verify the pinned YOLO model recovery archive."""
import hashlib
import re
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PINS = ROOT / "v2/src-tauri/model_integrity.rs"
MEMBERS = {"yolo26n.onnx": "ONNX", "classes.txt": "CLASSES"}


def model_pins(path=PINS):
    text = path.read_text(encoding="utf8")
    result = {}
    for name, key in MEMBERS.items():
        matches = re.findall(rf'YOLO_{key}_SHA256: &str\s*=\s*"([a-f0-9]{{64}})"', text)
        if len(matches) != 1:
            raise ValueError(f"Missing or ambiguous model pin for {name}")
        result[name] = matches[0]
    tags = re.findall(r'YOLO_RECOVERY_TAG: &str\s*=\s*"([^"]+)"', text)
    if len(tags) != 1:
        raise ValueError("Missing or ambiguous YOLO recovery release tag")
    return result, tags[0]


def recovery_key(pins):
    return f"models/yolo/{pins['yolo26n.onnx']}/{pins['classes.txt']}/yolo.zip"


def verify_archive(path, pins):
    # Identity is the exact pair, not compression metadata (which may vary
    # between zlib versions and operating systems).
    with zipfile.ZipFile(path) as archive:
        if sorted(archive.namelist()) != sorted(MEMBERS):
            raise ValueError("Invalid YOLO recovery archive member list")
        for name, expected in pins.items():
            if hashlib.sha256(archive.read(name)).hexdigest() != expected:
                raise ValueError(f"Model integrity check failed for {name}")


def package(target):
    pins, _ = model_pins()
    files = {}
    for name, expected in pins.items():
        data = (ROOT / "src/EfootballBot/models/yolo" / name).read_bytes()
        if hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f"Model integrity check failed for {name}")
        files[name] = data
    with zipfile.ZipFile(target, "x") as archive:
        for name, data in files.items():
            archive.writestr(zipfile.ZipInfo(name), data, zipfile.ZIP_DEFLATED, 6)
    verify_archive(target, pins)


if __name__ == "__main__":
    package(sys.argv[1])
