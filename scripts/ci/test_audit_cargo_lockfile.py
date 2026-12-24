from __future__ import annotations

import os
import pathlib
import subprocess
import tempfile
import unittest


SCRIPT = pathlib.Path(__file__).resolve().with_name("audit-cargo-lockfile.sh")


class CargoLockfileAuditTests(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name)
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        subprocess.run(
            ["git", "-C", str(self.root), "-c", "user.name=Test",
             "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-qm", "fixture"],
            check=True,
        )
        (self.root / "Cargo.lock").write_text("version = 4\n", encoding="utf-8")
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.scratch = self.root / "scratch"
        self.scratch.mkdir()
        cargo = self.bin / "cargo"
        cargo.write_text(
            """#!/usr/bin/env bash
set -euo pipefail
if [[ "$*" == "audit --version" ]]; then
  echo "cargo-audit 0.22.2"
  exit
fi
[[ "$#" == 7 && "$1" == audit && "$2" == --color && "$3" == never && "$4" == --file && "$5" == Cargo.lock && "$6" == --db ]]
if [[ "${AUDIT_DB_MISSING:-0}" != 1 ]]; then
  git clone -q --local . "$7"
fi
printf '%s\\n' "$AUDIT_OUTPUT" >&2
exit "$AUDIT_STATUS"
""",
            encoding="utf-8",
        )
        cargo.chmod(0o755)

    def audit(self, status: int, output: str, *, missing_db: bool = False) -> subprocess.CompletedProcess[str]:
        env = {
            **os.environ,
            "PATH": f"{self.bin}{os.pathsep}{os.environ['PATH']}",
            "RUNNER_TEMP": str(self.scratch),
            "AUDIT_STATUS": str(status),
            "AUDIT_OUTPUT": output,
            "AUDIT_DB_MISSING": "1" if missing_db else "0",
        }
        result = subprocess.run(
            ["bash", str(SCRIPT)], cwd=self.root, env=env, text=True,
            capture_output=True, check=False,
        )
        self.assertEqual(list(self.scratch.iterdir()), [], "temporary evidence cleanup")
        return result

    def test_success_keeps_warnings_visible_and_records_revision(self) -> None:
        result = self.audit(0, "warning: 3 allowed warnings found")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("warning: 3 allowed warnings found", result.stdout)
        self.assertIn("cargo-audit exit status: 0", result.stdout)
        self.assertIn("RustSec database revision recorded", result.stdout)

    def test_vulnerability_failure_is_not_hidden(self) -> None:
        result = self.audit(1, "error: 7 vulnerabilities found!")
        self.assertEqual(result.returncode, 1)
        self.assertIn("error: 7 vulnerabilities found!", result.stdout)
        self.assertIn("RustSec database revision recorded", result.stdout)

    def test_operational_failure_preserves_original_exit(self) -> None:
        result = self.audit(2, "failed to fetch", missing_db=True)
        self.assertEqual(result.returncode, 2)
        self.assertIn("cargo-audit exit status: 2", result.stdout)
        self.assertIn("RustSec database revision unavailable", result.stderr)

    def test_success_without_database_revision_is_incomplete(self) -> None:
        result = self.audit(0, "no vulnerabilities", missing_db=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("RustSec database revision unavailable", result.stderr)

    def test_yanked_index_failure_is_not_a_successful_scan(self) -> None:
        for message in (
            "warning: couldn't update crates.io index: offline",
            "warning: couldn't open crates.io index: unavailable",
            "error: couldn't check if the package is yanked: missing entry",
        ):
            with self.subTest(message=message):
                result = self.audit(0, message)
                self.assertEqual(result.returncode, 1)
                self.assertIn("Incomplete yanked-crate verification", result.stderr)


if __name__ == "__main__":
    unittest.main()
