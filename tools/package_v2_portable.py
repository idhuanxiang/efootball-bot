"""Create the single-file Windows portable app from an already compiled EXE.

The same native executable is used by NSIS. The deterministic resource ZIP is
injected into a named PE RCDATA resource (not appended as an arbitrary trailer).
No signing or runtime dependency downloads are performed.
"""
from __future__ import annotations
import argparse
import ctypes
from hashlib import sha256
import os
from pathlib import Path
import shutil
import struct
import tempfile
import time
import zipfile
import io

NAME = "EFOOTBALL_BUNDLE_V1"
MAGIC = b"EFBZIP1\0"
MAX_ZIP = 512 * 1024 * 1024

REQUIRED = {
    "models/v6/PP-OCRv6_det_small.onnx", "models/v6/PP-OCRv6_rec_small.onnx",
    "models/v6/ppocrv6_small_dict.txt", "models/v6_tiny/PP-OCRv6_det_tiny.onnx",
    "models/v6_tiny/PP-OCRv6_rec_tiny.onnx", "models/v6_tiny/ppocrv6_tiny_dict.txt",
    "models/yolo/yolo26n.onnx", "models/yolo/classes.txt", "onnxruntime.dll",
    "xinput1_3.dll", "xinput1_4.dll",
}
DML = {"DirectML.dll", "onnxruntime_providers_shared.dll", "ONNXRuntime-LICENSE.txt",
       "ONNXRuntime-ThirdPartyNotices.txt", "DirectML-LICENSE.txt", "DirectML-ThirdPartyNotices.txt"}
VIIPER = {"viiper.exe", "VIIPER-LICENSE.txt", "VIIPER-SOURCE.txt"}
INT8 = {"models/v6/int8/PP-OCRv6_det_small_int8.onnx", "models/v6/int8/PP-OCRv6_rec_small_int8.onnx"}


def collect(root: Path, changelog: Path) -> dict[str, Path]:
    if not root.is_dir() or root.is_symlink():
        raise ValueError("resource staging must be a regular directory")
    paths = {}
    for path in root.rglob("*"):
        if path.is_symlink():
            raise ValueError(f"unexpected symlink in staged resources: {path}")
        if path.is_dir():
            continue
        rel = path.relative_to(root).as_posix()
        if not path.is_file() or path.stat().st_size == 0:
            raise ValueError(f"nonregular or empty staged resource: {rel}")
        paths[rel] = path
    required = REQUIRED | DML | VIIPER
    names = set(paths)
    if not required <= names or not names <= required | INT8 or (names & INT8 and not INT8 <= names):
        raise ValueError(f"incomplete or unexpected release resources: missing {sorted(required - names)}, unexpected {sorted(names - required - INT8)}")
    if not changelog.is_file() or changelog.is_symlink() or not changelog.stat().st_size:
        raise ValueError("CHANGELOG.md missing or empty")
    paths["CHANGELOG.md"] = changelog
    return paths


def make_archive(paths: dict[str, Path]) -> bytes:
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as archive:
        for name, path in sorted(paths.items()):
            # Fixed order, timestamps and permissions, no host path in output.
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            archive.writestr(info, path.read_bytes(), compress_type=zipfile.ZIP_DEFLATED, compresslevel=6)
    payload = out.getvalue()
    verify_archive(payload, paths)
    return payload


def verify_archive(payload: bytes, paths: dict[str, Path]) -> None:
    with zipfile.ZipFile(io.BytesIO(payload)) as archive:
        if archive.namelist() != sorted(paths):
            raise ValueError("embedded ZIP entry set/order mismatch")
        for name, path in paths.items():
            if sha256(archive.read(name)).digest() != sha256(path.read_bytes()).digest():
                raise ValueError(f"embedded ZIP entry bytes differ: {name}")


def wrap_resource(payload: bytes) -> bytes:
    if not 0 < len(payload) <= MAX_ZIP:
        raise ValueError("resource ZIP is empty or too large")
    return MAGIC + sha256(payload).digest() + payload


def unwrap_resource(resource: bytes) -> bytes:
    if len(resource) <= 40 or resource[:8] != MAGIC or len(resource) > MAX_ZIP + 40:
        raise ValueError("invalid portable resource header")
    payload = resource[40:]
    if sha256(payload).digest() != resource[8:40]:
        raise ValueError("portable resource digest mismatch")
    return payload


