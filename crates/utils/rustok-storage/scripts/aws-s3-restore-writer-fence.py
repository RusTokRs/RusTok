#!/usr/bin/env python3
"""Permanent write denial for an abandoned restore namespace (AWS operator tool).

No grants, IAM credential issuance, deletion, rollback or completion authority.
Requires independently authenticated owner abandonment and exclusive policy admin.
"""
import argparse
import copy
import importlib.util
import json
from pathlib import Path
import re
import sys

_SPEC = importlib.util.spec_from_file_location(
    "restore_inspect", Path(__file__).with_name("aws-s3-restore-cleanup-inspect.py")
)
_i = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_i)
_shared = _i._m._shared
Error = _shared.FenceError
SCHEMA = "rustok-aws-s3-restore-fence-v1"
CLEANUP_ACTIONS = ["s3:DeleteObject", "s3:DeleteObjectVersion", "s3:AbortMultipartUpload"]
READ_ACTIONS = _shared.READ_ACTIONS + ["s3:ListMultipartUploadParts"]
CONFIG_ACTIONS = ["s3:PutLifecycleConfiguration", "s3:PutReplicationConfiguration",
                  "s3:PutBucketOwnershipControls", "s3:PutBucketVersioning",
                  "s3:PutBucketObjectLockConfiguration"]


def namespace(selection):
    _i.validate_selection(selection)
    return ("module-artifact-data/objects/tenants/" + selection["tenant_id"]
            + "/owners/" + selection["data_owner_id"]
            + "/instances/" + selection["namespace_instance_id"] + "/")


def statements(selection, role, identity):
    prefix = namespace(selection)
    target = selection["target"]
    _shared.validate_roles([role], target["owner"])
    _shared.validate_role_identities([role], {role: identity})
    bucket = "arn:aws:s3:::" + target["bucket"]
    resource = bucket + "/" + prefix + "*"
    # Stable across cancellation evidence, plan revisions and role recreation.
    sid = "RusTokRestore" + _shared.digest(prefix).split(":", 1)[1]
    return [
        {"Sid": sid + "WriteDeny", "Effect": "Deny", "Principal": "*",
         "NotAction": READ_ACTIONS + CLEANUP_ACTIONS, "Resource": resource},
        {"Sid": sid + "CleanupArnDeny", "Effect": "Deny", "Principal": "*",
         "Action": CLEANUP_ACTIONS[:], "Resource": resource,
         "Condition": {"ArnNotEquals": {"aws:PrincipalArn": role}}},
        {"Sid": sid + "CleanupIdDeny", "Effect": "Deny", "Principal": "*",
         "Action": CLEANUP_ACTIONS[:], "Resource": resource,
         "Condition": {"StringNotLike": {"aws:userid": identity["role_id"] + ":*"}}},
        {"Sid": "RusTokRestoreBucketConfigurationDeny", "Effect": "Deny", "Principal": "*",
         "Action": CONFIG_ACTIONS[:], "Resource": bucket},
    ]


def make_plan(selection, selection_sha256, role, identity, previous):
    if not isinstance(selection_sha256, str) or not re.fullmatch(r"[0-9a-f]{64}", selection_sha256):
        raise Error("reviewed selection SHA-256 required")
    desired = _shared.merge_denies(previous, statements(selection, role, identity))
    plan = {"schema": SCHEMA, "selection": copy.deepcopy(selection),
            "selection_sha256": selection_sha256, "cleanup_role": role,
            "cleanup_identity": copy.deepcopy(identity), "previous_policy": copy.deepcopy(previous),
            "desired_policy": desired}
    if len(_shared.canonical(plan)) > _shared.MAX_PLAN_BYTES:
        raise Error("restore fence plan exceeds size bound")
    return plan


def validate_plan(plan, digest):
    if not isinstance(plan, dict) or set(plan) != {
        "schema", "selection", "selection_sha256", "cleanup_role",
        "cleanup_identity", "previous_policy", "desired_policy"
    }:
        raise Error("invalid restore fence plan")
    expected = make_plan(plan["selection"], plan["selection_sha256"], plan["cleanup_role"],
                         plan["cleanup_identity"], plan["previous_policy"])
    if expected != plan or _shared.digest(plan) != digest:
        raise Error("restore fence plan content or commitment mismatch")


