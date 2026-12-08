"""Contract coverage for the isolated JWT activation operator command."""
import copy
import importlib.util
import json
import runpy
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

SCRIPT = Path(__file__).resolve().parents[1] / "dev" / "activate-jwt-access-key.py"
SPEC = importlib.util.spec_from_file_location("activate_access_key", SCRIPT)
ACTIVATION = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ACTIVATION)


class ActivationContractTests(unittest.TestCase):
    def setUp(self):
        self.now = 1800000000
        self.cutoff = self.now + 1800
        self.active = {
            "generation": 2,
            "access": {
                "keyring": {
                    "active_kid": "rsa",
                    "verification_keys": [
                        {"kid": "ec", "material": "ec-public", "algorithm": "ES256",
                         "verify_until": self.cutoff},
                    ],
                },
                "rsa_public_key_pem": "rsa-public",
            },
            "password_reset": {"unchanged": 1},
            "email_verification": {"unchanged": 2},
            "invite": {"unchanged": 3},
        }
        self.candidate = copy.deepcopy(self.active)
        self.candidate["generation"] = 3
        self.candidate["access"] = {
            "keyring": {
                "active_kid": "ec",
                "verification_keys": [{
                    "kid": "rsa", "material": "rsa-public",
                    "verify_until": self.now + ACTIVATION.OUTGOING_RETENTION + 1,
                }],
            },
            "algorithm": "ES256", "public_key_pem": "ec-public",
        }

    def test_exact_promotion_preserves_outgoing_verifier(self):
        self.assertEqual(ACTIVATION.plan(self.active, self.candidate, 2, "ec", self.now),
                         ("rsa", "RS256", "ec", "ES256", self.cutoff))
        self.candidate["access"]["keyring"]["verification_keys"][0]["verify_until"] -= 1
        with self.assertRaises(ACTIVATION.ActivationError):
            ACTIVATION.plan(self.active, self.candidate, 2, "ec", self.now)

    def test_stale_selection_or_unrelated_changes_are_not_writable(self):
        with self.assertRaises(ACTIVATION.ActivationError):
            ACTIVATION.plan(self.active, self.candidate, 1, "ec", self.now)
        with self.assertRaises(ACTIVATION.ActivationError):
            ACTIVATION.plan(self.active, self.candidate, 2, "other-ec", self.now)
        self.candidate["password_reset"] = {}
        with self.assertRaises(ACTIVATION.ActivationError):
            ACTIVATION.plan(self.active, self.candidate, 2, "ec", self.now)

    def test_only_exact_live_observation_confirms_application(self):
        change = ("rsa", "RS256", "ec", "ES256", self.cutoff)
        response = {
            "isolatedAccessJwtPromotionReady": True,
            "accessJwtSigningStatus": {
                "generation": "2",
                "signer": {"kid": "rsa", "algorithm": "RS256", "verificationOnly": [
                    {"kid": "ec", "algorithm": "ES256", "verifyUntil": str(self.cutoff)},
                ]},
            },
        }
        self.assertTrue(ACTIVATION.confirmed_staging(response, 2, change))
        self.assertIsNone(ACTIVATION.observed_signer(response, 3, "ec", "ES256"))
        response["isolatedAccessJwtPromotionReady"] = False
        self.assertFalse(ACTIVATION.confirmed_staging(response, 2, change))
        response["accessJwtSigningStatus"] = {"generation": "3", "signer": None}
        self.assertIsNone(ACTIVATION.observed_signer(response, 3, "ec", "ES256"))
        response["accessJwtSigningStatus"]["signer"] = {"kid": "ec", "algorithm": "ES256"}
        self.assertIsNotNone(ACTIVATION.observed_signer(response, 3, "ec", "ES256"))

    def test_deployed_copy_accepts_private_files_but_not_checkout_inputs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            private = root / "operator"
            private.mkdir(mode=0o700)
            deployed = private / SCRIPT.name
            shutil.copyfile(SCRIPT, deployed)
            functions = runpy.run_path(str(deployed))
            self.assertEqual(functions["private_parent"](private / "host-read-token"),
                             private / "host-read-token")

            checkout = root / "RusTok"
            (checkout / "apps" / "server").mkdir(parents=True)
            for marker in ("AGENTS.md", "Cargo.toml", "modules.toml", "apps/server/Cargo.toml"):
                (checkout / marker).touch()
            secrets = checkout / "secrets"
            secrets.mkdir(mode=0o700)
            with self.assertRaises(functions["ActivationError"]):
                functions["private_parent"](secrets / "jwt.json")

    def test_preflight_sends_only_selection_to_loopback_host_endpoint(self):
        conn = MagicMock()
        response = {"accessJwtSigningStatus": {"generation": "2", "signer": None},
                    "isolatedAccessJwtPromotionReady": False}
        conn.getresponse.return_value.status = 200
        conn.getresponse.return_value.read.return_value = json.dumps(response).encode()
        with patch.object(ACTIVATION.http.client, "HTTPConnection", return_value=conn) as connect:
            actual = ACTIVATION.fetch_status(5150, "test-credential", 3, 2, "ec")
        self.assertEqual(actual, response)
        connect.assert_called_once_with("127.0.0.1", 5150, timeout=3)
        args, kwargs = conn.request.call_args
        self.assertEqual(args, ("POST", "/health/jwt-signing"))
        self.assertEqual(json.loads(kwargs["body"]), {"expectedGeneration": "2", "kid": "ec"})
        self.assertEqual(kwargs["headers"]["X-Rustok-Host-Token"], "test-credential")
        self.assertNotIn("X-Tenant-Slug", kwargs["headers"])
        conn.close.assert_called_once()

    def test_denial_never_replaces_file_and_pending_never_rolls_back(self):
        with tempfile.TemporaryDirectory() as directory:
            active = Path(directory) / "jwt.json"
            candidate = Path(directory) / "jwt-next.json"
            initial = json.dumps(self.active).encode("utf-8")
            proposed = json.dumps(self.candidate).encode("utf-8")
            active.write_bytes(initial)
            candidate.write_bytes(proposed)
            active.chmod(0o600)
            candidate.chmod(0o600)
            args = SimpleNamespace(
                active=active, candidate=candidate, server_bin=Path(sys.executable),
                expected_generation=2, kid="ec", port=5150, wait=1,
            )
            with patch.object(ACTIVATION, "validate_document"), patch.object(ACTIVATION.time, "time", return_value=self.now):
                with patch.object(ACTIVATION, "fetch_status", return_value=None):
                    with self.assertRaises(ACTIVATION.ActivationError):
                        ACTIVATION.activate(args, "read-token")
                    self.assertEqual(active.read_bytes(), initial)
                response = {
                    "isolatedAccessJwtPromotionReady": True,
                    "accessJwtSigningStatus": {
                        "generation": "2",
                        "signer": {"kid": "rsa", "algorithm": "RS256", "verificationOnly": [
                            {"kid": "ec", "algorithm": "ES256", "verifyUntil": str(self.cutoff)},
                        ]},
                    },
                }
                with patch.object(ACTIVATION, "fetch_status", return_value=response), patch.object(ACTIVATION, "observe", return_value=False):
                    self.assertEqual(ACTIVATION.activate(args, "read-token"), (False, "ES256"))
                self.assertEqual(active.read_bytes(), proposed)
                self.assertEqual(candidate.read_bytes(), proposed)
                self.assertEqual(active.stat().st_mode & 0o777, 0o600)


if __name__ == "__main__":
    unittest.main()
