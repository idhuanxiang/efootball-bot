import copy
import os
import tempfile
from pathlib import Path
from unittest.mock import patch
import unittest
from datetime import datetime, timezone
from reuse_v2_ci import REQUIRED_STEPS, main, verified_run

REPO = "owner/repo"
SHA = "a" * 40
NOW = datetime(2026, 12, 22, 12, tzinfo=timezone.utc)


class ReuseTest(unittest.TestCase):
    def setUp(self):
        self.run = dict(id=123, head_sha=SHA, head_branch="main", event="push",
                        path=".github/workflows/v2-ci.yml", head_repository={"full_name": REPO},
                        repository={"full_name": REPO}, status="completed", conclusion="success",
                        run_attempt=1, updated_at="2026-12-22T11:00:00Z")
        self.job = dict(name="check", run_id=123, head_sha=SHA, status="completed",
                        conclusion="success", steps=[
                            dict(name=name, status="completed", conclusion="success")
                            for name in REQUIRED_STEPS])
        self.runs = [self.run]
        self.jobs = [self.job]

    def verify(self):
        def api(path):
            if "workflows/v2-ci.yml/runs?" in path:
                self.assertIn(f"head_sha={SHA}", path)
                return {"workflow_runs": self.runs}
            self.assertIn("/runs/123/attempts/1/jobs", path)
            return {"jobs": self.jobs}
        return verified_run(REPO, SHA, api, NOW)

    def test_success(self):
        self.assertEqual(self.verify(), 123)

    def test_reject_wrong_run(self):
        for key, value in dict(head_sha="b"*40, head_branch="other", event="pull_request",
                               path=".github/workflows/other.yml", status="in_progress",
                               conclusion="failure", run_attempt=2, updated_at="2026-12-14T00:00:00Z",
                               head_repository={"full_name": "fork/repo"},
                               repository={"full_name": "fork/repo"}).items():
            with self.subTest(key=key):
                old = self.run[key]
                self.run[key] = value
                self.assertIsNone(self.verify())
                self.run[key] = old

    def test_latest_failure_never_uses_older_success(self):
        self.runs.insert(0, dict(self.run, conclusion="failure"))
        self.assertIsNone(self.verify())

    def test_missing_run_and_job(self):
        self.runs.clear()
        self.assertIsNone(self.verify())
        self.runs.append(self.run)
        self.jobs.clear()
        self.assertIsNone(self.verify())

    def test_job_and_step_must_pass(self):
        for key, value in dict(head_sha="b"*40, status="in_progress", conclusion="failure", run_id=999).items():
            with self.subTest(key=key):
                old = self.job[key]
                self.job[key] = value
                self.assertIsNone(self.verify())
                self.job[key] = old
        for i, step in enumerate(self.job["steps"]):
            with self.subTest(step=step["name"]):
                step["conclusion"] = "skipped"
                self.assertIsNone(self.verify())
                step["conclusion"] = "success"
                self.job["steps"][i] = dict(step, name="unrelated")
                self.assertIsNone(self.verify())
                self.job["steps"][i] = step

    def test_api_failure_runs_full_gate(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "output"
            with patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO, "GITHUB_SHA": SHA,
                                         "GITHUB_OUTPUT": str(output)}):
                with patch("reuse_v2_ci.gh_api", side_effect=TimeoutError):
                    main()
            self.assertEqual(output.read_text(), "reuse=false\n")

    def test_duplicate_evidence_rejected(self):
        self.jobs.append(copy.deepcopy(self.job))
        self.assertIsNone(self.verify())
        self.jobs.pop()
        self.job["steps"].append(copy.deepcopy(self.job["steps"][0]))
        self.assertIsNone(self.verify())


if __name__ == "__main__":
    unittest.main()