def preflight(client):
    client.verify_preconditions()
    versioning = client.call("get-bucket-versioning")
    if (not isinstance(versioning, dict) or versioning.get("Status") != "Enabled"
            or versioning.get("MFADelete", "Disabled") != "Disabled"):
        raise Error("versioning must be enabled and MFA Delete disabled")
    if client.call("get-object-lock-configuration",
                   absent="ObjectLockConfigurationNotFoundError") is not None:
        raise Error("protected bucket is outside this maintenance contract")


def verify_role(client, plan):
    role = plan["cleanup_role"]
    if client.get_role_identities([role]) != {role: plan["cleanup_identity"]}:
        raise Error("cleanup IAM role identity or trust drift")


def execute(client, plan, digest, *, apply=False, exclusive=False):
    validate_plan(plan, digest)
    if client.target != plan["selection"]["target"]:
        raise Error("AWS target differs from reviewed selection")
    if apply and not exclusive:
        raise Error("exclusive bucket policy administration required")
    preflight(client)
    verify_role(client, plan)
    current = client.get_policy()
    desired = plan["desired_policy"]
    if current != desired:
        if not apply or current != plan["previous_policy"]:
            raise Error("bucket policy not at reviewed predecessor or desired state")
        client.put_policy(desired)
    preflight(client)
    verify_role(client, plan)
    if client.get_policy() != desired:
        raise Error("restore fence policy readback mismatch")
    return {"schema": "rustok-aws-s3-restore-fence-observation-v1",
            "target": client.target, "selection_sha256": plan["selection_sha256"],
            "namespace": namespace(plan["selection"]), "plan_digest": digest,
            "policy_digest": _shared.digest(desired),
            "cleanup_identity_digest": _shared.digest(plan["cleanup_identity"]),
            "policy_readback_matches": True, "external_quiescence_proven": False,
            "credential_issuance_fenced": False, "finalization_authority": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile")
    commands = parser.add_subparsers(dest="command", required=True)
    cmd = commands.add_parser("plan")
    cmd.add_argument("--selection", required=True)
    cmd.add_argument("--confirm-selection-sha256", required=True)
    cmd.add_argument("--cleanup-role", required=True)
    for action in ("apply", "inspect"):
        cmd = commands.add_parser(action)
        cmd.add_argument("--plan", type=Path, required=True)
        cmd.add_argument("--confirm-plan-sha256", required=True)
        if action == "apply":
            cmd.add_argument("--exclusive-policy-admin", action="store_true", required=True)
            cmd.add_argument("--owner-approved-namespace-abandonment", action="store_true", required=True)
    args = parser.parse_args()
    try:
        if args.command == "plan":
            selection = _i.read_selection(args.selection, args.confirm_selection_sha256)
            client = _shared.AwsS3(selection["target"], args.profile)
            _shared.validate_roles([args.cleanup_role], client.target["owner"])
            preflight(client)
            identities = client.get_role_identities([args.cleanup_role])
            report = make_plan(selection, args.confirm_selection_sha256, args.cleanup_role,
                               identities[args.cleanup_role], client.get_policy())
            print("Plan SHA-256: " + _shared.digest(report), file=sys.stderr)
        else:
            plan = _shared.read_plan(args.plan)
            validate_plan(plan, args.confirm_plan_sha256)
            client = _shared.AwsS3(plan["selection"]["target"], args.profile)
            report = execute(client, plan, args.confirm_plan_sha256,
                             apply=args.command == "apply",
                             exclusive=getattr(args, "exclusive_policy_admin", False))
        print(json.dumps(report, sort_keys=True, indent=2))
        return 0
    except (Error, OSError, ValueError, TypeError, KeyError, AttributeError) as exc:
        print(f"{args.command} failed: {exc}; preserve plan and inspect; no automatic rollback",
              file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
