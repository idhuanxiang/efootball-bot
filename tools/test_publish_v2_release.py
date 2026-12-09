import io
import json
from pathlib import Path
import shutil
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from publish_v2_release import Publisher, is_preview, seal_archive, verify_archive, version_key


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
            "AWS_ACCESS_KEY_ID": "test", "AWS_SECRET_ACCESS_KEY": "test",
        }, SimpleNamespace(assets=assets, notes=None), here)

    def test_previews_are_ordered_numerically(self):
        self.assertLess(version_key("2.0.3-alpha.9"), version_key("2.0.3-alpha.10"))
        self.assertLess(version_key("2.0.3-alpha.10"), version_key("2.0.3"))
        self.assertTrue(is_preview("2.0.3.1"))
        self.assertFalse(is_preview("2.0.3"))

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
             patch.object(p, "stage_github", return_value={"draft": True}), \
             patch.object(p, "stage_object") as stage, patch.object(p, "aws") as writes, \
             patch.object(p, "gh", side_effect=RuntimeError("403")):
            with self.assertRaisesRegex(RuntimeError, "403"):
                p.run()
            stage.assert_called_once()
            writes.assert_not_called()

    def test_publication_order_and_conditional_pointer_update(self):
        import io
        import json

        p = self.p
        calls = []

        def github(*args):
            calls.append(args[:2])
            return json.dumps({"draft": False, "prerelease": False})

        with patch.object(p, "verify_tag"), patch.object(p, "plan_pointer", return_value=("--if-match", '"old"')), \
             patch.object(p, "stage_github", return_value={"draft": True}), \
             patch.object(p, "stage_object", side_effect=lambda *args: calls.append("stage")), \
             patch.object(p, "aws", side_effect=lambda *args: calls.append(args)), \
             patch.object(p, "gh", side_effect=github), \
             patch.object(p, "verify_github_assets", side_effect=lambda *args: calls.append("verify")), \
             patch("publish_v2_release.urlopen", side_effect=lambda *a, **k: io.BytesIO(json.dumps(p.manifest).encode())):
            p.run()
        self.assertEqual(calls[:4], ["stage", ("release", "edit"), ("api", "repos/demo/project/releases/tags/v2.0.3"), "verify"])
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
        (assets / "EFootball Bot_2.0.3_x64-setup.exe").write_bytes(b"original setup")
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

    def test_archive_seal_cannot_be_replaced(self):
        with self.assertRaises(FileExistsError):
            seal_archive(self.archive, self.env)

    def test_resume_after_one_pointer_advanced_does_not_rewrite_it(self):
        args = verify_archive(self.archive, self.env, "4250")
        p = Publisher(self.env, args, self.root)
        state = {}
        writes = []
        first_fail = True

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

        with patch.object(p, "verify_tag"), patch.object(p, "stage_github", return_value={"draft": False}), \
             patch.object(p, "stage_object"), patch.object(p, "verify_github_assets"), \
             patch.object(p, "gh", return_value='{"draft":false,"prerelease":false}'), \
             patch.object(p, "aws", side_effect=fake_aws), \
             patch("publish_v2_release.urlopen", side_effect=lambda *a, **k: io.BytesIO(json.dumps(p.manifest).encode())):
            with self.assertRaisesRegex(RuntimeError, "network failure"):
                p.run()
            self.assertEqual(writes, ["v2/latest.json"])
            p.run()
            self.assertEqual(writes, ["v2/latest.json", "v2/latest-pre.json"])


if __name__ == "__main__":
    unittest.main()
