"""Offline regressions; no AWS requests."""
import copy
import importlib.util
from pathlib import Path
import unittest

_SPEC = importlib.util.spec_from_file_location(
    "restore_fence", Path(__file__).with_name("aws-s3-restore-writer-fence.py"))
m = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(m)
IDS = [f"00000000-0000-4000-8000-{i:012x}" for i in range(1, 8)]
TARGET = {"bucket": "restore-test-bucket", "owner": "123456789012", "region": "eu-west-1"}
ROLE = "arn:aws:iam::123456789012:role/restore-cleanup"
IDENTITY = {"role_id": "AROA1234567890EXAMPLE",
            "trust_policy": {"Statement": [{"Effect": "Allow", "Principal": {"Service": "ec2.amazonaws.com"},
                                            "Action": "sts:AssumeRole"}]}}
SELECTION = dict(zip(m._i.UUID_FIELDS, IDS), schema=m._i.SCHEMA, target=TARGET,
                 target_keys=[], inventory_digest="sha256:" + "a"*64,
                 evidence_digest="sha256:" + "b"*64, deployment_digest="sha256:" + "c"*64)


class Fake:
    target = TARGET

    def __init__(self):
        self.policy = None
        self.writes = 0
        self.identity = copy.deepcopy(IDENTITY)
        self.versioning = {"Status": "Enabled"}
        self.lock = None
        self.drift = False

    def verify_preconditions(self):
        pass

    def call(self, operation, *, absent=None):
        if operation == "get-bucket-versioning":
            return self.versioning
        if operation == "get-object-lock-configuration":
            return self.lock
        raise AssertionError(operation)

    def get_role_identities(self, roles):
        return {ROLE: copy.deepcopy(self.identity)}

    def get_policy(self):
        return copy.deepcopy(self.policy)

    def put_policy(self, policy):
        self.writes += 1
        self.policy = copy.deepcopy(policy)
        if self.drift:
            self.identity["role_id"] = "AROA9999999999EXAMPLE"


class FenceTests(unittest.TestCase):
    def plan(self, previous=None, selection=SELECTION, identity=IDENTITY):
        return m.make_plan(selection, "a"*64, ROLE, identity, previous)

    def apply(self, client, plan):
        return m.execute(client, plan, m._shared.digest(plan), apply=True, exclusive=True)

    def test_no_writer_exception_including_cleanup_role(self):
        plan = self.plan()
        write, arn, role_id, config = plan["desired_policy"]["Statement"]
        self.assertEqual(write["Resource"], "arn:aws:s3:::restore-test-bucket/" + m.namespace(SELECTION) + "*")
        self.assertNotIn("Condition", write)
        for action in ("s3:PutObject", "s3:ReplicateObject", "s3:RestoreObject", "s3:PutObjectAcl"):
            self.assertNotIn(action, write["NotAction"])
        self.assertEqual(arn["Action"], m.CLEANUP_ACTIONS)
        self.assertEqual(role_id["Action"], m.CLEANUP_ACTIONS)
        self.assertEqual(arn["Condition"], {"ArnNotEquals": {"aws:PrincipalArn": ROLE}})
        self.assertEqual(role_id["Condition"], {"StringNotLike": {"aws:userid": IDENTITY["role_id"] + ":*"}})
        self.assertIn("s3:PutBucketVersioning", config["Action"])
        self.assertTrue(all(s["Effect"] == "Deny" for s in plan["desired_policy"]["Statement"]))

    def test_preserve_other_policy_and_refuse_same_namespace_role_replacement(self):
        previous = {"Version": "2012-10-17", "Statement": [
            {"Sid": "Existing", "Effect": "Deny", "Principal": "*", "Action": "s3:GetObject",
             "Resource": "arn:aws:s3:::restore-test-bucket/other/*"}]}
        plan = self.plan(previous)
        self.assertEqual(plan["desired_policy"]["Statement"][0], previous["Statement"][0])
        identity = dict(IDENTITY, role_id="AROA9999999999EXAMPLE")
        with self.assertRaises(m.Error):
            self.plan(plan["desired_policy"], identity=identity)
        other = dict(SELECTION, namespace_instance_id="00000000-0000-4000-8000-000000000099")
        next_plan = self.plan(plan["desired_policy"], selection=other)
        self.assertEqual(len(next_plan["desired_policy"]["Statement"]), 8)

    def test_apply_inspect_replay_and_drift(self):
        client = Fake()
        plan = self.plan()
        with self.assertRaises(m.Error):
            m.execute(client, plan, m._shared.digest(plan), apply=True)
        with self.assertRaises(m.Error):
            m.execute(client, plan, m._shared.digest(plan))
        self.assertEqual(client.writes, 0)
        report = self.apply(client, plan)
        self.assertTrue(report["policy_readback_matches"])
        self.assertFalse(report["external_quiescence_proven"])
        self.assertFalse(report["finalization_authority"])
        self.apply(client, plan)
        m.execute(client, plan, m._shared.digest(plan))
        self.assertEqual(client.writes, 1)
        client.policy = {"Version": "2012-10-17", "Statement": []}
        with self.assertRaises(m.Error):
            self.apply(client, plan)
        self.assertEqual(client.writes, 1)

    def test_role_and_protection_drift_fail_closed(self):
        plan = self.plan()
        for field, value in (("versioning", {"Status": "Suspended"}), ("lock", {}),
                             ("identity", dict(IDENTITY, role_id="AROA9999999999EXAMPLE"))):
            client = Fake()
            setattr(client, field, value)
            with self.assertRaises(m.Error):
                self.apply(client, plan)
            self.assertEqual(client.writes, 0)
        client = Fake()
        client.drift = True
        with self.assertRaises(m.Error):
            self.apply(client, plan)
        self.assertEqual(client.writes, 1)

    def test_tampered_policy_and_foreign_role_rejected(self):
        plan = self.plan()
        plan["desired_policy"]["Statement"][0]["NotAction"].append("s3:PutObject")
        with self.assertRaises(m.Error):
            self.apply(Fake(), plan)
        with self.assertRaises(m.Error):
            m.make_plan(SELECTION, "a"*64, ROLE.replace(TARGET["owner"], "999999999999"), IDENTITY, None)


if __name__ == "__main__":
    unittest.main()
