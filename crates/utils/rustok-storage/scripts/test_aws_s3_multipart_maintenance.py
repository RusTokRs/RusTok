"""Offline multipart maintenance regressions; never call a live provider."""
import copy
import importlib.util
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("multipart", Path(__file__).with_name("aws-s3-multipart-maintenance.py"))
m = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(m)
PREFIX = "media/objects/tenants/"
KEY = PREFIX + "example/asset.png"
ID = "upload-1"
TARGET = {"bucket": "storage-test-bucket", "owner": "123456789012", "region": "eu-west-1"}
ROW = {"Key": KEY, "UploadId": ID, "Initiated": "2026-01-01T00:00:00Z"}
PART = {"PartNumber": 1, "Size": 10, "ETag": '"part"', "LastModified": "2026-01-01T00:00:00Z"}


class Fake:
    target = TARGET

    def __init__(self):
        self.uploads = [copy.deepcopy(ROW), dict(ROW, UploadId="another")]
        self.parts = [copy.deepcopy(PART)]
        self.calls = []
        self.leave_parts = False

    def call(self, operation, options=(), absent=None):
        self.calls.append((operation, list(options)))
        if operation == "list-multipart-uploads":
            return {"Bucket": TARGET["bucket"], "Prefix": PREFIX, "Uploads": copy.deepcopy(self.uploads), "IsTruncated": False}
        if operation == "list-parts":
            if not any(row["UploadId"] == ID for row in self.uploads) and not self.leave_parts:
                return None
            return {"Bucket": TARGET["bucket"], "Key": KEY, "UploadId": ID, "Parts": copy.deepcopy(self.parts), "IsTruncated": False}
        if operation == "get-bucket-lifecycle-configuration":
            return None
        if operation == "get-bucket-versioning":
            return {"Status": "Enabled"}
        if operation == "abort-multipart-upload":
            self.uploads = [row for row in self.uploads if row["UploadId"] != ID]
            return None
        raise AssertionError(operation)


class MultipartTests(unittest.TestCase):
    def test_reviewed_abort_preserves_same_key_neighbor_upload(self):
        aws = Fake()
        plan = m.make_plan(aws, PREFIX, KEY, ID)
        self.assertEqual(plan["parts"][0]["size"], 10)
        self.assertTrue(m.apply(aws, plan)["absence_observed"])
        self.assertFalse(m.inspect(aws, plan)["physical_reclamation_proven"])
        self.assertEqual(aws.uploads[0]["UploadId"], "another")
        self.assertEqual([call for call in aws.calls if call[0].startswith("abort")],
                         [("abort-multipart-upload", ["--key=" + KEY, "--upload-id=" + ID])])
        with self.assertRaises(m.Error):
            m.apply(aws, plan)

    def test_part_drift_refuses_abort(self):
        aws = Fake()
        plan = m.make_plan(aws, PREFIX, KEY, ID)
        aws.parts[0]["Size"] = 11
        with self.assertRaises(m.Error):
            m.apply(aws, plan)
        self.assertFalse(any(op == "abort-multipart-upload" for op, _ in aws.calls))

    def test_remaining_parts_not_reported_as_success(self):
        aws = Fake()
        plan = m.make_plan(aws, PREFIX, KEY, ID)
        aws.leave_parts = True
        with self.assertRaises(m.Error):
            m.apply(aws, plan)
        self.assertFalse(m.inspect(aws, plan)["absence_observed"])

    def test_empty_but_successful_list_parts_is_not_absence(self):
        aws = Fake()
        plan = m.make_plan(aws, PREFIX, KEY, ID)
        aws.uploads = []
        aws.parts = []
        aws.leave_parts = True
        self.assertFalse(m.inspect(aws, plan)["absence_observed"])

    def test_service_pagination_and_cycle_rejection(self):
        aws = Fake()
        page = {"Bucket": TARGET["bucket"], "Prefix": PREFIX, "Uploads": [ROW], "IsTruncated": True, "NextKeyMarker": KEY, "NextUploadIdMarker": ID}
        with patch.object(aws, "call", side_effect=[page, {"Bucket": TARGET["bucket"], "Prefix": PREFIX, "Uploads": [dict(ROW, UploadId="another")], "IsTruncated": False}]) as call:
            self.assertEqual(len(m.list_uploads(aws, PREFIX)), 2)
            self.assertIn("--key-marker=" + KEY, call.call_args_list[1].args[1])
            self.assertIn("--upload-id-marker=" + ID, call.call_args_list[1].args[1])
        with patch.object(aws, "call", return_value=page):
            with self.assertRaises(m.Error):
                m.list_uploads(aws, PREFIX)

    def test_wrong_response_identity_and_disappearance_during_empty_page(self):
        aws = Fake()
        with patch.object(aws, "call", return_value={
            "Bucket": TARGET["bucket"], "Key": KEY, "UploadId": "another",
            "Parts": [], "IsTruncated": False,
        }):
            with self.assertRaises(m.Error):
                m.list_parts(aws, KEY, ID)
        page = {"Bucket": TARGET["bucket"], "Key": KEY, "UploadId": ID,
                "Parts": [], "IsTruncated": True, "NextPartNumberMarker": 1}
        with patch.object(aws, "call", side_effect=[page, None]):
            with self.assertRaises(m.Error):
                m.list_parts(aws, KEY, ID)

    def test_scope_and_error_codes(self):
        aws = Fake()
        with self.assertRaises(m.Error):
            m.list_uploads(aws, "media/")
        aws.uploads[0]["Key"] = "another/objects/platform/item"
        with self.assertRaises(m.Error):
            m.list_uploads(aws, PREFIX)
        client = m.Aws(TARGET, None)
        denied = subprocess.CompletedProcess([], 1, b"", b"An error occurred (AccessDenied) when calling the ListParts operation:")
        with patch.object(m.subprocess, "run", return_value=denied):
            with self.assertRaises(m.Error):
                m.list_parts(client, KEY, ID)
        missing = subprocess.CompletedProcess([], 1, b"", b"An error occurred (NoSuchUpload) when calling the ListParts operation:")
        with patch.object(m.subprocess, "run", return_value=missing):
            self.assertIsNone(m.list_parts(client, KEY, ID))
        success = subprocess.CompletedProcess([], 0, b"", b"")
        with patch.object(m.subprocess, "run", return_value=success) as run:
            client.call("abort-multipart-upload", ["--key=" + KEY, "--upload-id=" + ID])
            self.assertEqual(run.call_args.kwargs["env"]["AWS_MAX_ATTEMPTS"], "1")
            self.assertIn("--expected-bucket-owner", run.call_args.args[0])


if __name__ == "__main__":
    unittest.main()
