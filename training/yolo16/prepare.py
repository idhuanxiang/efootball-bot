"""Audit reviewed HD captures and optionally export an isolated Ultralytics dataset."""
import argparse
import hashlib
import json
import os
import re
import sys
import tempfile
import stat
from contextlib import contextmanager
from dataclasses import dataclass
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


MAX_IMAGE = 32 * 1024 * 1024
MAX_LABEL = 65536


class InvalidSample(ValueError):
    pass


@contextmanager
def checked_open(path, maximum):
    before = path.lstat()
    if not stat.S_ISREG(before.st_mode) or path.resolve(strict=True) != path.absolute():
        raise InvalidSample("样本或复核文件不能重定向")
    if before.st_size > maximum:
        raise InvalidSample("样本或复核文件超过大小限制")
    with path.open("rb") as handle:
        opened = os.fstat(handle.fileno())
        if (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns) != (
            opened.st_dev, opened.st_ino, opened.st_size, opened.st_mtime_ns
        ):
            raise InvalidSample("文件已变化，请刷新后重试")
        yield handle, opened.st_size
        after = path.lstat()
        if (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns) != (
            after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns
        ):
            raise InvalidSample("文件已变化，请刷新后重试")


def read_snapshot(path, maximum):
    with checked_open(path, maximum) as (handle, expected):
        data = handle.read(maximum + 1)
        if len(data) != expected or len(data) > maximum:
            raise InvalidSample("文件已变化或超过大小限制")
    return data


def image_sha(path):
    with checked_open(path, MAX_IMAGE) as (handle, expected):
        header = handle.read(24)
        w, h = int.from_bytes(header[16:20]), int.from_bytes(header[20:24])
        if (len(header) != 24 or header[:8] != b"\x89PNG\r\n\x1a\n"
                or header[8:16] != b"\x00\x00\x00\x0dIHDR"
                or w <= 640 or not h or w*h > 16777216):
            raise InvalidSample("需要有效的高清 PNG IHDR")
        digest = hashlib.sha256(header)
        actual = 24
        while chunk := handle.read(min(65536, MAX_IMAGE + 1 - actual)):
            digest.update(chunk)
            actual += len(chunk)
        if actual != expected or actual > MAX_IMAGE:
            raise InvalidSample("样本已变化或超过大小限制")
    return digest.hexdigest()


@dataclass(frozen=True)
class LabelSnapshot:
    """Read interface for the shared label validator, backed by capped immutable bytes."""
    name: str
    data: bytes

    def read_text(self, *, encoding):
        return self.data.decode(encoding)


def snapshot_ids(path, snapshot):
    try:
        ids = validate_label(LabelSnapshot(path.name, snapshot), 16)
    except UnicodeDecodeError as exc:
        raise InvalidSample("复核文件编码无效") from exc
    if not ids and snapshot:
        raise ValueError(f"无效空白标注 {path.name}")
    if len(ids) > 300:
        raise InvalidSample("复核标注数量超过限制")
    return set(ids)

def current_label(data, sha, archive_known=False):
    """Return the newest immutable revision and its verified snapshot."""
    base = data / "yolo16" / "reviews" / (sha + ".txt")
    revisions = data / "yolo16" / "revisions" / sha
    revisions_present = revisions.exists() or revisions.is_symlink()
    if revisions_present and (not revisions.is_dir() or revisions.resolve() != revisions.absolute()):
        raise InvalidSample("历史版本目录不能重定向")
    try:
        base.lstat()
    except FileNotFoundError:
        if revisions_present or archive_known:
            raise InvalidSample("复核初版不存在或不可读取") from None
        return None
    original = read_snapshot(base, MAX_LABEL)
    snapshot_ids(base, original)
    versions = sorted(p for p in revisions.glob("*.txt")
                      if re.fullmatch(r"[0-9]{8}", p.stem) and int(p.stem) > 0)
    if not versions:
        return base, original
    last = versions[-1]
    return last, read_snapshot(last, MAX_LABEL)


def image_paths(base):
    if not base.exists() and not base.is_symlink():
        return
    if not base.is_dir() or base.resolve() != base.absolute():
        raise InvalidSample("采样目录不能重定向")
    for day in sorted(base.iterdir()):
        if (not re.fullmatch(r"[0-9]{8}", day.name) or not day.is_dir()
                or day.resolve() != day.absolute()):
            continue
        for image in sorted(day.glob("*.png")):
            if re.fullmatch(r"[a-zA-Z0-9_.-]+\.png", image.name):
                yield image


def captured_black(image):
    try:
        meta = json.loads(read_snapshot(image.with_suffix(".meta.json"), MAX_LABEL))
        return isinstance(meta, dict) and meta.get("black") is True
    except (OSError, ValueError):
        return False

def prepare(data, val_days, out=None, require_ready=False, skip_invalid=False):
    if not out:
        return _prepare(data, val_days, None, None, require_ready, skip_invalid)
    if out.exists() or out.is_symlink():
        raise FileExistsError(out)
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent, prefix=".efb-export-") as tmp:
        stage = Path(tmp) / "dataset"
        stats = _prepare(data, val_days, stage, out, require_ready, skip_invalid)
        if out.exists() or out.is_symlink():
            raise FileExistsError(out)
        stage.rename(out)
        return stats


