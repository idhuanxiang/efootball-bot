#!/usr/bin/env python3
"""Prepare an auditable train/validation view without modifying source fixtures."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
from collections import Counter
from pathlib import Path

IMAGE_EXTS = {".jpg", ".jpeg", ".png", ".webp", ".bmp"}
LEGACY_VAL_DUPLICATES = {
    "233412_804.jpg": "26fc006e0f23e3d71c4c44503d5de566885b0b3a268b67e359fed5e3a8508370",
    "225603_680.jpg": "783bce3b56344f515311638306d9d3c3405df4c86a7ef3d7d2d9a346b60cd878",
    "popup_login_bonus_popup.png": "ce1572866d7420edbdde8f8167019729c13e53670f4e59999729f08f0f958fdf",
}
LEGACY_TRAIN_BATCHES = {"20261127", "20261128"}


def capture_batch(name: str) -> str | None:
    # Date prefix from the old ingestion script or explicit ID from the new one.
    match = re.match(r"^batch-([a-z0-9-]+)__", name) or re.match(r"^s(\d{8})_", name)
    return match[1] if match else None


def split_manifest(
    dataset: Path, *, legacy: bool = True, pending: tuple[tuple[Path, Path, str], ...] = ()
) -> dict:
    train_hashes, train_batches = {}, {}
    manifest = {"format": 1, "train": [], "val": [], "excluded": []}
    manifest["class_boxes"] = {}
    for split in ("train", "val"):
        boxes = Counter()
        directory = dataset / "images" / split
        stems = set()
        entries = [(image, dataset / "labels" / split / f"{image.stem}.txt")
                   for image in directory.iterdir()
                   if image.is_file() and image.suffix.lower() in IMAGE_EXTS]
        entries.extend((image, label) for image, label, dest in pending if dest == split)
        for image, label in sorted(entries, key=lambda pair: pair[0].name):
            image_sha = hashlib.sha256(image.read_bytes()).hexdigest()
            batch = capture_batch(image.name)
            label_bytes = label.read_bytes()
            row = {
                "image": f"images/{split}/{image.name}",
                "label": f"labels/{split}/{label.name}",
                "image_sha256": image_sha,
                "label_sha256": hashlib.sha256(label_bytes).hexdigest(),
            }
            if image.stem in stems:
                raise ValueError(f"Two images resolve to the same label in {split}: {image.stem}")
            stems.add(image.stem)
            if batch:
                row["capture_batch"] = batch
            if split == "train":
                train_hashes.setdefault(image_sha, image.name)
                if batch:
                    train_batches.setdefault(batch, image.name)
            else:
                if image_sha in train_hashes:
                    if legacy and LEGACY_VAL_DUPLICATES.get(image.name) == image_sha:
                        manifest["excluded"].append(dict(row, reason="legacy_exact_duplicate"))
                        continue
                    raise ValueError(f"Exact train/val duplicate: {train_hashes[image_sha]} = {image.name}")
                if batch in train_batches:
                    if legacy and batch in LEGACY_TRAIN_BATCHES and image.name.startswith(f"s{batch}_"):
                        manifest["excluded"].append(dict(row, reason="legacy_train_capture_batch"))
                        continue
                    raise ValueError(f"Capture batch {batch} crosses train/val: {train_batches[batch]} and {image.name}")
            manifest[split].append(row)
            boxes.update(line.split()[0] for line in label_bytes.decode("utf-8-sig").splitlines() if line.strip())
        manifest["class_boxes"][split] = dict(sorted(boxes.items()))

    if not manifest["train"] or not manifest["val"]:
        raise ValueError("Guarded train and validation must both be nonempty")
    return manifest


def manifest_json(manifest: dict) -> str:
    return json.dumps(manifest, indent=2, ensure_ascii=False) + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dataset", type=Path, nargs="?", default=Path(__file__).parent / "dataset")
    parser.add_argument("--strict", action="store_true", help="Reject even known legacy overlaps")
    parser.add_argument("--manifest", type=Path)
    args = parser.parse_args()
    try:
        manifest = split_manifest(args.dataset, legacy=not args.strict)
    except (OSError, ValueError) as ex:
        parser.exit(1, f"{ex}\n")
    if args.manifest:
        args.manifest.write_text(manifest_json(manifest), encoding="utf-8")
    print(f"train={len(manifest['train'])} val={len(manifest['val'])} excluded={len(manifest['excluded'])}")


if __name__ == "__main__":
    main()
