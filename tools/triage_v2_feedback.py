"""Read only evidence metadata; never extract, copy, or execute a feedback ZIP."""
import argparse
import json
import re
import struct
from pathlib import Path
from zipfile import BadZipFile, ZipFile
from zlib import error as ZlibError

MIB = 1024 * 1024
VERSION = re.compile(rb"(?m)^efootball-bot v2 ([0-9]+\.[0-9]+\.[0-9]+(?:[-.][a-zA-Z0-9.]+)?)\r?$")
PNG = b"\x89PNG\r\n\x1a\n"


def inspect(path: Path) -> dict:
    if path.stat().st_size > 32 * MIB:
        raise ValueError("archive exceeds 32 MiB")
    with ZipFile(path) as archive:
        members = archive.infolist()
        if len(members) > 128 or sum(item.file_size for item in members) > 64 * MIB:
            raise ValueError("archive exceeds member or decoded-size budget")
        names = [item.filename for item in members]
        if len(set(names)) != len(names):
            raise ValueError("duplicate archive member")
        if any(
            not n or n.startswith(("/", "\\")) or "\\" in n or ":" in n
            or any(part in ("..", ".") for part in n.split("/"))
            for n in names
        ):
            raise ValueError("unexpected archive path")
        entries = {item.filename: item for item in members}

        def read(name: str, limit: int, prefix: int | None = None) -> bytes | None:
            item = entries.get(name)
            if item is None or not 0 < item.file_size <= limit or item.flag_bits & 1:
                return None
            with archive.open(item) as file:
                return file.read(prefix if prefix is not None else limit + 1)

        versions = VERSION.findall(read("env.txt", 32 * 1024) or b"")
        version = versions[0].decode("ascii") if len(versions) == 1 else None
        has_log = bool((read("runtime-log.txt", 4 * MIB) or b"").strip())
        nav = None
        try:
            nav = json.loads(read("navigation.json", 2 * MIB) or b"null")
        except (ValueError, RecursionError):
            pass
        events = len(nav) if isinstance(nav, list) and all(isinstance(row, dict) for row in nav) else 0

        header = read("screenshot.png", 16 * MIB, 24) or b""
        size = None
        if len(header) == 24 and header.startswith(PNG + b"\x00\x00\x00\x0dIHDR"):
            w, h = struct.unpack(">II", header[16:])
            if 0 < w <= 7680 and 0 < h <= 4320:
                size = [w, h]
        reasons = []
        if not version:
            reasons.append("missing_or_ambiguous_version")
        if not has_log or not events:
            reasons.append("missing_usable_log_or_navigation")
        if size is None:
            reasons.append("missing_or_unrecognized_screenshot")
        return {
            "status": "clue_only" if reasons else "single_frame_manual_review",
            "version": version,
            "runtime_log_present": has_log,
            "navigation_entries_unverified": events,
            "snapshot_header_size": size,
            "reasons": reasons,
            "sequence_verified": False,
        }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(inspect(args.archive), ensure_ascii=False))
    except (OSError, BadZipFile, ValueError, RuntimeError, NotImplementedError, ZlibError) as exc:
        parser.exit(2, f"Archive not reviewed ({type(exc).__name__}).\n")


if __name__ == "__main__":
    main()
