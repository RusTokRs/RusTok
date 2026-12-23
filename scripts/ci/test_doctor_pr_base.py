"""Reproduce a PR checkout whose event base SHA is older than its merge base."""
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().with_name("doctor-pr-base.sh")


def git(cwd, *args):
    return subprocess.check_output(["git", "-C", str(cwd), *args], text=True).strip()


class DoctorPrBase(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.repo = self.root / "origin"
        self.repo.mkdir()
        git(self.repo, "init", "-q", "-b", "main")
        git(self.repo, "config", "user.name", "Doctor fixture")
        git(self.repo, "config", "user.email", "doctor@example.invalid")
        self.old_base = self.commit("old.rs")
        git(self.repo, "switch", "-q", "-c", "pr")
        self.head = self.commit("pr.rs")
        git(self.repo, "switch", "-q", "main")
        self.base = self.commit("base.rs")
        git(self.repo, "merge", "--no-ff", "-qm", "synthetic merge", "pr")
        self.merge = git(self.repo, "rev-parse", "HEAD")
        self.shallow = self.clone("depth-2", 2)

    def commit(self, name):
        (self.repo / name).write_text("fn fixture() {}\n")
        git(self.repo, "add", name)
        git(self.repo, "commit", "-qm", name)
        return git(self.repo, "rev-parse", "HEAD")

    def clone(self, name, depth):
        path = self.root / name
        git(self.root, "clone", "-q", "--depth", str(depth), self.repo.as_uri(), str(path))
        return path

    @staticmethod
    def run_selector(path, merge, head):
        return subprocess.run(
            ["bash", str(SCRIPT), merge, head],
            cwd=path,
            capture_output=True,
            text=True,
            check=False,
        )

    def test_actual_parent_is_selected_when_event_base_is_missing(self):
        old = subprocess.run(
            ["git", "rev-parse", "--verify", f"{self.old_base}^{{commit}}"],
            cwd=self.shallow, capture_output=True, check=False,
        )
        self.assertNotEqual(old.returncode, 0)
        result = self.run_selector(self.shallow, self.merge, self.head)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), self.base)
        self.assertEqual(git(self.shallow, "diff", "--name-only", result.stdout.strip()), "pr.rs")

    def test_wrong_expected_merge_or_pr_head_fails_closed(self):
        for merge, head in [(self.old_base, self.head), (self.merge, self.base)]:
            with self.subTest(merge=merge, head=head):
                result = self.run_selector(self.shallow, merge, head)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertEqual(result.stdout, "")

    def test_depth_one_has_no_comparison_parents(self):
        result = self.run_selector(self.clone("depth-1", 1), self.merge, self.head)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(result.stdout, "")

    def test_non_merge_checkout_fails_closed(self):
        git(self.shallow, "checkout", "-q", "--detach", self.head)
        result = self.run_selector(self.shallow, self.head, self.head)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()