def _prepare(data, val_days, out, final, require_ready, skip_invalid):
    names = classes()
    archive = data / "yolo16" / "originals"
    if not (data / "captures").is_dir() and not archive.is_dir():
        raise ValueError("请选择包含 captures 或 yolo16 归档的 data 根目录")
    counts = {"train": Counter(), "val": Counter()}
    stats = Counter()
    seen = {}
    origins = {}
    signatures = {}
    def check_group(key, split, group):
        if group.setdefault(key, split) != split:
            raise ValueError("同一采集会话或近似画面跨集合，请将相关日期放入同一集合")
    pending = set()
    represented = set()
    sources = [(p, False) for p in image_paths(data / "captures")]
    archived_sources = list(image_paths(archive))
    known_archives = {p.stem for p in archived_sources}
    sources.extend((p, True) for p in archived_sources)
    for image, archived in sources:
        day = image.parent.name
        if not re.fullmatch(r"[0-9]{8}", day):
            continue
        if not archived and captured_black(image):
            stats["excluded"] += 1
            continue
        try:
            sha = image_sha(image)
        except (InvalidSample, FileNotFoundError) as exc:
            if archived:
                raise ValueError("归档原图无法验证") from exc
            stats["excluded"] += 1
            continue
        if archived and image.stem != sha:
            raise ValueError("归档原图摘要不匹配")
        if archived and (day, sha) in represented:
            continue
        try:
            label = current_label(data, sha, sha in known_archives)
            if label is not None:
                path, snapshot = label
                ids = snapshot_ids(path, snapshot)
        except (OSError, ValueError, SystemExit) as exc:
            if not skip_invalid or require_ready:
                raise
            stats["quarantined"] += 1
            print(f"隔离 {sha}: {exc}", file=sys.stderr)
            continue
        if label is None:
            if not archived and sha not in seen:
                pending.add(sha)
            continue
        pending.discard(sha)
        represented.add((day, sha))
        split = "val" if day in val_days else "train"
        # Capture names include the process id. Never split an overnight burst.
        source = re.match(r"^[0-9]{15}_([0-9]+)_[0-9a-f]{16}", image.stem)
        if source:
            check_group(source[1], split, origins)
        signature = data / "yolo16/proposals-v1" / (sha + ".json")
        if signature.is_file():
            info = json.loads(read_snapshot(signature, MAX_LABEL))
            key = info.get("signature", "")
            if re.fullmatch("[0-9a-f]{16}", key) and key not in ("0"*16, "f"*16):
                check_group(key, split, signatures)
        if sha in seen:
            if seen[sha][0] != split:
                raise ValueError("重复图片跨集合，请将同源日期放入同一集合")
            stats["duplicates"] += 1
            continue
        counts[split].update(ids)
        stats[split] += 1
        if not ids:
            stats["negative"] += 1
        seen[sha] = split, image, path, hashlib.sha256(snapshot).hexdigest()
    if pending:
        stats["pending"] = len(pending)
    print(dict(stats))
    for i, name in enumerate(names):
        print(f"{i:2} {name:22} train={counts['train'][i]} val={counts['val'][i]}")
    if require_ready and any(len(c) < 16 for c in counts.values()):
        raise ValueError("训练或验证集仍有缺类")
    if out:
        if not stats["train"] or not stats["val"]:
            raise ValueError("导出需要不同日期的训练和验证样本")
        out.mkdir(parents=True, exist_ok=False)
        for sha, (split, image, label_path, label_sha) in seen.items():
            raw = read_snapshot(image, MAX_IMAGE)
            text = read_snapshot(label_path, MAX_LABEL)
            if (hashlib.sha256(raw).hexdigest() != sha
                    or hashlib.sha256(text).hexdigest() != label_sha):
                raise ValueError("采样或标注已改变，请重新导出")
            # An append-only revision may have appeared during export.
            selected = current_label(data, sha, sha in known_archives)
            if selected is None or selected[0] != label_path or selected[1] != text:
                raise ValueError("复核版本已变化，请重新导出")
            for folder, ext, content in [("images", ".png", raw), ("labels", ".txt", text)]:
                dest = out / folder / split
                dest.mkdir(parents=True, exist_ok=True)
                (dest / (sha + ext)).write_bytes(content)
        (out / "classes.txt").write_bytes((HERE / "classes.txt").read_bytes())
        root = json.dumps(final.resolve().as_posix(), ensure_ascii=False)
        (out / "data.yaml").write_text(f"path: {root}\n" + (HERE / "data.yaml").read_text(), encoding="utf8")
    return stats


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("data", type=Path)
    parser.add_argument("--val-day", action="append", default=[])
    parser.add_argument("--out", type=Path)
    parser.add_argument("--skip-invalid", action="store_true", help="隔离复核文件异常，严格验收仍会拒绝")
    parser.add_argument("--require-ready", action="store_true")
    args = parser.parse_args()
    try:
        prepare(args.data.resolve(), set(args.val_day), args.out, args.require_ready, args.skip_invalid)
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
