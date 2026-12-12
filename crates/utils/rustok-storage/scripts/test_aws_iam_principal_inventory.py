"""Offline regressions for the independent IAM account observation."""
import copy
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location(
    "iam_observation", Path(__file__).with_name("aws-iam-principal-inventory.py"))
OBS = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(OBS)
ACCOUNT = "123456789012"
ROLE_ID = "AROAABCDEFGHIJKLMNOP"
ROLE_NAME = "reviewer"
DEPLOYMENT = "11111111-1111-4111-8111-111111111111"
POLICY_ARN = f"arn:aws:iam::{ACCOUNT}:policy/read"
DOCUMENT = {"Version": "2012-10-17", "Statement": [
    {"Effect": "Allow", "Action": "iam:GetAccountAuthorizationDetails", "Resource": "*"}]}
ROLE = {"RoleId": ROLE_ID, "RoleName": ROLE_NAME,
        "Arn": f"arn:aws:iam::{ACCOUNT}:role/reviewer",
        "AssumeRolePolicyDocument": DOCUMENT,
        "AttachedManagedPolicies": [{"PolicyArn": POLICY_ARN}]}
POLICY = {"Arn": POLICY_ARN, "PolicyId": "ANPAABCDEFGHIJKLMNOP",
          "DefaultVersionId": "v1",
          "PolicyVersionList": [{"VersionId": "v1", "IsDefaultVersion": True, "Document": DOCUMENT}]}
PAGES = [{"RoleDetailList": [ROLE], "IsTruncated": True, "Marker": "next"},
         {"Policies": [POLICY], "IsTruncated": False}]
CALLER = {"Account": ACCOUNT, "UserId": ROLE_ID + ":session",
          "Arn": f"arn:aws:sts::{ACCOUNT}:assumed-role/reviewer/session"}


class Reader:
    def __init__(self, pages, callers=None):
        self.pages = iter(copy.deepcopy(pages))
        self.callers = iter(copy.deepcopy(callers or [CALLER, CALLER]))
        self.parameters = []

    def call(self, service, operation, parameters=None):
        if (service, operation) == ("sts", "get-caller-identity"):
            return next(self.callers)
        if (service, operation) != ("iam", "get-account-authorization-details"):
            raise AssertionError("unexpected provider call")
        self.parameters.append(parameters)
        return next(self.pages)


class InventoryTests(unittest.TestCase):
    def collect(self, reader):
        return OBS.parse_json(OBS.collect(reader, DEPLOYMENT, ACCOUNT, ROLE_ID, ROLE_NAME))

    def test_complete_paginated_observation_has_no_admission_authority(self):
        reader = Reader(PAGES + PAGES)
        result = self.collect(reader)
        self.assertEqual(reader.parameters, [{"MaxItems": 100},
            {"MaxItems": 100, "Marker": "next"}] * 2)
        self.assertEqual(result["page_counts"], [2, 2])
        self.assertEqual(result["inventory_digest"], OBS.digest(OBS.canonical(result["inventory"])))
        for flag in ("historical_completeness_proven", "effective_permissions_proven",
                     "prior_sessions_revoked", "exclusive_administration_proven",
                     "external_quiescence_proven", "admission_authority"):
            self.assertIs(result[flag], False)

    def test_duplicate_or_missing_marker_and_incomplete_policy_fail_closed(self):
        for pages in [
            [dict(PAGES[0], Marker="")],
            [PAGES[0], PAGES[0]],
            [dict(PAGES[0], IsTruncated=False, Marker=None)],
            [{"RoleDetailList": [ROLE, ROLE], "IsTruncated": False}],
            [{"RoleDetailList": [ROLE]}],
        ]:
            with self.subTest(pages=pages), self.assertRaises(OBS.ObservationError):
                self.collect(Reader(pages))

    def test_drift_or_different_reviewer_rejected(self):
        changed = copy.deepcopy(PAGES)
        changed[1]["Policies"][0]["PolicyVersionList"][0]["Document"]["Statement"][0]["Action"] = "*"
        with self.assertRaises(OBS.ObservationError):
            self.collect(Reader(PAGES + changed))
        with self.assertRaises(OBS.ObservationError):
            self.collect(Reader(PAGES + PAGES, [CALLER, dict(CALLER, Account="999999999999")]))

    def test_weak_or_ambient_credentials_not_accepted(self):
        source = {"AWS_ACCESS_KEY_ID": "ASIAFIXTURE", "AWS_SECRET_ACCESS_KEY": "fixture",
                  "AWS_SESSION_TOKEN": "fixture", "AWS_PROFILE": "untrusted",
                  "AWS_ENDPOINT_URL": "https://invalid", "HTTPS_PROXY": "https://invalid"}
        env = OBS.reviewer_environment(source)
        self.assertNotIn("AWS_PROFILE", env)
        self.assertNotIn("AWS_ENDPOINT_URL", env)
        self.assertNotIn("HTTPS_PROXY", env)
        for value in ("AKIAFIXTURE", "", "ASIA\nfixture"):
            with self.assertRaises(OBS.ObservationError):
                OBS.reviewer_environment(dict(source, AWS_ACCESS_KEY_ID=value))

    def test_json_duplicate_and_limits(self):
        with self.assertRaises(OBS.ObservationError):
            OBS.parse_json(b'{"IsTruncated":true,"IsTruncated":false}')
        with patch.object(OBS, "MAX_PAGES", 1), self.assertRaises(OBS.ObservationError):
            self.collect(Reader(PAGES))
        with patch.object(OBS, "MAX_ITEMS", 1), self.assertRaises(OBS.ObservationError):
            self.collect(Reader(PAGES))


if __name__ == "__main__":
    unittest.main()
