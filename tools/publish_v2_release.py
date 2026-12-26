"""Publish a tagged V2 release; never replace versioned assets."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from time import sleep
from urllib.parse import quote, urlsplit

from package_yolo import model_pins, recovery_key, verify_archive as verify_yolo_archive


VERSION = re.compile(r"(?:[2-9]|[1-9][0-9]+)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:\.[0-9]+|-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?")
MISSING = re.compile(r"\((?:(?:HTTP )?404|NoSuchKey|NotFound)\)")
READBACK_DELAYS = (0, 1, 2, 4, 8)
POINTER_ALREADY_CURRENT = object()


def version_key(version):
    if not VERSION.fullmatch(version):
        raise ValueError(f"Invalid V2 version: {version!r}")
    numbers, _, pre = version.partition("-")
    base = tuple(map(int, numbers.split(".")))
    ids = pre.split(".") if pre else []
    if any(p.isdigit() and len(p) > 1 and p.startswith("0") for p in ids):
        raise ValueError(f"Invalid numeric prerelease identifier: {version!r}")
    pre_key = tuple((0, int(p)) if p.isdigit() else (1, p) for p in ids)
    return base, not pre, pre_key


def is_preview(version):
    return "-" in version or version.count(".") == 3


def digest(path):
    with path.open("rb") as stream:
        result = sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(chunk)
        return result.hexdigest()


def previous_release_tags(current, releases, limit=3):
    candidates = []
    for release in releases:
        tag = release["tagName"]
        if not tag.startswith("v") or release["isDraft"]:
            continue
        version = tag[1:]
        if not VERSION.fullmatch(version) or (not is_preview(current) and release["isPrerelease"]):
            continue
        if version_key(version) < version_key(current):
            candidates.append(tag)
    candidates.sort(key=lambda tag: version_key(tag[1:]), reverse=True)
    return candidates[: max(0, int(limit))]


def previous_release_tag(current, releases):
    tags = previous_release_tags(current, releases, limit=1)
    return tags[0] if tags else ""



ARCHIVE_MANIFEST = "snapshot.json"
ARCHIVE_NOTES = "notes.md"


def release_identity(env):
    tag = env["GITHUB_REF_NAME"]
    if not tag.startswith("v") or not VERSION.fullmatch(tag[1:]):
        raise ValueError("Expected a v2+ release tag (major >= 2)")
    version_key(tag[1:])
    commit = env["GITHUB_SHA"]
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("Expected a full release commit SHA")
    return {"repository": env["GITHUB_REPOSITORY"], "tag": tag, "commit": commit}


def inventory(path):
    files = sorted(path.iterdir())
    if any(not f.is_file() or f.is_symlink() for f in files):
        raise RuntimeError("Release archive assets must contain only regular files")
    return {f.name: {"size": f.stat().st_size, "sha256": digest(f)} for f in files}


def archive_metadata(root, env, source_run_id, *, newly_sealed=False):
    if not re.fullmatch(r"[1-9][0-9]*", source_run_id):
        raise ValueError("Expected a GitHub Actions run ID")
    assets = root / "assets"
    notes = root / ARCHIVE_NOTES
    if not assets.is_dir() or assets.is_symlink() or notes.is_symlink():
        raise RuntimeError("Release archive has invalid assets or notes")
    if notes.exists() and not notes.is_file():
        raise RuntimeError("Release notes must be a regular file")
    identity = release_identity(env)
    version = identity["tag"][1:]
    artifacts = inventory(assets)
    portable = f"EfootballBot-{version}.exe"
    installers = [name for name in artifacts if name.endswith("-setup.exe")]
    if portable not in artifacts or len(installers) != 1:
        raise RuntimeError("Missing portable EXE or exactly one NSIS installer")
    for name, info in artifacts.items():
        if newly_sealed and " " in name:
            raise RuntimeError(f"Release asset name must not contain spaces: {name}")
        if (not re.fullmatch(r"[0-9A-Za-z ._-]+", name) or info["size"] <= 0
                or (name not in {portable, *installers, "yolo.zip"} and not re.fullmatch(
                    rf"patch-[0-9A-Za-z.-]+-to-{re.escape(version)}\.(?:bin|ebdp2)", name))):
            raise RuntimeError(f"Unexpected release asset: {name}")
    return {
        "schema": 1, **identity, "source_run_id": source_run_id,
        "assets": artifacts,
        "notes_sha256": digest(notes) if notes.exists() else None,
    }


def seal_archive(root, env):
    metadata = archive_metadata(root, env, env["GITHUB_RUN_ID"], newly_sealed=True)
    # Fail closed instead of changing an existing seal.
    with (root / ARCHIVE_MANIFEST).open("x", encoding="utf-8") as stream:
        stream.write(json.dumps(metadata, ensure_ascii=True, indent=2) + "\n")


def verify_archive(root, env, source_run_id):
    manifest = root / ARCHIVE_MANIFEST
    notes = root / ARCHIVE_NOTES
    expected = {"assets", ARCHIVE_MANIFEST}
    if notes.exists():
        expected.add(ARCHIVE_NOTES)
    if manifest.is_symlink() or {p.name for p in root.iterdir()} != expected:
        raise RuntimeError("Release archive has missing or unexpected entries")
    stored = json.loads(manifest.read_text(encoding="utf-8"))
    actual = archive_metadata(root, env, source_run_id)
    if stored != actual:
        raise RuntimeError("Release archive identity, file list or SHA-256 mismatch; nothing was published")
    return argparse.Namespace(assets=root / "assets", notes=notes if notes.exists() else None)

def invoke(*args, allow_missing=False):
    proc = subprocess.run(args, capture_output=True, text=True, encoding="utf-8",
                          errors="replace", check=False)
    if proc.returncode:
        if allow_missing and MISSING.search(proc.stderr):
            return None
        raise RuntimeError(f"{' '.join(args[:3])} exited {proc.returncode}: {proc.stderr.strip()}")
    return proc.stdout


class Publisher:
    def __init__(self, env, args, scratch, *, allow_downgrade=False):
        self.allow_downgrade = allow_downgrade
        self.repo = env["GITHUB_REPOSITORY"]
        self.github_token = env.get("GH_TOKEN", "")
        self.commit = env["GITHUB_SHA"]
        self.tag = env["GITHUB_REF_NAME"]
        self.version = self.tag.removeprefix("v")
        if self.tag != f"v{self.version}":
            raise ValueError("Expected a v2+ release tag")
        version_key(self.version)
        self.preview = is_preview(self.version)
        self.endpoint = env["R2_ENDPOINT"]
        self.bucket = env["R2_BUCKET"]
        self.public_base = env["R2_PUBLIC_BASE"].rstrip("/")
        if self.public_base and urlsplit(self.public_base).scheme != "https":
            raise ValueError("R2 public verification requires HTTPS")
        if (not self.bucket or not self.endpoint or not self.public_base
                or not env.get("AWS_ACCESS_KEY_ID") or not env.get("AWS_SECRET_ACCESS_KEY")):
            raise RuntimeError("Missing R2 publishing configuration")
        self.scratch = scratch
        self.notes = args.notes
        self.exe = args.assets / f"EfootballBot-{self.version}.exe"
        self.assets = sorted(p for p in args.assets.iterdir() if p.is_file())
        if self.exe not in self.assets or not any(p.name.endswith("-setup.exe") for p in self.assets):
            raise RuntimeError("Missing portable EXE or NSIS installer")
        self.model = next((p for p in self.assets if p.name == "yolo.zip"), None)
        if self.model is not None:
            self.model_pins, self.model_tag = model_pins()
            verify_yolo_archive(self.model, self.model_pins)
            if (not self.model_tag.startswith("v")
                    or version_key(self.model_tag[1:]) > version_key(self.version)
                    or (not self.preview and is_preview(self.model_tag[1:]))):
                raise RuntimeError("Invalid YOLO recovery tag for this release channel")
            if self.model_tag != self.tag:
                # The sealed snapshot still carries a validated recovery archive,
                # but unchanged models are not new GitHub release assets.
                self.assets.remove(self.model)
        self.artifacts = {p.name: (p.stat().st_size, digest(p)) for p in self.assets}
        self.manifest = {
            "version": self.version,
            "file": f"v2/{self.exe.name}",
            "sha256": self.artifacts[self.exe.name][1],
            "size": self.artifacts[self.exe.name][0],
        }
        if self.notes and self.notes.is_file():
            notes_text = self.notes.read_text(encoding="utf-8-sig").strip()
            if notes_text:
                self.manifest["notes"] = notes_text[:4000]

    def gh(self, *args, allow_missing=False):
        return invoke("gh", *args, allow_missing=allow_missing)

    def fetch_public(self, key, destination, timeout):
        # Read the same ordinary public HTTPS endpoint as clients do; neither an
        # authenticated R2 head nor upload success proves what users receive.
        subprocess.run(
            ["curl", "--fail", "--silent", "--show-error", "--proto", "=https",
             "--max-time", str(timeout), "--retry", "2",
             "--header", "Cache-Control: no-cache", "--output", str(destination),
             f"{self.public_base}/{key}"],
            check=True, timeout=3 * timeout + 15,
        )

    def aws(self, op, key, *args, allow_missing=False):
        raw = invoke("aws", "s3api", op, "--bucket", self.bucket, "--key", key,
                     "--endpoint-url", self.endpoint, "--region", "auto", "--output", "json",
                     *args, allow_missing=allow_missing)
        return None if raw is None else json.loads(raw or "{}")

    def verify_tag(self):
        target = json.loads(self.gh("api", f"repos/{self.repo}/commits/{self.tag}"))
        if target["sha"] != self.commit:
            raise RuntimeError(f"Tag {self.tag} no longer points at this workflow commit")

    def get_release(self):
        # Tag endpoint can omit draft releases. The authenticated release list includes them.
        raw = self.gh("api", "--paginate", "--slurp", f"repos/{self.repo}/releases?per_page=100")
        matches = [r for page in json.loads(raw) for r in page if r["tag_name"] == self.tag]
        if len(matches) > 1:
            raise RuntimeError(f"Multiple releases for {self.tag}")
        return matches[0] if matches else None

    def wait_release(self, read, ready, message):
        # Reads can trail draft creation, asset uploads, and visibility changes.
        # Do not reissue a create (or upload) just because the read was stale.
        for delay in READBACK_DELAYS:
            if delay:
                sleep(delay)
            release = read()
            if release is not None:
                if release["tag_name"] != self.tag or bool(release["prerelease"]) != self.preview:
                    raise RuntimeError("GitHub release channel does not match the tag")
                if ready(release):
                    return release
        raise RuntimeError(message)

    def get_release_by_id(self, release_id):
        raw = self.gh("api", f"repos/{self.repo}/releases/{release_id}", allow_missing=True)
        return json.loads(raw) if raw is not None else None

    def get_public_release(self):
        raw = self.gh("api", f"repos/{self.repo}/releases/tags/{self.tag}", allow_missing=True)
        return json.loads(raw) if raw is not None else None

    @staticmethod
    def release_id(release):
        value = release.get("id")
        if type(value) is not int or value <= 0:
            raise RuntimeError("Invalid GitHub release ID")
        return value

    def upload_draft_asset(self, release, asset):
        # Drafts can be visible by ID while tag-based CLI uploads find nothing.
        release_id = self.release_id(release)
        base = f"https://uploads.github.com/repos/{self.repo}/releases/{release_id}/assets"
        if not release["draft"] or release.get("upload_url") != base + "{?name,label}":
            raise RuntimeError("Unexpected GitHub draft upload endpoint")
        if not re.fullmatch(r"[!-~]+", self.github_token):
            raise RuntimeError("Missing or invalid GitHub bearer token")
        result = subprocess.run(
            ["curl", "-q", "--fail-with-body", "--silent", "--show-error", "--proto", "=https",
             "--max-time", "180", "--header", "@-", "--header", "Accept: application/vnd.github+json",
             "--header", "Content-Type: application/octet-stream",
             "--data-binary", f"@{asset}", base + "?name=" + quote(asset.name, safe="")],
            input=f"Authorization: Bearer {self.github_token}\n",
            text=True, encoding="utf-8", capture_output=True, timeout=195, check=False,
        )
        if result.returncode:
            # An ambiguous server response can follow a successful upload. Do
            # not retry the write or overwrite an existing asset in this run.
            raise RuntimeError(f"GitHub draft asset upload failed: {asset.name}, curl exit {result.returncode}")
        uploaded = json.loads(result.stdout)
        if uploaded.get("name") != asset.name:
            raise RuntimeError("GitHub returned a different release asset")
        self.verify_github_assets({"assets": [uploaded]}, allow_missing=True)

    def stage_github(self):
        current = self.get_release()
        if current is None:
            options = ["--notes-file", self.notes] if self.notes else ["--generate-notes"]
            self.gh("release", "create", self.tag, "--verify-tag", "--draft", "--repo", self.repo,
                    *(["--prerelease"] if self.preview else []), *options)
            current = self.wait_release(self.get_release, lambda _: True,
                                        "GitHub draft not visible after creation; resume this run")
        if current["tag_name"] != self.tag or bool(current["prerelease"]) != self.preview:
            raise RuntimeError("GitHub release channel does not match the tag")
        release_id = self.release_id(current)
        existing = self.verify_github_assets(current, allow_missing=current["draft"])
        for asset in self.assets:
            if asset.name not in existing:
                # No --clobber: an existing release asset is never replaced.
                self.upload_draft_asset(current, asset)
        current = self.wait_release(
            lambda: self.get_release_by_id(release_id),
            lambda release: len(release["assets"]) >= len(self.artifacts),
            "GitHub release assets not visible after upload; resume this run",
        )
        self.verify_github_assets(current)
        return current

    def verify_github_assets(self, release, allow_missing=False, verify_bytes=False):
        existing = {a["name"]: a for a in release["assets"]}
        if set(existing) - self.artifacts.keys():
            raise RuntimeError("GitHub release contains unexpected assets")
        for name, (size, checksum) in self.artifacts.items():
            a = existing.get(name)
            if a is None and allow_missing:
                continue
            if not a or a["state"] != "uploaded" or a["size"] != size or a.get("digest") != f"sha256:{checksum}":
                raise RuntimeError(f"GitHub asset missing or hash mismatch: {name}; refusing to overwrite")
            if verify_bytes:
                target = self.scratch / "github-download"
                self.download_github_asset(name, target)
                if target.stat().st_size != size or digest(target) != checksum:
                    raise RuntimeError(f"GitHub download bytes mismatch: {name}")
        return existing

    def download_github_asset(self, name, target, *, tag=None):
        url = f"https://github.com/{self.repo}/releases/download/{quote(tag or self.tag)}/{quote(name)}"
        subprocess.run(
            ["curl", "--fail", "--silent", "--show-error", "--location",
             "--proto", "=https", "--proto-redir", "=https", "--retry", "2",
             "--max-time", "120", "--output", str(target), url],
            check=True, timeout=390,
        )

    def stage_object(self, asset, key):
        size, checksum = self.artifacts[asset.name]
        meta = self.aws("head-object", key, allow_missing=True)
        if meta is None:
            self.aws("put-object", key, "--body", str(asset), "--if-none-match", "*",
                     "--metadata", f"sha256={checksum}", "--content-type", "application/octet-stream",
                     "--cache-control", "public, max-age=31536000, immutable")
        elif (meta["ContentLength"] != size
              or (meta.get("Metadata", {}).get("sha256") or checksum) != checksum):
            raise RuntimeError(f"R2 {key} already exists with different contents; bump the version")
        # Check the served bytes, not just the uploaded object's metadata.
        tmp = self.scratch / "download"
        self.fetch_public(key, tmp, 60)
        if tmp.stat().st_size != size or digest(tmp) != checksum:
            raise RuntimeError(f"R2 public asset mismatch: {key}; refusing to advance channel")

    def verify_model_anchor(self):
        if self.model is None or self.model_tag == self.tag:
            return
        raw = self.gh("api", f"repos/{self.repo}/releases/tags/{quote(self.model_tag)}")
        release = json.loads(raw)
        assets = [a for a in release["assets"] if a.get("name") == "yolo.zip"]
        if release.get("tag_name") != self.model_tag or release.get("draft") or len(assets) != 1:
            raise RuntimeError("YOLO recovery release is not public or its archive is missing")
        asset = assets[0]
        if asset.get("state") != "uploaded" or not re.fullmatch(r"sha256:[0-9a-f]{64}", asset.get("digest") or ""):
            raise RuntimeError("YOLO recovery release archive metadata is invalid")
        target = self.scratch / "yolo-anchor"
        self.download_github_asset("yolo.zip", target, tag=self.model_tag)
        if target.stat().st_size != asset["size"] or f"sha256:{digest(target)}" != asset["digest"]:
            raise RuntimeError("YOLO recovery release download bytes mismatch")
        verify_yolo_archive(target, self.model_pins)

    def stage_model_object(self):
        if self.model is None:
            return
        key = recovery_key(self.model_pins)
        meta = self.aws("head-object", key, allow_missing=True)
        if meta is None:
            self.aws("put-object", key, "--body", str(self.model), "--if-none-match", "*",
                     "--metadata", f"sha256={digest(self.model)}", "--content-type", "application/octet-stream",
                     "--cache-control", "public, max-age=31536000, immutable")
        # Existing immutable objects are reused, never overwritten. Verify both
        # actual members rather than assuming identical ZIP compression bytes.
        target = self.scratch / "yolo-public"
        self.fetch_public(key, target, 60)
        verify_yolo_archive(target, self.model_pins)
        print(f"Verified shared YOLO recovery resource {key}", flush=True)

    def plan_pointer(self, pointer, allow_newer=False):
        file = self.scratch / "old-manifest.json"
        meta = self.aws("get-object", pointer, str(file), allow_missing=True)
        if meta is None:
            return ("--if-none-match", "*")
        old = json.loads(file.read_text(encoding="utf-8-sig"))
        new_key, old_key = version_key(self.version), version_key(old["version"])
        if old_key > new_key:
            if self.allow_downgrade:
                print(f"Downgrading {pointer} from {old['version']} to {self.version} (--allow-downgrade)", flush=True)
                return ("--if-match", meta["ETag"])
            if allow_newer:
                print(f"Keeping newer preview {old['version']} on {pointer}", flush=True)
                return None
            raise RuntimeError(f"Refusing to downgrade {pointer} from {old['version']} to {self.version}")
        if old_key == new_key:
            if old != self.manifest:
                raise RuntimeError(f"{pointer} already advertises a different package for {self.tag}")
            return POINTER_ALREADY_CURRENT
        return ("--if-match", meta["ETag"])

    def run(self):
        self.verify_tag()
        self.verify_model_anchor()
        channels = {"v2/latest-pre.json": not self.preview}
        if not self.preview:
            channels = {"v2/latest.json": False, **channels}
        pointers = {key: params for key, allow in channels.items()
                    if (params := self.plan_pointer(key, allow)) is not None}
        # Writing a private draft is our GitHub write-permission check. Never move
        # an updater pointer if that fails, or while GitHub is still only a draft.
        release = self.stage_github()
        self.stage_object(self.exe, self.manifest["file"])
        self.stage_model_object()
        for asset in self.assets:
            if re.fullmatch(r"patch-[0-9A-Za-z.-]+\.(?:bin|ebdp2)", asset.name):
                self.stage_object(asset, f"v2/patches/{asset.name}")
        self.verify_tag()
        if release["draft"]:
            self.gh("api", "--method", "PATCH", f"repos/{self.repo}/releases/{self.release_id(release)}",
                    "-F", "draft=false", "-f", "make_latest=false" if self.preview else "make_latest=true")
        public = self.wait_release(
            self.get_public_release, lambda candidate: not candidate["draft"],
            "GitHub release is not visible on the expected channel",
        )
        if public["id"] != release["id"]:
            raise RuntimeError("GitHub public release ID does not match the staged release")
        self.verify_github_assets(public, False, True)
        data = self.scratch / "new-manifest.json"
        data.write_text(json.dumps(self.manifest, ensure_ascii=False, separators=(",", ":")), encoding="utf-8")
        # Each compare-and-swap prevents overwriting an externally advanced feed.
        # If a transient pointer write fails, GitHub and immutable files remain
        # usable; an identical rerun safely finishes the missing pointer(s).
        for key, params in pointers.items():
            if params is not POINTER_ALREADY_CURRENT:
                self.aws("put-object", key, "--body", str(data), *params,
                         "--content-type", "application/json; charset=utf-8", "--cache-control", "no-cache")
            # A retry after a partial publish still verifies the public copy of
            # every matching channel, without rewriting any pointer.
            public_pointer = self.scratch / "public-manifest.json"
            self.fetch_public(key, public_pointer, 30)
            if json.loads(public_pointer.read_text(encoding="utf-8-sig")) != self.manifest:
                raise RuntimeError(f"R2 public pointer verification failed: {key}")
        print(f"Verified GitHub Release and R2 for {self.tag}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--seal", action="store_true", help="Record immutable asset names and SHA-256 before upload")
    parser.add_argument("--source-run-id", help="Verify the original Actions run (defaults to current run)")
    parser.add_argument("--allow-downgrade", action="store_true", help="Explicitly allow downgrading R2 channel manifests")
    args = parser.parse_args()
    if args.seal:
        if args.source_run_id:
            parser.error("--source-run-id is only for publication")
        seal_archive(args.archive, os.environ)
        return
    source_run_id = args.source_run_id or os.environ["GITHUB_RUN_ID"]
    assets = verify_archive(args.archive, os.environ, source_run_id)
    if not (assets.assets / "yolo.zip").is_file():
        raise RuntimeError("Sealed release is missing its verified YOLO recovery archive")
    with tempfile.TemporaryDirectory(prefix="v2-release-") as target:
        Publisher(os.environ, assets, Path(target), allow_downgrade=args.allow_downgrade).run()


if __name__ == "__main__":
    main()
