"""Regression coverage for explicit development JWT provisioning."""
from __future__ import annotations

import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "dev" / "provision-jwt-keyring.py"


@unittest.skipUnless(os.name == "posix" and shutil.which("openssl"), "requires POSIX and OpenSSL")
class ProvisionJwtKeyringTests(unittest.TestCase):
    def test_four_independent_pairs_are_private_and_never_overwritten(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "keyring.json"
            command = [sys.executable, str(SCRIPT), "--output", str(output)]
            subprocess.run(command, check=True, capture_output=True)
            original = output.read_bytes()
            document = json.loads(original)
            self.assertEqual(document.pop("generation"), 1)
            self.assertEqual(set(document), {"access", "password_reset", "email_verification", "invite"})
            self.assertEqual(stat.S_IMODE(output.stat().st_mode), 0o600)
            kids, public_keys = set(), set()
            for ring in document.values():
                self.assertNotIn("algorithm", ring)
                kids.add(ring["keyring"]["active_kid"])
                public = ring["rsa_public_key_pem"].encode("ascii")
                private = ring["rsa_private_key_pem"].encode("ascii")
                derived = subprocess.run(
                    ["openssl", "pkey", "-pubout"],
                    input=private,
                    check=True,
                    capture_output=True,
                ).stdout
                self.assertEqual(derived, public)
                public_keys.add(public)
            self.assertEqual(len(kids), 4)
            self.assertEqual(len(public_keys), 4)
            rejected = subprocess.run(command, capture_output=True)
            self.assertNotEqual(rejected.returncode, 0)
            self.assertTrue(output.read_bytes() == original, "Existing keyring changed")

    def test_es256_is_explicit_and_only_changes_the_access_pair(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "keyring.json"
            subprocess.run(
                [sys.executable, str(SCRIPT), "--output", str(output), "--access-algorithm", "ES256"],
                check=True, capture_output=True,
            )
            document = json.loads(output.read_text())
            self.assertEqual(stat.S_IMODE(output.stat().st_mode), 0o600)
            access = document.pop("access")
            self.assertEqual(access["algorithm"], "ES256")
            self.assertNotIn("rsa_private_key_pem", access)
            private = access["private_key_pem"].encode("ascii")
            info = subprocess.run(
                ["openssl", "pkey", "-text_pub", "-noout"], input=private,
                check=True, capture_output=True,
            ).stdout
            self.assertIn(b"prime256v1", info)
            public = subprocess.run(
                ["openssl", "pkey", "-pubout"], input=private, check=True, capture_output=True,
            ).stdout
            self.assertEqual(public, access["public_key_pem"].encode("ascii"))
            for purpose in ("password_reset", "email_verification", "invite"):
                self.assertNotIn("algorithm", document[purpose])
                self.assertIn("rsa_private_key_pem", document[purpose])

    def test_concurrent_provisioners_publish_exactly_one_complete_document(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "keyring.json"
            command = [sys.executable, str(SCRIPT), "--output", str(output)]
            with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as first:
                with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as second:
                    first.communicate()
                    second.communicate()
                    self.assertEqual(sorted([first.returncode, second.returncode]), [0, 1])
            document = json.loads(output.read_bytes())
            self.assertEqual(document["generation"], 1)
            self.assertEqual(set(document), {"generation", "access", "password_reset", "email_verification", "invite"})
            self.assertEqual(stat.S_IMODE(output.stat().st_mode), 0o600)
            self.assertEqual(list(Path(directory).iterdir()), [output])

    def test_insecure_directory_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory)
            parent.chmod(0o755)
            output = parent / "keyring.json"
            rejected = subprocess.run(
                [sys.executable, str(SCRIPT), "--output", str(output)],
                capture_output=True,
            )
            self.assertNotEqual(rejected.returncode, 0)
            self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
