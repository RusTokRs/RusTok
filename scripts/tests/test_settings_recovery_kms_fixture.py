#!/usr/bin/env python3
"""Smoke-test the fixture's exact test and audited operation admission."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / "verify/run-settings-recovery-kms-fixture.py"
SPEC = importlib.util.spec_from_file_location("settings_kms_fixture", SCRIPT)
fixture = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fixture)


class FixtureTest(unittest.TestCase):
    def test_exact_test_listing(self):
        with patch.object(fixture.subprocess, "check_output", side_effect=[
            f"{fixture.CIPHER_TEST}: test\n", f"{fixture.OWNER_TEST}: test\n",
        ]):
            fixture.validate_binary(Path("binary"))
        with patch.object(fixture.subprocess, "check_output", return_value="0 tests\n"):
            with self.assertRaisesRegex(RuntimeError, "exact live fixture"):
                fixture.validate_binary(Path("stale-binary"))

    def test_audit_requires_each_success_and_no_insecure_key_dispatch(self):
        records = [
            {"type": "response", "request": {"path": f"transit/{operation}/{key}"},
             "response": {"data": {}}}
            for key in ("cipher", "owner")
            for operation in ("encrypt", "decrypt", "rewrap")
        ]
        with tempfile.TemporaryDirectory() as directory:
            audit = Path(directory) / "audit.jsonl"

            def verify(entries):
                audit.write_text("".join(json.dumps(entry) + "\n" for entry in entries))
                fixture.verify_audit(audit)

            verify(records)
            with self.assertRaisesRegex(RuntimeError, "missing successful"):
                verify(records[:-1])
            with self.assertRaisesRegex(RuntimeError, "missing successful"):
                verify(records[:-1] + [{**records[-1], "error": "denied"}])
            with self.assertRaisesRegex(RuntimeError, "invalid key"):
                verify(records + [{"type": "response",
                                   "request": {"path": "transit/encrypt/nonderived"},
                                   "error": "denied"}])


if __name__ == "__main__":
    unittest.main()
