"""Audit reviewed HD captures and optionally export an isolated Ultralytics dataset."""
import argparse
import hashlib
import json
import re
import sys
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from prepare_dataset import validate_label


def classes():
    names = (HERE / "classes.txt").read_text().splitlines()
    legacy = (HERE.parent / "label.txt").read_text().splitlines()
    schema = (HERE / "data.yaml").read_text().splitlines()
    if len(legacy) != 9 or names != legacy + [
        "popup_panel", "button_focused", "button_unfocused", "checkmark_selected",
        "event_card", "reward_claimed", "loading_indicator"
    ] or schema != ["train: images/train", "val: images/val", "nc: 16", "names:"] + [
        f"  {i}: {name}" for i, name in enumerate(names)
    ]:
        raise ValueError("类别清单顺序不一致")
    return names


def current_label(data, sha):
    """Return the newest immutable revision, with original review as revision zero."""
    base = data / "yolo16" / "reviews" / (sha + ".txt")
    if not base.is_file():
        return None
    if base.resolve() != base.absolute():
        raise ValueError("复核文件路径不能重定向")
    revisions = data / "yolo16" / "revisions" / sha
    if revisions.exists() and revisions.resolve() != revisions.absolute():
        raise ValueError("历史版本目录不能重定向")
    versions = sorted(p for p in revisions.glob("*.txt") if re.fullmatch(r"[0-9]{8}", p.stem) and int(p.stem) > 0)
    if not versions:
        return base
    last = versions[-1]
    if not last.is_file() or last.resolve() != last.absolute():
        raise ValueError("最新复核文件不可读取或路径被重定向")
    return last

def prepare(data, val_days, out=None, require_ready=False):
    names = classes()
    archive = data / "yolo16" / "originals"
    if not (data / "captures").is_dir() and not archive.is_dir():
        raise ValueError("请选择包含 captures 或 yolo16 归档的 data 根目录")
    counts = {"train": Counter(), "val": Counter()}
    stats = Counter()
    seen = {}
    # Prefer capture paths for duplicate reporting and use archival copies if
    # the source is later cleaned. Same day+digest is one review, not two.
    represented = set()
    sources = [(p, False) for p in sorted((data / "captures").glob("????????/*.png"))]
    sources.extend((p, True) for p in sorted(archive.glob("????????/*.png")))
    for image, archived in sources:
        day = image.parent.name
        if not re.fullmatch(r"[0-9]{8}", day) or image.resolve() != image.absolute():
            continue
        with image.open("rb") as f:
            header = f.read(24)
            w, h = int.from_bytes(header[16:20]), int.from_bytes(header[20:24])
            if (header[:8] != b"\x89PNG\r\n\x1a\n" or w <= 640 or not h
                    or w*h > 16777216 or image.stat().st_size > 32*1024*1024):
                stats["excluded"] += 1
                continue
            f.seek(0)
            sha = hashlib.file_digest(f, "sha256").hexdigest()
        if archived and image.stem != sha:
            raise ValueError("归档原图摘要不匹配")
        if archived and (day, sha) in represented:
            continue
        label = current_label(data, sha)
        if label is None:
            if not archived:
                stats["pending"] += 1
            continue
        represented.add((day, sha))
        split = "val" if day in val_days else "train"
        if sha in seen:
            if seen[sha][0] != split:
                raise ValueError("重复图片跨集合，请将同源日期放入同一集合")
            stats["duplicates"] += 1
            continue
        if label.stat().st_size > 65536:
            raise ValueError("复核文件超过大小限制")
        ids = set(validate_label(label, 16))
        if not ids and label.stat().st_size:
            raise ValueError(f"无效空白标注 {label.name}")
        counts[split].update(ids)
        stats[split] += 1
        if not ids:
            stats["negative"] += 1
        seen[sha] = split, image, label.read_bytes()
    print(dict(stats))
    for i, name in enumerate(names):
        print(f"{i:2} {name:22} train={counts['train'][i]} val={counts['val'][i]}")
    if require_ready and any(len(c) < 16 for c in counts.values()):
        raise ValueError("训练或验证集仍有缺类")
    if out:
        if not stats["train"] or not stats["val"]:
            raise ValueError("导出需要不同日期的训练和验证样本")
        out.mkdir(parents=True, exist_ok=False)
        for sha, (split, image, text) in seen.items():
            raw = image.read_bytes()
            if hashlib.sha256(raw).hexdigest() != sha:
                raise ValueError("采样已改变，请重新导出")
            for folder, ext, content in [("images", ".png", raw), ("labels", ".txt", text)]:
                dest = out / folder / split
                dest.mkdir(parents=True, exist_ok=True)
                (dest / (sha + ext)).write_bytes(content)
        (out / "classes.txt").write_bytes((HERE / "classes.txt").read_bytes())
        root = json.dumps(out.resolve().as_posix(), ensure_ascii=False)
        (out / "data.yaml").write_text(f"path: {root}\n" + (HERE / "data.yaml").read_text(), encoding="utf8")
    return stats


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("data", type=Path)
    parser.add_argument("--val-day", action="append", default=[])
    parser.add_argument("--out", type=Path)
    parser.add_argument("--require-ready", action="store_true")
    args = parser.parse_args()
    try:
        prepare(args.data.resolve(), set(args.val_day), args.out, args.require_ready)
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
