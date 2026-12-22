"""Publish the exact official signed USB/IP driver as an immutable R2 mirror.

Never modifies app release objects, manifests or existing different bytes.
The upstream BSD license is served next to the driver.
"""
from hashlib import sha256
from pathlib import Path
import os
import subprocess
import tempfile
from urllib.request import Request, urlopen
from urllib.error import HTTPError
from time import sleep

FILENAME = "USBip-0.9.8.1-x64.exe"
SOURCE = "https://github.com/vadimgrn/usbip-win2/releases/download/v.0.9.8.1/" + FILENAME
EXPECTED = "38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a"
LICENSE_HASH = "4a4d332cbf1c623639df7ffc756243d86462beb4c79c8b11081cb44a4792eda2"
PREFIX = "drivers/usbip-win2/0.9.8.1/"
LIMIT = 64 * 1024 * 1024

def digest(data: bytes) -> str:
    return sha256(data).hexdigest()

def fetch(url: str, *, missing_ok: bool = False) -> bytes | None:
    try:
        with urlopen(Request(url, headers={"User-Agent": "eFootballBot-driver-mirror", "Cache-Control": "no-cache"}), timeout=60) as response:
            data = response.read(LIMIT + 1)
    except HTTPError as exc:
        if missing_ok and exc.code == 404:
            return None
        raise
    if not data or len(data) > LIMIT:
        raise RuntimeError("Missing or oversized mirror object")
    return data

def publish(public_base: str, item: str, path: Path, expected: str, content_type: str):
    data = path.read_bytes()
    if digest(data) != expected:
        raise RuntimeError("Local SHA-256 mismatch: " + item)
    key = PREFIX + item
    url = public_base.rstrip("/") + "/" + key
    current = fetch(url, missing_ok=True)
    if current is not None and digest(current) != expected:
        raise RuntimeError("Refusing to overwrite differing public object: " + key)
    if current is None:
        # Conditional create protects even when R2 read-after-write is delayed.
        subprocess.run(["aws", "s3api", "put-object",
                        "--bucket", os.environ["R2_BUCKET"], "--key", key,
                        "--endpoint-url", os.environ["R2_ENDPOINT"], "--region", "auto",
                        "--body", str(path), "--if-none-match", "*",
                        "--content-type", content_type,
                        "--cache-control", "public,max-age=31536000,immutable",
                        "--output", "json"], check=True, timeout=180)
    for delay in (0, 2, 5, 10):
        sleep(delay)
        current = fetch(url, missing_ok=True)
        if current is not None:
            if digest(current) != expected:
                raise RuntimeError("Public SHA-256 mismatch: " + key)
            print(f"Verified public {key} ({len(current)} bytes) SHA-256 {expected}")
            return
    raise RuntimeError("Public readback unavailable: " + key)

def main():
    base = os.environ["R2_PUBLIC_BASE"]
    if not base.startswith("https://") or not os.environ["R2_ENDPOINT"].startswith("https://"):
        raise RuntimeError("R2 URLs must use HTTPS")
    license_path = Path(__file__).resolve().parents[1] / "legal" / "USBIP-WIN2-LICENSE.txt"
    with tempfile.TemporaryDirectory(prefix="usbip-mirror-") as temp:
        installer = Path(temp) / FILENAME
        data = fetch(SOURCE)
        if digest(data) != EXPECTED:
            raise RuntimeError("Upstream official driver SHA-256 mismatch")
        installer.write_bytes(data)
        # Legal material is available before executable publication.
        publish(base, "LICENSE.txt", license_path, LICENSE_HASH, "text/plain; charset=utf-8")
        publish(base, FILENAME, installer, EXPECTED, "application/octet-stream")

if __name__ == "__main__":
    main()
