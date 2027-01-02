import json
import hashlib
import zipfile
from pathlib import Path
import shutil
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from package_yolo import model_pins, package, recovery_key, verify_archive as verify_yolo_archive
from publish_v2_release import Publisher, archive_metadata, is_preview, previous_release_tag, previous_release_tags, release_identity, seal_archive, verify_archive, version_key


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        td = tempfile.TemporaryDirectory()
        self.addCleanup(td.cleanup)
        here = Path(td.name)
        assets = here / "assets"
        assets.mkdir()
        (assets / "EfootballBot-2.0.3.exe").write_bytes(b"portable")
        (assets / "EfootballBot_2.0.3-setup.exe").write_bytes(b"installer")
        self.p = Publisher({
            "GITHUB_REPOSITORY": "demo/project", "GITHUB_SHA": "abcdef",
            "GITHUB_REF_NAME": "v2.0.3", "R2_ENDPOINT": "https://example.org",
            "R2_BUCKET": "releases", "R2_PUBLIC_BASE": "https://example.org",
            "AWS_ACCESS_KEY_ID": "test", "AWS_SECRET_ACCESS_KEY": "test", "GH_TOKEN": "jwt.opaque-="
        }, SimpleNamespace(assets=assets, notes=None), here)

    def with_model(self, anchor="v2.0.2"):
        here = self.p.exe.parent
        model = here / "yolo.zip"
        pair = {"yolo26n.onnx": b"model", "classes.txt": b"0"}
        pins = {name: hashlib.sha256(data).hexdigest() for name, data in pair.items()}
        with zipfile.ZipFile(model, "w") as archive:
            for name, data in pair.items():
                archive.writestr(name, data)
        env = {
            "GITHUB_REPOSITORY": "demo/project", "GITHUB_SHA": "abcdef",
            "GITHUB_REF_NAME": "v2.0.3", "R2_ENDPOINT": "https://example.org",
            "R2_BUCKET": "releases", "R2_PUBLIC_BASE": "https://example.org",
            "AWS_ACCESS_KEY_ID": "test", "AWS_SECRET_ACCESS_KEY": "test", "GH_TOKEN": "jwt.opaque-="
        }
        with patch("publish_v2_release.model_pins", return_value=(pins, anchor)):
            p = Publisher(env, SimpleNamespace(assets=here, notes=None), self.p.scratch)
        return p, pair, pins

    def test_repo_model_archive_matches_both_pins(self):
        target = self.p.scratch / "official-model.zip"
        package(target)
        pins, tag = model_pins()
        verify_yolo_archive(target, pins)
        self.assertTrue(tag.startswith("v"))
        version_key(tag[1:])

    def test_unchanged_model_omits_current_release_asset_and_validates_anchor(self):
        p, pair, pins = self.with_model()
        self.assertNotIn("yolo.zip", p.artifacts)
        self.assertTrue(p.model.is_file())
        sha = hashlib.sha256(p.model.read_bytes()).hexdigest()
        anchor = {"tag_name": "v2.0.2", "draft": False, "assets": [
            {"name": "yolo.zip", "state": "uploaded", "size": p.model.stat().st_size,
             "digest": f"sha256:{sha}"}]}
        with patch.object(p, "gh", return_value=json.dumps(anchor)), \
             patch.object(p, "download_github_asset", side_effect=lambda name, path, **kw: shutil.copyfile(p.model, path)) as dl:
            p.verify_model_anchor()
            self.assertEqual(dl.call_args.kwargs, {"tag": "v2.0.2"})

    def test_new_model_first_release_contains_archive(self):
        p, _, _ = self.with_model("v2.0.3")
        self.assertIn("yolo.zip", p.artifacts)
        with patch.object(p, "gh") as gh:
            p.verify_model_anchor()
            gh.assert_not_called()

    def test_future_or_preview_anchor_rejected_for_stable_release(self):
        for anchor in ["v2.0.4", "v2.0.2-alpha.1", "garbage"]:
            with self.subTest(anchor=anchor), self.assertRaises((RuntimeError, ValueError)):
                self.with_model(anchor)

    def test_wrong_anchor_model_fails_before_any_publish_write(self):
        p, pair, _ = self.with_model()
        wrong = p.scratch / "wrong-model"
        with zipfile.ZipFile(wrong, "w") as archive:
            for name, data in {**pair, "classes.txt": b"1"}.items():
                archive.writestr(name, data)
        sha = hashlib.sha256(wrong.read_bytes()).hexdigest()
        anchor = {"tag_name": "v2.0.2", "draft": False, "assets": [
            {"name": "yolo.zip", "state": "uploaded", "size": wrong.stat().st_size,
             "digest": f"sha256:{sha}"}]}
        with patch.object(p, "verify_tag"), patch.object(p, "gh", return_value=json.dumps(anchor)), \
             patch.object(p, "download_github_asset", side_effect=lambda name, path, **kw: shutil.copyfile(wrong, path)), \
             patch.object(p, "stage_github") as draft, patch.object(p, "aws") as writes:
            with self.assertRaisesRegex(ValueError, "Model integrity"):
                p.run()
            draft.assert_not_called()
            writes.assert_not_called()

    def test_shared_model_existing_object_verifies_pair_without_upload(self):
        p, pair, pins = self.with_model()
        differently_compressed = p.scratch / "other-zip"
        with zipfile.ZipFile(differently_compressed, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for name, data in pair.items():
                archive.writestr(name, data)
        self.assertNotEqual(p.model.read_bytes(), differently_compressed.read_bytes())
        with patch.object(p, "aws", return_value={"ContentLength": differently_compressed.stat().st_size}) as aws, \
             patch.object(p, "fetch_public", side_effect=lambda key, path, timeout: shutil.copyfile(differently_compressed, path)):
            p.stage_model_object()
            aws.assert_called_once_with("head-object", recovery_key(pins), allow_missing=True)

    def test_shared_model_first_use_uploads_conditionally_and_bad_existing_never_overwrites(self):
        p, _, pins = self.with_model()
        with patch.object(p, "aws", side_effect=[None, {}]) as aws, \
             patch.object(p, "fetch_public", side_effect=lambda key, path, timeout: shutil.copyfile(p.model, path)):
            p.stage_model_object()
            self.assertEqual(aws.call_args_list[1].args[:2], ("put-object", recovery_key(pins)))
            self.assertIn("--if-none-match", aws.call_args_list[1].args)
        with patch.object(p, "aws", return_value={}) as aws, \
             patch.object(p, "fetch_public", side_effect=lambda key, path, timeout: path.write_bytes(b"bad")):
            with self.assertRaises(zipfile.BadZipFile):
                p.stage_model_object()
            aws.assert_called_once()

    def test_archive_duplicate_or_extra_members_rejected(self):
        p, pair, pins = self.with_model()
        with zipfile.ZipFile(p.model, "a") as archive:
            archive.writestr("unexpected", b"fake")
        with self.assertRaisesRegex(ValueError, "member list"):
            verify_yolo_archive(p.model, pins)

    def test_previews_are_ordered_numerically(self):
        self.assertLess(version_key("2.0.3-alpha.9"), version_key("2.0.3-alpha.10"))
        self.assertLess(version_key("2.0.3-alpha.10"), version_key("2.0.3"))
        self.assertTrue(is_preview("2.0.3.1"))
        self.assertFalse(is_preview("2.0.3"))

    def test_delta_base_is_older_and_compatible_with_channel(self):
        releases = [
            dict(tagName=tag, isDraft=False, isPrerelease="-" in tag)
            for tag in ("v2.0.5", "v2.0.4-alpha.10", "v2.0.3", "v2.0.4-alpha.9")
        ]
        self.assertEqual(previous_release_tag("2.0.4", releases), "v2.0.3")
        self.assertEqual(previous_release_tag("2.0.4-alpha.10", releases), "v2.0.4-alpha.9")

    def test_public_github_download_rejects_bytes_that_disagree_with_metadata(self):
        p = self.p
        assets = [
            dict(name=name, state="uploaded", size=size, digest=f"sha256:{checksum}")
            for name, (size, checksum) in p.artifacts.items()
        ]
        with patch.object(p, "download_github_asset", side_effect=lambda _, target: target.write_bytes(b"mismatch")):
            with self.assertRaisesRegex(RuntimeError, "download bytes mismatch"):
                p.verify_github_assets({"assets": assets}, verify_bytes=True)

    def test_permission_failure_prevents_r2_changes(self):
        p = self.p
        with patch.object(p, "verify_tag"), patch.object(p, "plan_pointer", return_value=("--if-none-match", "*")), \
             patch.object(p, "stage_github", side_effect=RuntimeError("403")), \
             patch.object(p, "stage_object") as stage, patch.object(p, "aws") as writes:
            with self.assertRaisesRegex(RuntimeError, "403"):
                p.run()
            stage.assert_not_called()
            writes.assert_not_called()

    def test_github_publication_failure_preserves_pointers_after_staging(self):
        p = self.p
        with patch.object(p, "verify_tag"), patch.object(p, "plan_pointer", return_value=("--if-none-match", "*")), \
             patch.object(p, "stage_github", return_value={"draft": True, "id": 17}), \
             patch.object(p, "stage_object") as stage, patch.object(p, "aws") as writes, \
             patch.object(p, "gh", side_effect=RuntimeError("403")):
            with self.assertRaisesRegex(RuntimeError, "403"):
                p.run()
            stage.assert_called_once()
            writes.assert_not_called()

    def test_publication_order_and_conditional_pointer_update(self):
        p = self.p
        calls = []

        def github(*args, **kwargs):
            calls.append(args[:2])
            return json.dumps({"draft": False, "prerelease": False, "tag_name": p.tag, "id": 17})

        with patch.object(p, "verify_tag"), patch.object(p, "plan_pointer", return_value=("--if-match", '"old"')), \
             patch.object(p, "stage_github", return_value={"draft": True, "id": 17}), \
             patch.object(p, "stage_object", side_effect=lambda *args: calls.append("stage")), \
             patch.object(p, "aws", side_effect=lambda *args: calls.append(args)), \
             patch.object(p, "gh", side_effect=github), \
             patch.object(p, "verify_github_assets", side_effect=lambda *args: calls.append("verify")), \
             patch.object(p, "fetch_public", side_effect=lambda key, path, timeout: path.write_text(json.dumps(p.manifest))):
            p.run()
        self.assertEqual(calls[:4], ["stage", ("api", "--method"), ("api", "repos/demo/project/releases/tags/v2.0.3"), "verify"])
        self.assertEqual([entry[:2] for entry in calls[4:]],
                         [("put-object", "v2/latest.json"), ("put-object", "v2/latest-pre.json")])
        self.assertTrue(all("--if-match" in entry for entry in calls[4:]))

    def test_immutable_existing_asset_cannot_be_overwritten(self):
        with patch.object(self.p, "aws", return_value={"ContentLength": 999}) as aws:
            with self.assertRaisesRegex(RuntimeError, "bump the version"):
                self.p.stage_object(self.p.exe, self.p.manifest["file"])
            aws.assert_called_once()

    def test_keep_newer_preview_and_refuse_stable_downgrade(self):
        def read_old(action, key, file, **kwargs):
            Path(file).write_text('{"version":"2.0.4-alpha.1"}')
            return {"ETag": '"old"'}

        with patch.object(self.p, "aws", side_effect=read_old):
            self.assertIsNone(self.p.plan_pointer("v2/latest-pre.json", allow_newer=True))
            with self.assertRaisesRegex(RuntimeError, "downgrade"):
                self.p.plan_pointer("v2/latest.json")


    def github_snapshot(self, assets=(), *, draft=True):
        return {
            "id": 17, "tag_name": self.p.tag, "draft": draft, "prerelease": False,
            "assets": [
                {"name": name, "state": "uploaded", "size": self.p.artifacts[name][0],
                 "digest": f"sha256:{self.p.artifacts[name][1]}"}
                for name in assets
            ],
        }

    def test_stale_draft_lists_wait_once_create_then_read_assets_by_id(self):
        p = self.p
        expected = self.github_snapshot(p.artifacts)
        empty = self.github_snapshot()
        with patch.object(p, "get_release", side_effect=[None, None, empty]), \
             patch.object(p, "get_release_by_id", side_effect=[empty, expected]) as by_id, \
             patch.object(p, "gh") as gh, patch.object(p, "upload_draft_asset") as upload, \
             patch("publish_v2_release.sleep"):
            self.assertEqual(p.stage_github(), expected)
        calls = [c.args[:2] for c in gh.call_args_list]
        self.assertEqual(calls.count(("release", "create")), 1)
        self.assertEqual([call.args for call in upload.call_args_list], [(empty, asset) for asset in p.assets])
        self.assertTrue(all(c.args==(17,) for c in by_id.call_args_list))

    def test_draft_upload_uses_pinned_id_without_putting_token_in_arguments(self):
        p = self.p
        draft = self.github_snapshot()
        url = "https://uploads.github.com/repos/demo/project/releases/17/assets"
        draft["upload_url"] = url + "{?name,label}"
        asset = p.assets[0]
        response = self.github_snapshot([asset.name])["assets"][0]
        with patch("publish_v2_release.subprocess.run", return_value=SimpleNamespace(
                returncode=0, stdout=json.dumps(response))) as run:
            p.upload_draft_asset(draft, asset)
            args = run.call_args.args[0]
            self.assertEqual(args[-1], url + "?name=" + asset.name)
            self.assertNotIn(p.github_token, " ".join(args))
            self.assertEqual(run.call_args.kwargs["input"], "Authorization: Bearer jwt.opaque-=\n")
        for invalid in (url.replace("uploads.github.com", "example.org"), url.replace("/17/", "/18/")):
            with patch("publish_v2_release.subprocess.run") as run:
                draft["upload_url"] = invalid + "{?name,label}"
                with self.assertRaisesRegex(RuntimeError, "Unexpected GitHub draft upload endpoint"):
                    p.upload_draft_asset(draft, asset)
                run.assert_not_called()

    def test_missing_draft_readback_fails_without_second_creation(self):
        p = self.p
        with patch.object(p, "get_release", return_value=None), \
             patch.object(p, "gh") as gh, patch("publish_v2_release.sleep"):
            with self.assertRaisesRegex(RuntimeError, "draft not visible"):
                p.stage_github()
        gh.assert_called_once_with("release", "create", p.tag, "--verify-tag",
                                   "--draft", "--repo", p.repo, "--generate-notes")

    def test_public_tag_endpoint_can_lag_after_promotion(self):
        p = self.p
        draft = self.github_snapshot(p.artifacts)
        public = self.github_snapshot(p.artifacts, draft=False)
        with patch.object(p, "verify_tag"), patch.object(p, "plan_pointer", return_value=None), \
             patch.object(p, "stage_object"), patch.object(p, "stage_github", return_value=draft), \
             patch.object(p, "download_github_asset", side_effect=lambda name, target: shutil.copyfile(p.exe.parent / name, target)), \
             patch.object(p, "get_public_release", side_effect=[None, draft, public]) as readback, \
             patch.object(p, "gh") as gh, patch("publish_v2_release.sleep"):
            p.run()
        self.assertEqual(readback.call_count, 3)
        gh.assert_called_once_with("api", "--method", "PATCH", "repos/demo/project/releases/17",
                                   "-F", "draft=false", "-f", "make_latest=true")

    def test_public_release_id_mismatch_keeps_updater_pointers_unchanged(self):
        p = self.p
        staged = self.github_snapshot(p.artifacts, draft=False)
        other = {**staged, "id": 18}
        with patch.object(p, "verify_tag"), patch.object(p, "plan_pointer", return_value=("test",)), \
             patch.object(p, "stage_object"), patch.object(p, "stage_github", return_value=staged), \
             patch.object(p, "get_public_release", return_value=other), patch.object(p, "aws") as aws:
            with self.assertRaisesRegex(RuntimeError, "ID does not match"):
                p.run()
        aws.assert_not_called()

    def test_public_object_is_verified_against_content_not_just_metadata(self):
        p = self.p
        with patch.object(p, "aws", return_value={"ContentLength": 8}), \
             patch.object(p, "fetch_public", side_effect=lambda key, path, timeout: path.write_bytes(b"TAMPERED")):
            with self.assertRaisesRegex(RuntimeError, "public asset mismatch"):
                p.stage_object(p.exe, p.manifest["file"])

    def test_public_verification_uses_normal_https_and_checks_http_errors(self):
        with patch("publish_v2_release.subprocess.run") as run:
            self.p.fetch_public("v2/latest.json", self.p.scratch / "pointer", 30)
        args = run.call_args.args[0]
        self.assertEqual(args[0], "curl")
        self.assertIn("--fail", args)
        self.assertIn("=https", args)
        self.assertEqual(args[-1], "https://example.org/v2/latest.json")
        self.assertTrue(run.call_args.kwargs["check"])


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        td = tempfile.TemporaryDirectory()
        self.addCleanup(td.cleanup)
        self.root = Path(td.name)
        self.archive = self.root / "original"
        self.env = {
            "GITHUB_REPOSITORY": "demo/project", "GITHUB_SHA": "a" * 40,
            "GITHUB_REF_NAME": "v2.0.3", "GITHUB_RUN_ID": "4250",
            "R2_ENDPOINT": "https://example.org", "R2_BUCKET": "releases",
            "R2_PUBLIC_BASE": "https://example.org",
            "AWS_ACCESS_KEY_ID": "fake", "AWS_SECRET_ACCESS_KEY": "fake",
        }
        assets = self.archive / "assets"
        assets.mkdir(parents=True)
        (assets / "EfootballBot-2.0.3.exe").write_bytes(b"original portable")
        (assets / "EfootballBot-2.0.3-x64-setup.exe").write_bytes(b"original setup")
        (assets / "patch-2.0.2-to-2.0.3.bin").write_bytes(b"original patch")
        (self.archive / "notes.md").write_text("original notes", encoding="utf-8")
        seal_archive(self.archive, self.env)

    def test_other_run_can_recover_exact_original_assets(self):
        downloaded = self.root / "downloaded"
        shutil.copytree(self.archive, downloaded)
        recovery = {**self.env, "GITHUB_RUN_ID": "4550"}
        args = verify_archive(downloaded, recovery, "4250")
        self.assertEqual(args.notes.read_text(encoding="utf-8"), "original notes")
        self.assertEqual((args.assets / "patch-2.0.2-to-2.0.3.bin").read_bytes(), b"original patch")
        with self.assertRaisesRegex(RuntimeError, "SHA-256 mismatch"):
            verify_archive(downloaded, recovery, "4550")

    def test_wrong_tag_commit_and_repository_fail(self):
        for key, val in (("GITHUB_REF_NAME", "v2.0.4"), ("GITHUB_SHA", "b" * 40),
                         ("GITHUB_REPOSITORY", "different/project")):
            with self.subTest(key=key), self.assertRaises(RuntimeError):
                verify_archive(self.archive, {**self.env, key: val}, "4250")

    def test_tampering_and_missing_archive_fail_before_publisher(self):
        assets = self.archive / "assets"
        portable = assets / "EfootballBot-2.0.3.exe"
        portable.write_bytes(b"ORIGINAL PORTABLE")  # Same length.
        with self.assertRaisesRegex(RuntimeError, "SHA-256 mismatch"):
            verify_archive(self.archive, self.env, "4250")
        portable.write_bytes(b"original portable")
        (self.archive / "notes.md").unlink()
        with self.assertRaisesRegex(RuntimeError, "SHA-256 mismatch"):
            verify_archive(self.archive, self.env, "4250")
        with self.assertRaisesRegex(RuntimeError, "missing or unexpected"):
            (self.archive / "snapshot.json").unlink()
            verify_archive(self.archive, self.env, "4250")

    def test_new_seal_refuses_the_installer_name_github_would_rewrite(self):
        assets = self.archive / "assets"
        (assets / "EfootballBot-2.0.3-x64-setup.exe").rename(assets / "Efootball Bot_2.0.3-setup.exe")
        with self.assertRaisesRegex(RuntimeError, "must not contain spaces"):
            seal_archive(self.archive, self.env)

    def test_archive_seal_cannot_be_replaced(self):
        with self.assertRaises(FileExistsError):
            seal_archive(self.archive, self.env)

    def test_resume_after_one_pointer_advanced_does_not_rewrite_it(self):
        args = verify_archive(self.archive, self.env, "4250")
        p = Publisher(self.env, args, self.root)
        state = {}
        writes = []
        first_fail = True
        public_reads = []

        def fake_aws(action, key, *args, **kwargs):
            nonlocal first_fail
            if action == "get-object":
                if key not in state:
                    return None
                Path(args[0]).write_text(json.dumps(state[key]))
                return {"ETag": '"present"'}
            if key == "v2/latest-pre.json" and first_fail:
                first_fail = False
                raise RuntimeError("network failure")
            self.assertEqual(args[0], "--body")
            self.assertIn("--if-none-match", args)
            state[key] = json.loads(Path(args[1]).read_text())
            writes.append(key)
            return {}

        def fetch_public(key, dest, timeout):
            public_reads.append(key)
            dest.write_text(json.dumps(p.manifest))

        with patch.object(p, "verify_tag"), patch.object(p, "stage_github", return_value={"draft": False, "id": 17}), \
             patch.object(p, "stage_object"), patch.object(p, "verify_github_assets"), \
             patch.object(p, "gh", return_value='{"draft":false,"prerelease":false,"tag_name":"v2.0.3","id":17}'), \
             patch.object(p, "aws", side_effect=fake_aws), \
             patch.object(p, "fetch_public", side_effect=fetch_public):
            with self.assertRaisesRegex(RuntimeError, "network failure"):
                p.run()
            self.assertEqual(writes, ["v2/latest.json"])
            p.run()
            self.assertEqual(writes, ["v2/latest.json", "v2/latest-pre.json"])
            self.assertEqual(public_reads, ["v2/latest.json", "v2/latest.json", "v2/latest-pre.json"])

    def test_v3_release_identity_and_previous_tag(self):
        identity = release_identity({
            "GITHUB_REF_NAME": "v3.0.3",
            "GITHUB_SHA": "a" * 40,
            "GITHUB_REPOSITORY": "idhuanxiang/efootball-bot",
        })
        self.assertEqual(identity["tag"], "v3.0.3")
        self.assertGreater(version_key("3.0.3"), version_key("2.8.1"))
        prev = previous_release_tag(
            "3.0.3",
            [{"tagName": "v2.8.1", "isDraft": False, "isPrerelease": False}],
        )
        self.assertEqual(prev, "v2.8.1")

    def test_allow_downgrade_is_opt_in_and_uses_etag_cas(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            assets = root / "assets"
            assets.mkdir()
            (assets / "EfootballBot-2.0.3.exe").write_bytes(b"exe")
            (assets / "EfootballBot-2.0.3-x64-setup.exe").write_bytes(b"setup")
            args = SimpleNamespace(assets=assets, notes=None)
            env = {
                "GITHUB_REPOSITORY": "idhuanxiang/efootball-bot",
                "GITHUB_SHA": "a" * 40,
                "GITHUB_REF_NAME": "v2.0.3",
                "R2_ENDPOINT": "https://example.invalid",
                "R2_BUCKET": "bucket",
                "R2_PUBLIC_BASE": "https://pub.example.invalid",
                "AWS_ACCESS_KEY_ID": "ak",
                "AWS_SECRET_ACCESS_KEY": "sk",
            }
            old_feed = json.dumps({"version": "3.0.5", "file": "v2/EfootballBot-3.0.5.exe"})

            def fake_aws(op, key, *cmd_args, allow_missing=False):
                if op == "get-object":
                    dest = Path(cmd_args[0])
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    dest.write_text(old_feed, encoding="utf-8")
                    return {"ETag": '"etag-305"'}
                return {}

            # Default refuses downgrade.
            p_default = Publisher(env, args, root / "s1")
            with patch.object(p_default, "aws", side_effect=fake_aws):
                with self.assertRaisesRegex(RuntimeError, "Refusing to downgrade v2/latest.json from 3.0.5 to 2.0.3"):
                    p_default.plan_pointer("v2/latest.json", False)

            # Opt-in allows downgrade with --if-match ETag on both latest and latest-pre.
            p_allow = Publisher(env, args, root / "s2", allow_downgrade=True)
            with patch.object(p_allow, "aws", side_effect=fake_aws):
                self.assertEqual(p_allow.plan_pointer("v2/latest.json", False), ("--if-match", '"etag-305"'))
                self.assertEqual(p_allow.plan_pointer("v2/latest-pre.json", True), ("--if-match", '"etag-305"'))

    def test_v2_plus_major_versions_and_legacy_rejection(self):
        for tag in ("v4.0.0", "v4.0.1-beta.1", "v10.0.0"):
            identity = release_identity({
                "GITHUB_REF_NAME": tag,
                "GITHUB_SHA": "a" * 40,
                "GITHUB_REPOSITORY": "idhuanxiang/efootball-bot",
            })
            self.assertEqual(identity["tag"], tag)
            version_key(tag[1:])
        self.assertLess(version_key("3.9.4"), version_key("4.0.0"))
        self.assertLess(version_key("4.0.0"), version_key("10.0.0"))
        self.assertEqual(
            previous_release_tag("4.0.0", [{"tagName": "v3.9.4", "isDraft": False, "isPrerelease": False}]),
            "v3.9.4",
        )
        for bad_tag in ("v1.9.9", "v0.9.0", "v04.0.0"):
            with self.assertRaises(ValueError):
                release_identity({
                    "GITHUB_REF_NAME": bad_tag,
                    "GITHUB_SHA": "a" * 40,
                    "GITHUB_REPOSITORY": "idhuanxiang/efootball-bot",
                })

    def test_manifest_includes_trimmed_notes_when_present_and_caps_length(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            assets = root / "assets"
            assets.mkdir()
            (assets / "EfootballBot-2.0.3.exe").write_bytes(b"portable")
            (assets / "eFootball-Bot-2.0.3-setup.exe").write_bytes(b"setup")
            base_env = {
                "GITHUB_REPOSITORY": "demo/project",
                "GITHUB_SHA": "a" * 40,
                "GITHUB_REF_NAME": "v2.0.3",
                "R2_ENDPOINT": "https://r2.invalid",
                "R2_BUCKET": "bucket",
                "R2_PUBLIC_BASE": "https://example.org",
                "AWS_ACCESS_KEY_ID": "key",
                "AWS_SECRET_ACCESS_KEY": "secret",
            }
            no_notes = Publisher(base_env, SimpleNamespace(assets=assets, notes=None), root / "s0")
            self.assertNotIn("notes", no_notes.manifest)
            notes = root / "notes.md"
            notes.write_text("  ## v2.0.3\n- 修复问题\n" + ("x" * 4500), encoding="utf-8")
            p = Publisher(base_env, SimpleNamespace(assets=assets, notes=notes), root / "scratch")
            self.assertIn("notes", p.manifest)
            self.assertTrue(p.manifest["notes"].startswith("## v2.0.3\n- 修复问题"))
            self.assertEqual(len(p.manifest["notes"]), 4000)

    def test_previous_release_tags_and_ebdp2_asset_validation(self):
        releases = [
            {"tagName": "v4.1.0", "isDraft": False, "isPrerelease": False},
            {"tagName": "v4.2.1", "isDraft": False, "isPrerelease": False},
            {"tagName": "v4.2.0", "isDraft": False, "isPrerelease": False},
            {"tagName": "v4.1.9-beta.1", "isDraft": False, "isPrerelease": True},
            {"tagName": "v4.1.8", "isDraft": True, "isPrerelease": False},
            {"tagName": "v4.1.6", "isDraft": False, "isPrerelease": False},
        ]
        self.assertEqual(
            previous_release_tags("4.2.2", releases, limit=3),
            ["v4.2.1", "v4.2.0", "v4.1.6"],
        )
        self.assertEqual(previous_release_tag("4.2.2", releases), "v4.2.1")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            assets = root / "assets"
            assets.mkdir()
            (assets / "EfootballBot-4.2.2.exe").write_bytes(b"portable")
            (assets / "EfootballBot-4.2.2-x64-setup.exe").write_bytes(b"setup")
            (assets / "patch-4.2.1-to-4.2.2.ebdp2").write_bytes(b"ebdp2")
            (assets / "patch-4.2.1-to-4.2.2.bin").write_bytes(b"historical patch")
            meta = archive_metadata(root, {
                "GITHUB_REF_NAME": "v4.2.2",
                "GITHUB_SHA": "a" * 40,
                "GITHUB_REPOSITORY": "idhuanxiang/efootball-bot",
            }, "999", newly_sealed=True)
            self.assertIn("patch-4.2.1-to-4.2.2.ebdp2", meta["assets"])
            self.assertIn("patch-4.2.1-to-4.2.2.bin", meta["assets"])


if __name__ == "__main__":
    unittest.main()
