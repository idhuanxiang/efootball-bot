"""Read-only local triage. JSONL to stdout; no deletion, copying or implicit labels."""
import argparse
import hashlib
import json
from pathlib import Path


def classify(width, mean, contrast, edges, verdict):
    # Heuristics for prioritising human review, never grounds for a negative label.
    if mean < 12 and contrast < 8:
        return "black"
    if width <= 640:
        return "thumbnail"
    if edges < 3:
        return "low_detail"
    if verdict == "clean":
        return "check_labels"
    return "review"


def measure(path):
    from PIL import Image, ImageFilter, ImageStat
    with Image.open(path) as image:
        width, height = image.size
        if width * height > 16_777_216 or min(width, height) < 4:
            raise ValueError("unsupported frame size")
        gray = image.convert("L")
        gray.thumbnail((640, 360))
        stats = ImageStat.Stat(gray)
        edges = gray.filter(ImageFilter.FIND_EDGES).crop((1, 1, gray.width - 1, gray.height - 1))
        return width, height, stats.mean[0], stats.stddev[0], ImageStat.Stat(edges).mean[0]


def audit(root, budget, measure_image=measure):
    seen = {}
    for path in sorted(root.rglob("*.png")):
        if path.is_symlink() or not path.resolve().is_relative_to(root.resolve()):
            continue
        # Keep the same source folder together when making a train/validation split.
        group = path.parent.relative_to(root).as_posix()
        entry = {"file": path.relative_to(root).as_posix(), "group": group}
        try:
            size = path.stat().st_size
            with path.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            width, height, mean, contrast, edges = measure_image(path)
            meta = path.with_suffix(".meta.json")
            data = {}
            if not meta.is_symlink() and meta.is_file() and meta.stat().st_size <= 1_048_576:
                data = json.loads(meta.read_text(encoding="utf-8-sig"))
            labels = data.get("labels") or {}
            label = path.with_suffix(".txt")
            verdict = labels.get("verdict")
            if label.is_symlink() or not label.is_file() or not label.stat().st_size or labels.get("needs_review"):
                verdict = "review"
            quality = classify(width, mean, contrast, edges, verdict)
            entry.update(width=width, height=height, bytes=size, sha256=digest,
                         edge_score=round(edges, 2), quality=quality, selected=False)
            if digest in seen:
                entry["duplicate_of"] = seen[digest]
            elif quality in {"review", "check_labels"}:
                if size <= budget:
                    budget -= size
                    seen[digest] = entry["file"]
                    entry["selected"] = True
                else:
                    entry["over_budget"] = True
        except (OSError, ValueError, AttributeError, TypeError, SyntaxError):
            entry["quality"] = "invalid"
        yield entry


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--budget-mib", type=int, default=512)
    args = parser.parse_args()
    if not args.root.is_dir() or args.budget_mib < 1:
        parser.error("expected a directory and a positive image budget")
    for row in audit(args.root, args.budget_mib * 1024 * 1024):
        print(json.dumps(row, ensure_ascii=False))


if __name__ == "__main__":
    main()
