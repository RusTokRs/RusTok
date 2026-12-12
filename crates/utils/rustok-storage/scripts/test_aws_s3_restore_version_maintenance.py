"""Offline tests for exact reviewed version deletion; never contact AWS."""
import copy
import hashlib
import io
import json
import importlib.util
from pathlib import Path
import unittest
import tempfile
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("version_maintenance", Path(__file__).with_name("aws-s3-restore-version-maintenance.py"))
m = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(m)
IDS = [f"00000000-0000-4000-8000-{i:012x}" for i in range(1, 8)]
TARGET = {"bucket": "restore-test-bucket", "owner": "123456789012", "region": "eu-west-1"}
KEY = ("module-artifact-data/objects/tenants/" + IDS[0] + "/owners/" + IDS[1]
       + "/instances/" + IDS[2] + "/2026/12/12/07/" + IDS[6] + ".restore")
SELECTION = dict(zip(m._i.UUID_FIELDS, IDS), schema=m._i.SCHEMA, target=TARGET, target_keys=[KEY],
                 inventory_digest="sha256:"+"a"*64, evidence_digest="sha256:"+"b"*64,
                 deployment_digest="sha256:"+"c"*64)
DIGEST = "a"*64


class Fake:
    target = TARGET

    def __init__(self):
        self.calls = []
        self.versions = [{"Key": KEY, "VersionId": "v1", "IsLatest": False, "Size": 7},
                         {"Key": KEY, "VersionId": "v2", "IsLatest": False, "Size": 9}]
        self.markers = [{"Key": KEY, "VersionId": "m1", "IsLatest": True},
                        {"Key": KEY, "VersionId": "m2", "IsLatest": False}]
        self.current = []
        self.uploads = []
        self.versioning = {"Status": "Enabled"}
        self.lock = None
        self.replication = None
        self.lifecycle = None
        self.uncertain = False

    def call(self, op, options=(), absent=None):
        self.calls.append((op, list(options)))
        if op == "get-bucket-versioning":
            return copy.deepcopy(self.versioning)
        if op == "get-object-lock-configuration":
            return copy.deepcopy(self.lock)
        if op == "get-bucket-replication":
            return copy.deepcopy(self.replication)
        if op == "get-bucket-lifecycle-configuration":
            return copy.deepcopy(self.lifecycle)
        if op == "delete-object":
            self.assert_exact(options)
            version = options[1].split("=", 1)[1]
            marker = any(row["VersionId"] == version for row in self.markers)
            self.versions = [row for row in self.versions if row["VersionId"] != version]
            self.markers = [row for row in self.markers if row["VersionId"] != version]
            if self.markers:
                self.markers[0]["IsLatest"] = True
            if self.uncertain:
                raise m.Error("uncertain result")
            return {"VersionId": version, "DeleteMarker": marker}
        response = {"Bucket" if op == "list-multipart-uploads" else "Name": TARGET["bucket"],
                    "Prefix": KEY, "IsTruncated": False}
        if op == "list-object-versions":
            response.update(Versions=copy.deepcopy(self.versions), DeleteMarkers=copy.deepcopy(self.markers))
        elif op == "list-objects-v2":
            response["Contents"] = copy.deepcopy(self.current)
        elif op == "list-multipart-uploads":
            response["Uploads"] = copy.deepcopy(self.uploads)
        else:
            raise AssertionError(op)
        return response

    def assert_exact(self, options):
        assert len(options) == 2 and options[0] == "--key=" + KEY and options[1].startswith("--version-id=")

    def deletes(self):
        return [options for op, options in self.calls if op == "delete-object"]


class VersionTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.journal = Path(directory.name)

    def plan(self, aws, version="v1", kind="version"):
        return m.make_plan(aws, SELECTION, DIGEST, KEY, version, kind)

    def test_stdin_plan_is_exact_digest_bound(self):
        plan = self.plan(Fake())
        raw = json.dumps(plan).encode("ascii")
        digest = hashlib.sha256(raw).hexdigest()
        with patch.object(m.sys, "stdin", io.TextIOWrapper(io.BytesIO(raw))):
            self.assertEqual(m.read_plan("-", digest), plan)
        with patch.object(m.sys, "stdin", io.TextIOWrapper(io.BytesIO(raw + b" "))):
            with self.assertRaises(m.Error):
                m.read_plan("-", digest)

    def test_single_version_removal_and_no_blind_replay(self):
        aws = Fake()
        plan = self.plan(aws)
        self.assertEqual(m.apply(aws, plan, self.journal)["status"], "selected_version_absent")
        self.assertEqual(aws.deletes(), [["--key="+KEY, "--version-id=v1"]])
        self.assertEqual(len(aws.versions), 1)
        self.assertEqual(len(aws.markers), 2)
        self.assertEqual(m.inspect(aws, plan)["status"], "selected_version_absent")
        with self.assertRaises(m.Error):
            m.apply(aws, plan, self.journal)
        self.assertEqual(len(aws.deletes()), 1)

    def test_markers_only_after_all_payload_versions(self):
        aws = Fake()
        with self.assertRaises(m.Error):
            self.plan(aws, "m2", "delete_marker")
        aws.versions = []
        plan = self.plan(aws, "m1", "delete_marker")
        report = m.apply(aws, plan, self.journal)
        self.assertEqual(report["status"], "selected_version_absent")
        self.assertTrue(aws.markers[0]["IsLatest"])
        self.assertFalse(report["finalization_authority"])

    def test_protection_current_upload_and_null_fail_closed(self):
        for field, value in (
            ("versioning", {"Status": "Suspended"}), ("versioning", {"Status": "Enabled", "MFADelete": "Enabled"}),
            ("lock", {"ObjectLockConfiguration": {"ObjectLockEnabled": "Enabled"}}),
            ("replication", {}), ("lifecycle", {}),
            ("current", [{"Key": KEY, "Size": 7}]),
            ("uploads", [{"Key": KEY, "UploadId": "u1", "Initiated": "now"}]),
            ("versions", [{"Key": KEY, "VersionId": "null", "IsLatest": False, "Size": 7}]),
        ):
            aws = Fake()
            setattr(aws, field, value)
            with self.assertRaises(m.Error):
                self.plan(aws)
            self.assertFalse(aws.deletes())
        aws = Fake()
        with self.assertRaises(m.Error):
            self.plan(aws, "null")

    def test_drift_and_uncertain_result(self):
        aws = Fake()
        plan = self.plan(aws)
        aws.versions.append({"Key": KEY, "VersionId": "new", "IsLatest": False, "Size": 9})
        with self.assertRaises(m.Error):
            m.apply(aws, plan, self.journal)
        self.assertFalse(aws.deletes())
        aws = Fake()
        plan = self.plan(aws)
        aws.uncertain = True
        with self.assertRaises(m.Error):
            m.apply(aws, plan, self.journal)
        self.assertEqual(m.inspect(aws, plan)["status"], "selected_version_absent")
        self.assertEqual(len(aws.deletes()), 1)

    def test_uncertain_before_effect_blocks_same_version_even_with_new_plan(self):
        aws = Fake()
        plan = self.plan(aws)
        original = aws.call

        def no_effect(op, options=(), absent=None):
            if op == "delete-object":
                aws.calls.append((op, list(options)))
                raise m.Error("uncertain before effect")
            return original(op, options, absent)

        with patch.object(aws, "call", side_effect=no_effect):
            with self.assertRaises(m.Error):
                m.apply(aws, plan, self.journal)
        self.assertEqual(m.inspect(aws, plan)["status"], "unchanged")
        aws.versions.append({"Key": KEY, "VersionId": "v3", "IsLatest": False, "Size": 5})
        revised = self.plan(aws)
        self.assertNotEqual(plan, revised)
        with self.assertRaisesRegex(m.Error, "already attempted"):
            m.apply(aws, revised, self.journal)
        self.assertEqual(len(aws.deletes()), 1)
        self.assertEqual(len(list(self.journal.glob("*.intent.json"))), 1)
        self.assertFalse(list(self.journal.glob("*.receipt.json")))

    def test_intent_is_exclusive_and_precedes_provider_call(self):
        aws = Fake()
        plan = self.plan(aws)
        original = aws.call

        def competing(op, options=(), absent=None):
            if op == "delete-object":
                self.assertEqual(len(list(self.journal.glob("*.intent.json"))), 1)
                with self.assertRaisesRegex(m.Error, "already attempted"):
                    m.apply(aws, plan, self.journal)
            return original(op, options, absent)

        with patch.object(aws, "call", side_effect=competing):
            m.apply(aws, plan, self.journal)
        self.assertEqual(len(aws.deletes()), 1)
        self.assertEqual(len(list(self.journal.glob("*.receipt.json"))), 1)

    def test_failed_intent_sync_never_calls_aws_delete(self):
        aws = Fake()
        plan = self.plan(aws)
        real_sync = m.os.fsync

        def sync(fd):
            if not m.stat.S_ISDIR(m.os.fstat(fd).st_mode):
                raise OSError("intent sync failed")
            return real_sync(fd)

        with patch.object(m.os, "fsync", side_effect=sync):
            with self.assertRaises(OSError):
                m.apply(aws, plan, self.journal)
        self.assertFalse(aws.deletes())
        with self.assertRaisesRegex(m.Error, "already attempted"):
            m.apply(aws, plan, self.journal)
        self.assertFalse(aws.deletes())

    def test_receipt_only_history_blocks_dispatch(self):
        aws = Fake()
        plan = self.plan(aws)
        stem = m._i._m._shared.digest(m.journal_identity(plan)).split(":", 1)[1]
        receipt = self.journal / (stem + ".receipt.json")
        receipt.touch(mode=0o600)
        with self.assertRaisesRegex(m.Error, "already attempted"):
            m.apply(aws, plan, self.journal)
        self.assertFalse(aws.deletes())
        self.assertFalse(list(self.journal.glob("*.intent.json")))

    def test_seal_exports_partial_and_receipt_only_history_and_blocks_new_effects(self):
        aws = Fake()
        plan = self.plan(aws)
        stem = m._i._m._shared.digest(m.journal_identity(plan)).split(":", 1)[1]
        other = "f" * 64
        for name, raw in ((stem + ".intent.json", b""),
                          (stem + ".receipt.json", b"{partial"),
                          (other + ".receipt.json", b"broken")):
            path = self.journal / name
            path.write_bytes(raw)
            path.chmod(0o600)
        exported = m.seal_journal(self.journal)
        self.assertEqual(exported, m.seal_journal(self.journal))
        self.assertEqual(len(exported["records"]), 3)
        self.assertEqual({row["identity_sha256"] for row in exported["records"]},
                         {"sha256:" + stem, "sha256:" + other})
        self.assertIn({"identity_sha256": "sha256:" + stem, "record": "intent",
                       "record_digest": "sha256:" + hashlib.sha256(b"").hexdigest(),
                       "size": 0}, exported["records"])
        with self.assertRaisesRegex(m.Error, "sealed"):
            m.apply(aws, self.plan(aws, "v2"), self.journal)
        self.assertFalse(aws.deletes())

    def test_seal_failure_is_fail_closed_and_preserves_records(self):
        aws = Fake()
        unknown = self.journal / "unexpected"
        unknown.touch(mode=0o600)
        with self.assertRaisesRegex(m.Error, "unexpected journal entry"):
            m.seal_journal(self.journal)
        self.assertTrue((self.journal / m.SEAL).exists())
        self.assertTrue(unknown.exists())
        with self.assertRaisesRegex(m.Error, "sealed"):
            m.apply(aws, self.plan(aws), self.journal)
        self.assertFalse(aws.deletes())

    def test_seal_rejects_symlink_and_concurrent_dispatch(self):
        fd = m.open_journal(self.journal)
        try:
            with self.assertRaisesRegex(m.Error, "journal busy"):
                m.seal_journal(self.journal)
        finally:
            m.os.close(fd)
        (self.journal / ("a" * 64 + ".intent.json")).symlink_to("/dev/null")
        with self.assertRaises(OSError):
            m.seal_journal(self.journal)
        self.assertTrue((self.journal / m.SEAL).exists())

    def test_invalid_journal_directory_refuses_delete(self):
        aws = Fake()
        plan = self.plan(aws)
        self.journal.chmod(0o755)
        with self.assertRaises(m.Error):
            m.apply(aws, plan, self.journal)
        self.assertFalse(aws.deletes())

    def test_access_denial_is_not_absent_lock(self):
        aws = Fake()
        original = aws.call
        def call(op, options=(), absent=None):
            if op == "get-object-lock-configuration":
                raise m.Error("denied")
            return original(op, options, absent)
        with patch.object(aws, "call", side_effect=call):
            with self.assertRaises(m.Error):
                self.plan(aws)
        self.assertFalse(aws.deletes())


if __name__ == "__main__":
    unittest.main()
