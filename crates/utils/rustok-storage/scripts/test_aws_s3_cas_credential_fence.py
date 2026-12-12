"""Offline contract regressions for the AWS S3 CAS fence operator tool."""
import copy
import importlib.util
import subprocess
import unittest
from pathlib import Path
from unittest.mock import patch

SCRIPT = Path(__file__).with_name("aws-s3-cas-credential-fence.py")
SPEC = importlib.util.spec_from_file_location("aws_s3_cas_fence", SCRIPT)
FENCE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(FENCE)


class FakeS3:
    def __init__(self, target, policy):
        self.target = target
        self.policy = copy.deepcopy(policy)
        self.writes = 0
        self.checks = 0
        self.fail_readback = False
        self.fail_preflight = False
        self.identities = {}
        self.role_reads = 0
        self.drift_after_write = False

    def get_role_identities(self, roles):
        self.role_reads += 1
        identities = copy.deepcopy(self.identities)
        if self.drift_after_write and self.writes:
            identities[roles[0]]["role_id"] = "AROA9999999999EXAMPLE"
        return identities

    def verify_preconditions(self):
        self.checks += 1
        if self.fail_preflight:
            raise FENCE.FenceError("unsafe bucket")

    def get_policy(self):
        return copy.deepcopy(self.policy)

    def put_policy(self, policy):
        self.writes += 1
        if not self.fail_readback:
            self.policy = copy.deepcopy(policy)


