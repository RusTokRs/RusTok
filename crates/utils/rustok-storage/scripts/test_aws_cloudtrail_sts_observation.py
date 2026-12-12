"""Offline contract tests for committed CloudTrail archive observation."""
import copy
import gzip
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import uuid

SPEC = importlib.util.spec_from_file_location(
    "cloudtrail_observation", Path(__file__).with_name("aws-cloudtrail-sts-observation.py"))
OBS = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(OBS)
ACCOUNT = "123456789012"
ROLE = "AROAABCDEFGHIJKLMNOP"
KEY = "ASIAABCDEFGHIJKLMNOP"
SECRET = "fixture-session-token-do-not-export"
ROLE_ARN = f"arn:aws:iam::{ACCOUNT}:role/path/generation"
SESSION = f"arn:aws:sts::{ACCOUNT}:assumed-role/generation/job"
START = "2026-01-01T00:00:00Z"
END = "2026-01-02T00:00:00Z"


def issue():
    return {"eventID": str(uuid.uuid4()), "eventTime": START, "eventSource": "sts.amazonaws.com",
            "eventName": "AssumeRole", "requestParameters": {
                "roleArn": ROLE_ARN, "roleSessionName": "job"},
            "responseElements": {"assumedRoleUser": {
                "assumedRoleId": ROLE + ":job", "arn": SESSION},
                "credentials": {"accessKeyId": KEY, "sessionToken": SECRET,
                                "expiration": "2026-01-01T01:00:00Z"}}}