def require_unsigned_pe(path: Path) -> None:
    # UpdateResource invalidates an Authenticode signature. Fail closed if the
    # build is ever signed upstream; sign the portable result after injection.
    with path.open("rb") as f:
        if f.read(2) != b"MZ":
            raise ValueError("base executable is not PE")
        f.seek(0x3C)
        pe_offset = struct.unpack("<I", f.read(4))[0]
        f.seek(pe_offset)
        if f.read(4) != b"PE\0\0":
            raise ValueError("invalid PE signature")
        coff = f.read(20)
        if len(coff) != 20:
            raise ValueError("truncated COFF header")
        optional_size = struct.unpack_from("<H", coff, 16)[0]
        opt = f.read(optional_size)
        magic = struct.unpack_from("<H", opt)[0]
        directory = {0x10B: 96, 0x20B: 112}.get(magic)
        if directory is None or len(opt) < directory + 40:
            raise ValueError("invalid PE optional header")
        if struct.unpack_from("<II", opt, directory + 4 * 8) != (0, 0):
            raise ValueError("base executable is already signed; sign after resource injection")


def kernel():
    if os.name != "nt":
        raise RuntimeError("PE resource injection requires Windows")
    from ctypes import wintypes
    dll = ctypes.WinDLL("kernel32", use_last_error=True)
    signatures = {
        "BeginUpdateResourceW": ([wintypes.LPCWSTR, wintypes.BOOL], wintypes.HANDLE),
        "UpdateResourceW": ([wintypes.HANDLE, ctypes.c_void_p, wintypes.LPCWSTR, wintypes.WORD,
                              ctypes.c_void_p, wintypes.DWORD], wintypes.BOOL),
        "EndUpdateResourceW": ([wintypes.HANDLE, wintypes.BOOL], wintypes.BOOL),
        "LoadLibraryExW": ([wintypes.LPCWSTR, wintypes.HANDLE, wintypes.DWORD], wintypes.HMODULE),
        "FindResourceW": ([wintypes.HMODULE, wintypes.LPCWSTR, ctypes.c_void_p], wintypes.HRSRC),
        "LoadResource": ([wintypes.HMODULE, wintypes.HRSRC], wintypes.HGLOBAL),
        "LockResource": ([wintypes.HGLOBAL], ctypes.c_void_p),
        "SizeofResource": ([wintypes.HMODULE, wintypes.HRSRC], wintypes.DWORD),
        "FreeLibrary": ([wintypes.HMODULE], wintypes.BOOL),
    }
    for name, (args, ret) in signatures.items():
        fun = getattr(dll, name)
        fun.argtypes, fun.restype = args, ret
    return dll


def read_pe_resource(path: Path) -> bytes:
    dll = kernel()
    module = dll.LoadLibraryExW(str(path.resolve()), None, 0x2 | 0x20)
    if not module:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        resource = dll.FindResourceW(module, NAME, ctypes.c_void_p(10))
        if not resource:
            raise ctypes.WinError(ctypes.get_last_error())
        size = dll.SizeofResource(module, resource)
        handle = dll.LoadResource(module, resource)
        data = dll.LockResource(handle)
        if not data or not 40 < size <= MAX_ZIP + 40:
            raise ValueError("invalid PE resource length")
        return ctypes.string_at(data, size)
    finally:
        dll.FreeLibrary(module)


def inject(path: Path, resource: bytes) -> None:
    dll = kernel()
    handle = dll.BeginUpdateResourceW(str(path.resolve()), False)
    if not handle:
        raise ctypes.WinError(ctypes.get_last_error())
    buf = ctypes.create_string_buffer(resource, len(resource))
    try:
        if not dll.UpdateResourceW(handle, ctypes.c_void_p(10), NAME, 0, buf, len(resource)):
            raise ctypes.WinError(ctypes.get_last_error())
    except BaseException:
        dll.EndUpdateResourceW(handle, True)
        raise
    if not dll.EndUpdateResourceW(handle, False):
        raise ctypes.WinError(ctypes.get_last_error())


def package(base: Path, output: Path, paths: dict[str, Path]) -> None:
    require_unsigned_pe(base)
    if output.exists():
        raise FileExistsError(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    start = time.perf_counter()
    payload = make_archive(paths)
    print(f"Portable ZIP {len(payload)} bytes; pack and byte verification {time.perf_counter()-start:.2f}s")
    fd, temp = tempfile.mkstemp(prefix="portable-", suffix=".exe", dir=output.parent)
    os.close(fd)
    target = Path(temp)
    try:
        shutil.copyfile(base, target)
        resource = wrap_resource(payload)
        inject(target, resource)
        # Read the PE resource using Windows itself, then verify its digest and
        # every original file, not simply the final EXE size.
        readback = unwrap_resource(read_pe_resource(target))
        if readback != payload:
            raise ValueError("PE resource does not match generated archive")
        verify_archive(readback, paths)
        os.rename(target, output)  # Windows fails if destination already exists
        print(f"Verified portable PE: {output.name} ({output.stat().st_size} bytes)")
    finally:
        target.unlink(missing_ok=True)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--base", type=Path, required=True)
    parser.add_argument("--resources", type=Path, required=True)
    parser.add_argument("--changelog", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    package(args.base, args.out, collect(args.resources, args.changelog))


if __name__ == "__main__":
    main()