class FenceTests(unittest.TestCase):
    def setUp(self):
        self.target = {"bucket": "artifact-test-bucket", "owner": "123456789012", "region": "eu-west-1"}
        self.roles = ["arn:aws:iam::123456789012:role/rustok/generation"]
        self.identities = {self.roles[0]: {
            "role_id": "AROA1234567890EXAMPLE",
            "trust_policy": {"Version": "2012-10-17", "Statement": [{
                "Effect": "Allow", "Principal": {"Service": "ec2.amazonaws.com"},
                "Action": "sts:AssumeRole",
            }]},
        }}
        self.previous = {"Version": "2012-10-17", "Statement": [{
            "Sid": "Existing", "Effect": "Allow",
            "Principal": {"AWS": "arn:aws:iam::123456789012:role/media"},
            "Action": "s3:GetObject", "Resource": "arn:aws:s3:::artifact-test-bucket/media/*",
        }]}
        self.plan = FENCE.make_plan(self.target, "11111111-1111-4111-8111-111111111111",
                                    "sha256:" + "a" * 64, self.roles, self.previous, self.identities)
        self.hash = FENCE.digest(self.plan)

    def test_exact_scopes_deny_without_granting_rights(self):
        statements = self.plan["desired_policy"]["Statement"]
        self.assertEqual(statements[0], self.previous["Statement"][0])
        legacy, generation, config, identity = statements[1:]
        self.assertEqual(legacy["Resource"], "arn:aws:s3:::artifact-test-bucket/" + FENCE.LEGACY + "*")
        self.assertEqual(legacy["Principal"], "*")
        self.assertEqual(legacy["Effect"], "Deny")
        self.assertNotIn("s3:PutObject", legacy["NotAction"])
        self.assertNotIn("s3:DeleteObject", legacy["NotAction"])
        self.assertNotIn("Condition", legacy)
        self.assertEqual(generation["Resource"], "arn:aws:s3:::artifact-test-bucket/" + FENCE.GENERATION + "*")
        self.assertEqual(generation["Condition"], {"ArnNotEquals": {"aws:PrincipalArn": self.roles}})
        self.assertEqual(generation["Effect"], "Deny")
        self.assertEqual(identity["Effect"], "Deny")
        self.assertEqual(identity["Resource"], generation["Resource"])
        self.assertEqual(identity["Principal"], "*")
        self.assertEqual(identity["NotAction"], generation["NotAction"])
        self.assertEqual(identity["Condition"], {"StringNotLike": {
            "aws:userid": ["AROA1234567890EXAMPLE:*"]}})
        self.assertEqual(config["Resource"], "arn:aws:s3:::artifact-test-bucket")
        self.assertIn("s3:PutLifecycleConfiguration", config["Action"])
        self.assertIn("s3:PutReplicationConfiguration", config["Action"])
        self.assertEqual(FENCE.merge_policy(self.plan["desired_policy"], self.target, self.roles, self.identities),
                         self.plan["desired_policy"])

    def test_rejects_bad_target_roles_and_tampered_plan(self):
        for role in ["*", "arn:aws:iam::999999999999:role/generation",
                     "arn:aws:sts::123456789012:assumed-role/generation/session",
                     "arn:aws:iam::123456789012:root"]:
            with self.assertRaises(FENCE.FenceError):
                FENCE.validate_roles([role], self.target["owner"])
        for bucket in ["a", "foo--x-s3", "foo-s3alias", "a.b", "bad/*"]:
            with self.assertRaises(FENCE.FenceError):
                FENCE.validate_target(dict(self.target, bucket=bucket))
        tampered = copy.deepcopy(self.plan)
        tampered["desired_policy"]["Statement"][1]["Condition"] = {"Bool": {"aws:SecureTransport": "true"}}
        with self.assertRaises(FENCE.FenceError):
            FENCE.validate_plan(tampered, FENCE.digest(tampered))
        with self.assertRaises(FENCE.FenceError):
            FENCE.validate_plan(self.plan, "sha256:" + "b" * 64)
        with self.assertRaises(FENCE.FenceError):
            FENCE.parse_json('{"Statement":[],"Statement":[]}')

    def test_reserved_sid_collision_is_not_overwritten(self):
        previous = copy.deepcopy(self.previous)
        previous["Statement"].append({"Sid": FENCE.SIDS[0], "Effect": "Allow"})
        with self.assertRaises(FENCE.FenceError):
            FENCE.merge_policy(previous, self.target, self.roles, self.identities)

    def test_apply_requires_exclusive_admin_and_exact_live_predecessor(self):
        client = FakeS3(self.target, self.previous)
        client.identities = copy.deepcopy(self.identities)
        with self.assertRaises(FENCE.FenceError):
            FENCE.execute_plan(client, self.plan, self.hash, apply=True)
        with self.assertRaises(FENCE.FenceError):
            FENCE.execute_plan(client, self.plan, self.hash)
        self.assertEqual(client.writes, 0)
        client.policy = {"Version": "2012-10-17", "Statement": []}
        with self.assertRaises(FENCE.FenceError):
            FENCE.execute_plan(client, self.plan, self.hash, apply=True, exclusive=True)
        self.assertEqual(client.writes, 0)

    def test_apply_replay_and_inspect_do_not_certify_full_fence(self):
        client = FakeS3(self.target, self.previous)
        client.identities = copy.deepcopy(self.identities)
        result = FENCE.execute_plan(client, self.plan, self.hash, apply=True, exclusive=True)
        self.assertEqual(client.writes, 1)
        self.assertEqual(client.checks, 2)
        self.assertTrue(result["policy_readback_matches"])
        self.assertTrue(result["generation_role_identity_readback_matches"])
        self.assertEqual(client.role_reads, 2)
        self.assertEqual(result["generation_role_identities_digest"], FENCE.digest(self.identities))
        self.assertFalse(result["complete_credential_fence_verified"])
        self.assertFalse(result["external_quiescence_verified"])
        FENCE.execute_plan(client, self.plan, self.hash, apply=True, exclusive=True)
        FENCE.execute_plan(client, self.plan, self.hash)
        self.assertEqual(client.writes, 1)

    def test_preflight_readback_and_target_mismatch_fail_closed(self):
        client = FakeS3(self.target, self.previous)
        client.identities = copy.deepcopy(self.identities)
        client.fail_preflight = True
        with self.assertRaises(FENCE.FenceError):
            FENCE.execute_plan(client, self.plan, self.hash, apply=True, exclusive=True)
        self.assertEqual(client.writes, 0)
        client.fail_preflight = False
        client.fail_readback = True
        with self.assertRaises(FENCE.FenceError):
            FENCE.execute_plan(client, self.plan, self.hash, apply=True, exclusive=True)
        self.assertEqual(client.writes, 1)
        client.target = dict(self.target, owner="999999999999")
        with self.assertRaises(FENCE.FenceError):
            FENCE.execute_plan(client, self.plan, self.hash, apply=True, exclusive=True)
        self.assertEqual(client.writes, 1)

    def test_role_recreation_and_trust_drift_reject_before_write(self):
        for field, value in [
            ("role_id", "AROA9999999999EXAMPLE"),
            ("trust_policy", {"Statement": [{"Effect": "Allow", "Principal": "*"}]}),
        ]:
            client = FakeS3(self.target, self.previous)
            client.identities = copy.deepcopy(self.identities)
            client.identities[self.roles[0]][field] = value
            with self.assertRaises(FENCE.FenceError):
                FENCE.execute_plan(client, self.plan, self.hash, apply=True, exclusive=True)
            self.assertEqual(client.writes, 0)
        client = FakeS3(self.target, self.previous)
        client.identities = copy.deepcopy(self.identities)
        client.drift_after_write = True
        with self.assertRaises(FENCE.FenceError):
            FENCE.execute_plan(client, self.plan, self.hash, apply=True, exclusive=True)
        self.assertEqual(client.writes, 1)

    def test_rejects_unbound_identity_and_old_plan(self):
        for identities in [{}, {self.roles[0]: {"role_id": "*", "trust_policy": {}}}]:
            with self.assertRaises(FENCE.FenceError):
                FENCE.validate_role_identities(self.roles, identities)
        old = copy.deepcopy(self.plan)
        old["schema"] = "rustok-aws-s3-cas-fence-v1"
        del old["generation_role_identities"]
        with self.assertRaises(FENCE.FenceError):
            FENCE.validate_plan(old, FENCE.digest(old))

    def test_get_role_checks_exact_path_account_id_and_endpoint(self):
        client = FENCE.AwsS3(self.target, "reviewer")
        role = {"Arn": self.roles[0], "RoleId": self.identities[self.roles[0]]["role_id"],
                "AssumeRolePolicyDocument": self.identities[self.roles[0]]["trust_policy"]}
        payload = FENCE.canonical({"Role": role})
        with patch.object(FENCE.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, payload, b"")) as run:
            self.assertEqual(client.get_role_identities(self.roles), self.identities)
            args = run.call_args.args[0]
            self.assertIn("https://iam.amazonaws.com", args)
            self.assertEqual(args[args.index("--role-name") + 1], "generation")
            self.assertEqual(args[args.index("--profile") + 1], "reviewer")
        role["Arn"] = "arn:aws:iam::123456789012:role/other/generation"
        with patch.object(FENCE.subprocess, "run", return_value=subprocess.CompletedProcess(
                [], 0, FENCE.canonical({"Role": role}), b"")):
            with self.assertRaises(FENCE.FenceError):
                client.get_role_identities(self.roles)

    def test_provider_errors_not_absence_and_endpoint_pinned(self):
        client = FENCE.AwsS3(self.target)
        for stderr in [b"An error occurred (AccessDenied) when calling the GetBucketPolicy operation: denied",
                       b"network failure", b"unrelated NoSuchBucketPolicy",
                       b"An error occurred (NoSuchBucketPolicy) when calling the PutBucketPolicy operation: none"]:
            with patch.object(FENCE.subprocess, "run", return_value=subprocess.CompletedProcess([], 254, b"", stderr)):
                with self.assertRaises(FENCE.FenceError):
                    client.get_policy()
        missing = b"An error occurred (NoSuchBucketPolicy) when calling the GetBucketPolicy operation: none"
        with patch.object(FENCE.subprocess, "run", return_value=subprocess.CompletedProcess([], 254, b"", missing)) as run:
            self.assertIsNone(client.get_policy())
            args = run.call_args.args[0]
            self.assertIn("https://s3.eu-west-1.amazonaws.com", args)
            self.assertEqual(args[args.index("--expected-bucket-owner") + 1], self.target["owner"])
        with patch.object(FENCE.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, b"null", b"")):
            with self.assertRaises(FENCE.FenceError):
                client.get_policy()

    def test_policy_mutation_disables_automatic_cli_retries(self):
        client = FENCE.AwsS3(self.target)
        with patch.dict(FENCE.os.environ, {"AWS_MAX_ATTEMPTS": "9", "AWS_RETRY_MODE": "adaptive"}):
            with patch.object(FENCE.subprocess, "run", return_value=subprocess.CompletedProcess(
                    [], 0, b"", b"")) as run:
                client.put_policy(self.plan["desired_policy"])
                self.assertEqual(run.call_count, 1)
                env = run.call_args.kwargs["env"]
                self.assertEqual(env["AWS_MAX_ATTEMPTS"], "1")
                self.assertEqual(env["AWS_RETRY_MODE"], "standard")
            with patch.object(FENCE.subprocess, "run", side_effect=subprocess.TimeoutExpired("aws", 90)) as run:
                with self.assertRaises(FENCE.FenceError):
                    client.put_policy(self.plan["desired_policy"])
                self.assertEqual(run.call_count, 1)

    def test_lifecycle_and_replication_are_not_ignored(self):
        client = FENCE.AwsS3(self.target)
        location = {"LocationConstraint": self.target["region"]}
        ownership = {"OwnershipControls": {"Rules": [{"ObjectOwnership": "BucketOwnerEnforced"}]}}
        for values in [
            [location, {"OwnershipControls": {"Rules": [{"ObjectOwnership": "ObjectWriter"}]}}],
            [location, ownership, {"Rules": [{"Status": "Enabled"}]}],
            [location, ownership, None, {"ReplicationConfiguration": {"Rules": []}}],
        ]:
            with patch.object(client, "call", side_effect=values):
                with self.assertRaises(FENCE.FenceError):
                    client.verify_preconditions()
        with patch.object(client, "call", side_effect=[location, ownership, None, None]):
            client.verify_preconditions()


if __name__ == "__main__":
    unittest.main()
