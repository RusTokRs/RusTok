"""Offline exact restore inventory regressions; no real AWS operations."""
import copy
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("inspect_restore", Path(__file__).with_name("aws-s3-restore-cleanup-inspect.py"))
m = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(m)

IDS = [f"00000000-0000-4000-8000-{i:012x}" for i in range(1, 8)]
TARGET = {"bucket": "restore-test-bucket", "owner": "123456789012", "region": "eu-west-1"}
KEY = ("module-artifact-data/objects/tenants/" + IDS[0] + "/owners/" + IDS[1]
       + "/instances/" + IDS[2] + "/2026/12/12/07/" + IDS[6] + ".restore")
SELECTION = dict(zip(m.UUID_FIELDS, IDS), schema=m.SCHEMA, target=TARGET, target_keys=[KEY],
                 inventory_digest="sha256:" + "a"*64, evidence_digest="sha256:" + "b"*64,
                 deployment_digest="sha256:" + "c"*64)


class Fake:
    target = TARGET

    def __init__(self, rows=None):
        self.rows = rows or {}
        self.calls = []

    def call(self, operation, options=(), absent=None):
        self.calls.append((operation, list(options)))
        if operation == "get-bucket-versioning":
            return {"Status": "Enabled"}
        if operation == "get-bucket-lifecycle-configuration":
            return None
        prefix = next(x[len("--prefix="):] for x in options if x.startswith("--prefix="))
        assert "--no-paginate" in options
        field = "Bucket" if operation == "list-multipart-uploads" else "Name"
        return {field: TARGET["bucket"], "Prefix": prefix, "IsTruncated": False,
                **copy.deepcopy(self.rows.get(operation, {}))}


class RestoreInspectTests(unittest.TestCase):
    def test_exact_key_versions_markers_and_uploads_not_prefix_neighbors(self):
        aws = Fake({
            "list-object-versions": {
                "Versions": [{"Key": KEY, "VersionId": "null", "IsLatest": False, "Size": 1},
                             {"Key": KEY+"-neighbor", "VersionId": "v2", "IsLatest": True, "Size": 9}],
                "DeleteMarkers": [{"Key": KEY, "VersionId": "marker", "IsLatest": True}]},
            "list-multipart-uploads": {"Uploads": [{"Key": KEY, "UploadId": "upload", "Initiated": "2026-12-12"}]},
        })
        report = m.inspect(aws, SELECTION, "a"*64)
        self.assertEqual(report["counts"], {"versions": 1, "delete_markers": 1, "uploads": 1, "current_objects": 0})
        self.assertFalse(report["all_listings_empty"])
        self.assertFalse(report["finalization_authority"])
        self.assertNotIn("neighbor", json.dumps(report))

    def test_empty_is_observation_not_authority(self):
        aws = Fake()
        report = m.inspect(aws, SELECTION, "a"*64)
        self.assertTrue(report["all_listings_empty"])
        self.assertEqual(report["pages"], 6)
        for flag in ("atomic_snapshot", "external_quiescence_proven", "deployment_identity_proven",
                     "physical_reclamation_proven", "finalization_authority"):
            self.assertFalse(report[flag])
        self.assertTrue(all(op.startswith(("list-", "get-")) for op, _ in aws.calls))

    def test_selection_digest_scope_date_shard_and_duplicates(self):
        for keys in ([KEY, KEY], [KEY.replace("/07/", "/ff/")], [KEY.replace("/12/12/", "/02/30/")],
                     [KEY.replace(".restore", ".snapshot")], [KEY.replace(IDS[0], IDS[1])]):
            with self.assertRaises(m.Error):
                m.validate_selection(dict(SELECTION, target_keys=keys))
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "selection.json"
            raw = json.dumps(SELECTION).encode()
            path.write_bytes(raw)
            self.assertEqual(m.read_selection(path, hashlib.sha256(raw).hexdigest()), SELECTION)
            with self.assertRaises(m.Error):
                m.read_selection(path, "0"*64)

    def test_versions_pagination_combines_both_collections_and_rejects_cycle(self):
        aws = Fake()
        page = {"Name": TARGET["bucket"], "Prefix": KEY, "IsTruncated": True,
                "Versions": [{"Key": KEY, "VersionId": "v1", "IsLatest": False, "Size": 1}],
                "NextKeyMarker": KEY, "NextVersionIdMarker": "v1"}
        last = {"Name": TARGET["bucket"], "Prefix": KEY, "IsTruncated": False,
                "DeleteMarkers": [{"Key": KEY, "VersionId": "v2", "IsLatest": True}]}
        from unittest.mock import patch
        args = (aws, KEY, "list-object-versions", ("Versions", "DeleteMarkers"),
                (("NextKeyMarker", "--key-marker"), ("NextVersionIdMarker", "--version-id-marker")),
                "--max-keys=100", "Name")
        with patch.object(aws, "call", side_effect=[page, last]) as call:
            rows = m.exact_rows(*args, m.Budget())
            self.assertEqual(len(rows["Versions"]), 1)
            self.assertEqual(len(rows["DeleteMarkers"]), 1)
            self.assertIn("--version-id-marker=v1", call.call_args_list[1].args[1])
        with patch.object(aws, "call", return_value=page):
            with self.assertRaises(m.Error):
                m.exact_rows(*args, m.Budget())

    def test_drift_denial_and_wrong_response_fail_closed(self):
        aws = Fake()
        original = aws.call
        def drift(op, options=(), absent=None):
            result = original(op, options, absent)
            if op == "list-objects-v2" and sum(x[0] == op for x in aws.calls) == 2:
                result["Contents"] = [{"Key": KEY, "Size": 1}]
            return result
        aws.call = drift
        with self.assertRaises(m.Error):
            m.inspect(aws, SELECTION, "a"*64)
        aws = Fake({"list-object-versions": {"Name": "different-bucket"}})
        with self.assertRaises(m.Error):
            m.inspect(aws, SELECTION, "a"*64)
        aws = Fake({"list-object-versions": {"Versions": [{"Key": "other", "VersionId": "v", "IsLatest": True, "Size": 1}]}})
        with self.assertRaises(m.Error):
            m.inspect(aws, SELECTION, "a"*64)


if __name__ == "__main__":
    unittest.main()
