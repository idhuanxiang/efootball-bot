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
    negatives = dataset.parent / "negatives" / "images"
    reserved = {hashlib.sha256(p.read_bytes()).hexdigest() for p in negatives.glob("*")
                if p.is_file() and p.suffix.lower() in IMAGE_EXTS}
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

    # Source paths stay read-only. Reassign whole batches in both the local and ZIP views.
    moved_batches = {r["capture_batch"] for r in manifest["val"]
                     if r["image_sha256"] in reserved and "capture_batch" in r}
    retained = []
    for row in manifest["val"]:
        if row["image_sha256"] not in reserved and row.get("capture_batch") not in moved_batches:
            retained.append(row)
            continue
        if not legacy:
            raise ValueError(f"Negative in validation: {row['image']}")
        if row["image_sha256"] in train_hashes:
            raise ValueError(f"Duplicate negative: {row['image']}")
        train_hashes[row["image_sha256"]] = row["image"]
        for key in ("image", "label"):
            row["source_" + key] = row[key]
            row[key] = row[key].replace("/val/", "/train/")
        if any(r["label"] == row["label"] for r in manifest["train"]):
            raise ValueError(f"Negative label collision: {row['label']}")
        manifest["train"].append(row)
        for line in (dataset / row["source_label"]).read_text(encoding="utf-8-sig").splitlines():
            if line.strip():
                cls = line.split()[0]
                counts = manifest["class_boxes"]
                counts["train"][cls] = counts["train"].get(cls, 0) + 1
                counts["val"][cls] -= 1
    manifest["val"] = retained
    if not manifest["train"] or not manifest["val"]:
        raise ValueError("Guarded train and validation must both be nonempty")
    for subset in ("train", "val"):
        expected = {Path(row.get("source_label", row["label"])).name
                    for key in ("train", "val", "excluded") for row in manifest[key]
                    if row.get("source_label", row["label"]).startswith(f"labels/{subset}/")}
        extra = {p.name for p in (dataset / "labels" / subset).glob("*.txt")} - expected
        if extra:
            raise ValueError(f"Orphan labels in {subset}: {sorted(extra)[:5]}")
    manifest["fingerprint"] = hashlib.sha256(manifest_json(manifest).encode()).hexdigest()
    return manifest


def dataset_readiness(
    dataset: Path, classes: list[str] | tuple[str, ...], *, legacy: bool = True
) -> dict:
    """Read-only retrain readiness audit: class gaps, small-object bins, and split counts."""
    manifest = split_manifest(dataset, legacy=legacy)
    areas = {"tiny": 0, "small": 0, "medium_large": 0}
    total_boxes = 0
    for split in ("train", "val"):
        for row in manifest[split]:
            label_path = dataset / row.get("source_label", row["label"])
            for line in label_path.read_text(encoding="utf-8-sig").splitlines():
                parts = line.split()
                if len(parts) != 5:
                    continue
                area = float(parts[3]) * float(parts[4])
                total_boxes += 1
                if area < 0.002:
                    areas["tiny"] += 1
                elif area < 0.01:
                    areas["small"] += 1
                else:
                    areas["medium_large"] += 1
    missing = [
        f"{subset}/{name}"
        for subset in ("train", "val")
        for i, name in enumerate(classes)
        if not manifest["class_boxes"][subset].get(str(i))
    ]
    negatives = dataset.parent / "negatives" / "images"
    hard_negatives = sum(
        1 for p in negatives.glob("*") if p.is_file() and p.suffix.lower() in IMAGE_EXTS
    ) if negatives.is_dir() else 0
    return {
        "ready": bool(classes) and len(manifest["train"]) > 0 and len(manifest["val"]) > 0 and not missing,
        "train_images": len(manifest["train"]),
        "val_images": len(manifest["val"]),
        "excluded_images": len(manifest["excluded"]),
        "hard_negatives": hard_negatives,
        "total_boxes": total_boxes,
        "class_boxes": manifest["class_boxes"],
        "missing_classes": missing,
        "object_sizes": areas,
    }


def require_coverage(manifest, classes):
    gaps = [f"{subset}/{name}" for subset, counts in manifest["class_boxes"].items()
            for i, name in enumerate(classes) if not counts.get(str(i))]
    if gaps:
        raise ValueError("缺少正样本，禁止训练或上架：" + ", ".join(gaps))


def manifest_json(manifest: dict) -> str:
    return json.dumps(manifest, indent=2, ensure_ascii=False) + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dataset", type=Path, nargs="?", default=Path(__file__).parent / "dataset")
    parser.add_argument("--strict", action="store_true", help="Reject even known legacy overlaps")
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--readiness", action="store_true", help="Print JSON retrain readiness summary")
    parser.add_argument("--require-ready", action="store_true",
                        help="Print readiness and exit 2 when either split lacks positives")
    args = parser.parse_args()
    try:
        if args.readiness or args.require_ready:
            classes = [line.strip() for line in (args.dataset.parent / "label.txt").read_text(encoding="utf-8").splitlines() if line.strip()]
            report = dataset_readiness(args.dataset, classes, legacy=not args.strict)
            print(json.dumps(report, indent=2, ensure_ascii=False))
            if args.require_ready and not report["ready"]:
                parser.exit(2, "Insufficient positive examples for retraining.\n")
            return
        manifest = split_manifest(args.dataset, legacy=not args.strict)
    except (OSError, ValueError) as ex:
        parser.exit(1, f"{ex}\n")
    if args.manifest:
        args.manifest.write_text(manifest_json(manifest), encoding="utf-8")
    print(f"train={len(manifest['train'])} val={len(manifest['val'])} excluded={len(manifest['excluded'])}")


if __name__ == "__main__":
    main()