def use():
    return {"eventID": str(uuid.uuid4()), "eventTime": "2026-01-01T00:10:00Z",
            "eventSource": "s3.amazonaws.com", "eventName": "GetObject",
            "userIdentity": {"type": "AssumedRole", "principalId": ROLE + ":job",
                "arn": SESSION, "accountId": ACCOUNT, "accessKeyId": KEY,
                "sessionContext": {"sessionIssuer": {"type": "Role", "principalId": ROLE,
                    "accountId": ACCOUNT, "arn": ROLE_ARN}}}}


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def fixture(self, *pages):
        selected = []
        for index, page in enumerate(pages):
            name = f"log-{index}.json.gz"
            raw = gzip.compress(json.dumps({"Records": page}).encode())
            (self.root / name).write_bytes(raw)
            selected.append({"name": name, "sha256": OBS.digest(raw)})
        return {"schema": OBS.MANIFEST, "deployment_id": str(uuid.uuid4()),
                "accounts": [ACCOUNT], "start": START, "end": END, "files": selected}

    def analyze(self, manifest):
        raw = OBS.canonical(manifest)
        report = OBS.analyze(self.root, raw, OBS.digest(raw))
        self.assertNotIn(SECRET.encode(), report)
        self.assertNotIn(KEY.encode(), report)
        return OBS.parse(report)

    def test_deduplicates_copies_and_binds_role_and_key(self):
        first = issue()
        other = dict(first, eventID=str(uuid.uuid4()))
        report = self.analyze(self.fixture([first, use()], [first, other]))
        self.assertEqual(report["unique_events"], 3)
        self.assertEqual(len(report["sessions"]), 1)
        self.assertEqual(report["sessions"][0]["identity_digest"], OBS.role_digest(ACCOUNT, ROLE))
        self.assertEqual(report["unmatched_session_use"], [])
        for flag in ("aws_archive_authenticity_proven", "historical_completeness_proven",
                     "prior_sessions_revoked", "effective_permissions_proven",
                     "external_quiescence_proven", "admission_authority"):
            self.assertIs(report[flag], False)

    def test_missing_issuance_and_ambiguous_expiration_remain_gaps(self):
        first = issue()
        first["responseElements"]["credentials"]["expiration"] = "Jan 1, 2026, 1:00:00 AM"
        report = self.analyze(self.fixture([first]))
        self.assertIsNone(report["sessions"][0]["expires_at"])
        self.assertEqual(report["gaps"]["unresolved_expiration"], 1)
        report = self.analyze(self.fixture([use()]))
        self.assertEqual(report["gaps"]["observed_use_without_issuance"], 1)

    def test_conflicting_duplicate_event_and_bad_file_hash_fail(self):
        first = issue()
        changed = dict(first, eventName="AssumeRoleWithSAML")
        with self.assertRaises(OBS.ObservationError):
            self.analyze(self.fixture([first], [changed]))
        manifest = self.fixture([first])
        manifest["files"][0]["sha256"] = "sha256:" + "0" * 64
        with self.assertRaises(OBS.ObservationError):
            self.analyze(manifest)

    def test_symlink_traversal_and_decompression_limit(self):
        manifest = self.fixture([issue()])
        original = self.root / "log-0.json.gz"
        target = self.root / "other.json.gz"
        original.rename(target)
        original.symlink_to(target)
        with self.assertRaises(OBS.ObservationError):
            self.analyze(manifest)
        manifest["files"][0]["name"] = "../other.json.gz"
        with self.assertRaises(OBS.ObservationError):
            self.analyze(manifest)
        original.unlink()
        with patch.object(OBS, "MAX_UNCOMPRESSED", 10), self.assertRaises(OBS.ObservationError):
            self.analyze(self.fixture([issue()]))

    def test_correlated_use_preserves_time_bounds_and_flags_expiration(self):
        first = issue()
        after = dict(use(), eventTime="2026-01-01T01:00:00Z")
        earlier = dict(use(), eventTime="2026-01-01T00:10:00.999999Z")
        latest = dict(use(), eventTime="2026-01-01T00:10:01Z")
        report = self.analyze(self.fixture([after, latest, earlier, first]))
        session = report["sessions"][0]
        self.assertEqual(session["first_observed_at"], "2026-01-01T00:10:00.999999Z")
        self.assertEqual(session["last_observed_at"], "2026-01-01T01:00:00Z")
        self.assertEqual(report["gaps"]["session_use_at_or_after_observed_expiration"], 1)
        self.assertEqual(session["expiry_status_at_selection_end"], "unresolved")

    def test_expiry_assessment_uses_selection_end_not_host_time(self):
        first, boundary, later, unknown = (issue() for _ in range(4))
        for event, suffix, expiry in (
            (boundary, "B", END), (later, "C", "2026-01-02T00:00:00.000001Z"),
            (unknown, "D", "unknown"),
        ):
            credentials = event["responseElements"]["credentials"]
            credentials.update(accessKeyId=KEY + suffix, expiration=expiry)
        report = self.analyze(self.fixture([first, boundary, later, unknown]))
        statuses = {row["access_key_digest"]: row["expiry_status_at_selection_end"]
                    for row in report["sessions"]}
        self.assertEqual(statuses[OBS.key_commitment(KEY)], "observed_expiration_reached")
        self.assertEqual(statuses[OBS.key_commitment(KEY + "B")], "observed_expiration_reached")
        self.assertEqual(statuses[OBS.key_commitment(KEY + "C")], "potentially_unexpired")
        self.assertEqual(statuses[OBS.key_commitment(KEY + "D")], "unresolved")
        self.assertIs(report["prior_sessions_revoked"], False)

    def test_conflicting_issuance_cannot_become_expired_by_reordering_copies(self):
        first, conflicting = issue(), issue()
        conflicting["responseElements"]["credentials"]["expiration"] = END
        repeat = dict(first, eventID=str(uuid.uuid4()))
        for events in ([first, conflicting, repeat], [conflicting, repeat, first]):
            report = self.analyze(self.fixture(events))
            row = report["sessions"][0]
            self.assertEqual(row["expiry_status_at_selection_end"], "unresolved")
            self.assertIsNone(row["expires_at"])
            self.assertEqual(report["gaps"]["conflicting_session_observation"], 1)

    def test_role_identity_survives_missing_credentials_object(self):
        first = issue()
        del first["responseElements"]["credentials"]
        report = self.analyze(self.fixture([first]))
        self.assertEqual(report["observed_roles"][0]["role_id"], ROLE)
        self.assertEqual(report["sessions"], [])
        self.assertEqual(report["gaps"]["missing_issuance_details"], 1)

    def test_role_identity_survives_missing_access_key(self):
        first, caller = issue(), use()
        del first["responseElements"]["credentials"]["accessKeyId"]
        del caller["userIdentity"]["accessKeyId"]
        report = self.analyze(self.fixture([first, caller]))
        self.assertEqual(report["observed_roles"], [{"account": ACCOUNT, "role_id": ROLE,
                                                      "identity_digest": OBS.role_digest(ACCOUNT, ROLE)}])
        self.assertEqual(report["sessions"], [])
        self.assertEqual(report["gaps"]["missing_access_key_identity"], 1)
        self.assertEqual(report["gaps"]["missing_caller_access_key_identity"], 1)

    def test_role_mismatch_and_failed_assumption_are_not_issuance(self):
        first = issue()
        first["requestParameters"]["roleArn"] = ROLE_ARN + "-other"
        failed = dict(issue(), errorCode="AccessDenied")
        report = self.analyze(self.fixture([first, failed]))
        self.assertEqual(report["sessions"], [])
        self.assertEqual(report["gaps"]["conflicting_role_identity"], 1)
        self.assertEqual(report["event_counts"]["failed_issuance"], 1)


if __name__ == "__main__":
    unittest.main()
