#!/usr/bin/env python3
"""Explicit AWS S3 general-purpose bucket cutover policy tool.

No database mutation, credential issuance/revocation, automatic rollback,
or proof of fleet quiescence. Requires AWS CLI v2 and exclusive policy
administration by the operator. Never run from a serving application.
"""
import argparse
import copy
import datetime
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path
from urllib.parse import unquote

LEGACY = "module-artifact/objects/platform/sha256/"
GENERATION = "module-artifact/objects/platform/generations/"
READ_ACTIONS = [
    "s3:GetObject", "s3:GetObjectVersion", "s3:GetObjectAttributes",
    "s3:GetObjectTagging", "s3:GetObjectVersionTagging", "s3:GetObjectVersionAttributes",
]
SIDS = ("RusTokLegacyCasMutationDeny", "RusTokGenerationCasWriterDeny",
        "RusTokCasBucketConfigurationDeny", "RusTokGenerationCasRoleIdentityDeny")
MAX_PLAN_BYTES = 256 * 1024
MAX_POLICY_BYTES = 20 * 1024


class FenceError(Exception):
    """Unconfirmed or invalid fencing operation; no secret-bearing CLI output."""


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise FenceError("duplicate JSON key")
        result[key] = value
    return result


def parse_json(raw):
    try:
        return json.loads(raw, object_pairs_hook=unique_object,
                          parse_constant=lambda _: (_ for _ in ()).throw(FenceError("invalid JSON number")))
    except (ValueError, UnicodeError) as exc:
        raise FenceError("invalid JSON document") from exc


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True,
                      allow_nan=False).encode("ascii")


def digest(value):
    return "sha256:" + hashlib.sha256(canonical(value)).hexdigest()


def validate_target(target):
    if not isinstance(target, dict) or set(target) != {"bucket", "owner", "region"}:
        raise FenceError("invalid AWS target")
    bucket, owner, region = (target[k] for k in ("bucket", "owner", "region"))
    if not all(isinstance(v, str) for v in (bucket, owner, region)):
        raise FenceError("invalid AWS target fields")
    if (not re.fullmatch(r"[a-z0-9][a-z0-9-]{1,61}[a-z0-9]", bucket)
            or bucket.startswith(("xn--", "sthree-", "amzn-s3-demo-"))
            or bucket.endswith(("-s3alias", "--ol-s3", "--x-s3", "--table-s3"))):
        raise FenceError("expected a conventional general-purpose AWS S3 bucket name")
    if not re.fullmatch(r"[0-9]{12}", owner):
        raise FenceError("expected a 12-digit bucket owner account")
    if not re.fullmatch(r"(?:us|eu|ap|sa|ca|me|af|il|mx)-[a-z]+-[0-9]+", region):
        raise FenceError("only standard AWS commercial regions are supported")


def validate_identity(drain_id, manifest_digest):
    try:
        parsed = uuid.UUID(drain_id)
        if str(parsed) != drain_id or parsed.int == 0:
            raise ValueError()
    except (ValueError, TypeError, AttributeError) as exc:
        raise FenceError("expected canonical non-nil drain UUID") from exc
    if not isinstance(manifest_digest, str) or not re.fullmatch(r"sha256:[0-9a-f]{64}", manifest_digest):
        raise FenceError("expected canonical manifest SHA-256")


def validate_roles(roles, owner):
    if not isinstance(roles, list) or not roles or len(roles) > 64:
        raise FenceError("one to 64 exact generation-writer IAM role ARNs required")
    pattern = rf"arn:aws:iam::{owner}:role/[A-Za-z0-9+=,.@_-]+(?:/[A-Za-z0-9+=,.@_-]+)*"
    if any(not isinstance(role, str) or not re.fullmatch(pattern, role)
           or len(role) > 512 for role in roles):
        raise FenceError("generation roles must be exact same-account IAM role ARNs")
    if len(set(roles)) != len(roles):
        raise FenceError("duplicate generation-writer role")
    return sorted(roles)


def validate_role_identities(roles, identities):
    if not isinstance(identities, dict) or set(identities) != set(roles):
        raise FenceError("exact generation role identity inventory required")
    ids = set()
    for identity in identities.values():
        if not isinstance(identity, dict) or set(identity) != {"role_id", "trust_policy"}:
            raise FenceError("invalid generation role identity")
        role_id, trust = identity["role_id"], identity["trust_policy"]
        if (not isinstance(role_id, str)
                or not re.fullmatch(r"AROA[A-Z0-9]{12,124}", role_id)
                or role_id in ids):
            raise FenceError("invalid or duplicate immutable IAM role ID")
        ids.add(role_id)
        if (not isinstance(trust, dict) or not isinstance(trust.get("Statement"), (dict, list))
                or not trust["Statement"]):
            raise FenceError("invalid IAM role trust policy")
    return copy.deepcopy(identities)


def fence_statements(target, roles, identities):
    resource = "arn:aws:s3:::" + target["bucket"]
    return [
        {"Sid": SIDS[0], "Effect": "Deny", "Principal": "*",
         "NotAction": READ_ACTIONS[:], "Resource": resource + "/" + LEGACY + "*"},
        {"Sid": SIDS[1], "Effect": "Deny", "Principal": "*",
         "NotAction": READ_ACTIONS[:], "Resource": resource + "/" + GENERATION + "*",
         "Condition": {"ArnNotEquals": {"aws:PrincipalArn": roles}}},
        # Existing lifecycle rules run despite bucket denies. Require none
        # before and after application and block reconfiguration while fenced.
        {"Sid": SIDS[2], "Effect": "Deny", "Principal": "*",
         "Action": ["s3:PutLifecycleConfiguration", "s3:PutReplicationConfiguration",
                    "s3:PutBucketOwnershipControls"],
         "Resource": resource},
        # Independent Deny: both the ARN and permanent role ID must match.
        # STS sessions use role-id:session-name as aws:userid.
        {"Sid": SIDS[3], "Effect": "Deny", "Principal": "*",
         "NotAction": READ_ACTIONS[:], "Resource": resource + "/" + GENERATION + "*",
         "Condition": {"StringNotLike": {"aws:userid": sorted(
             identity["role_id"] + ":*" for identity in identities.values())}}},
    ]


def merge_policy(previous, target, roles, identities):
    return merge_denies(previous, fence_statements(target, roles, identities))


def merge_denies(previous, required_statements):
    if previous is None:
        result = {"Version": "2012-10-17", "Statement": []}
    else:
        if not isinstance(previous, dict) or previous.get("Version") != "2012-10-17":
            raise FenceError("unsupported existing bucket policy version")
        result = copy.deepcopy(previous)
        statements = result.get("Statement")
        if isinstance(statements, dict):
            result["Statement"] = [statements]
        elif not isinstance(statements, list):
            raise FenceError("invalid existing bucket policy statements")
    statements = result["Statement"]
    if any(not isinstance(statement, dict) for statement in statements):
        raise FenceError("invalid existing bucket policy statement")
    for required in required_statements:
        found = [statement for statement in statements if statement.get("Sid") == required["Sid"]]
        if found:
            if len(found) != 1 or found[0] != required:
                raise FenceError("conflicting reserved fence statement; no overwrite")
        else:
            statements.append(required)
    if len(canonical(result)) > MAX_POLICY_BYTES:
        raise FenceError("result exceeds AWS bucket policy size limit")
    return result


def make_plan(target, drain_id, manifest_digest, roles, previous, identities):
    validate_target(target)
    validate_identity(drain_id, manifest_digest)
    roles = validate_roles(roles, target["owner"])
    identities = validate_role_identities(roles, identities)
    plan = {
        "schema": "rustok-aws-s3-cas-fence-v2",
        "target": copy.deepcopy(target),
        "drain_id": drain_id, "manifest_digest": manifest_digest,
        "generation_writer_roles": roles,
        "generation_role_identities": identities,
        "previous_policy": copy.deepcopy(previous),
        "desired_policy": merge_policy(previous, target, roles, identities),
    }
    if len(canonical(plan)) > MAX_PLAN_BYTES:
        raise FenceError("fence plan exceeds size limit")
    return plan


def validate_plan(plan, expected_digest):
    if not isinstance(plan, dict) or set(plan) != {
        "schema", "target", "drain_id", "manifest_digest", "generation_writer_roles",
        "generation_role_identities", "previous_policy", "desired_policy"
    }:
        raise FenceError("invalid fence plan shape")
    reconstructed = make_plan(plan["target"], plan["drain_id"], plan["manifest_digest"],
                              plan["generation_writer_roles"], plan["previous_policy"],
                              plan["generation_role_identities"])
    if plan != reconstructed or digest(plan) != expected_digest:
        raise FenceError("plan content or operator-confirmed SHA-256 mismatch")


class AwsS3:
    """Fixed AWS endpoint; not an S3-compatible administration abstraction."""
    def __init__(self, target, profile=None):
        validate_target(target)
        self.target = target
        self.profile = profile

    def call(self, operation, *, absent=None, extra=()):
        args = ["aws", "--no-cli-pager", "--no-cli-auto-prompt", "--output", "json",
                "--region", self.target["region"],
                "--endpoint-url", "https://s3." + self.target["region"] + ".amazonaws.com"]
        if self.profile:
            args += ["--profile", self.profile]
        args += ["s3api", operation, "--bucket", self.target["bucket"],
                 "--expected-bucket-owner", self.target["owner"], *extra]
        # A timed-out policy replacement may already have succeeded. Do not
        # let AWS CLI retry a mutation without the reviewed predecessor check.
        env = None
        if operation == "put-bucket-policy":
            env = {**os.environ, "AWS_MAX_ATTEMPTS": "1", "AWS_RETRY_MODE": "standard"}
        try:
            result = subprocess.run(args, capture_output=True, timeout=90, check=False, env=env)
        except (OSError, subprocess.TimeoutExpired) as exc:
            raise FenceError(f"AWS {operation} unavailable or outcome unconfirmed") from exc
        if result.returncode:
            # Only the operation's precise absence code is an empty result.
            # AccessDenied, network errors and arbitrary stderr never qualify.
            expected_operation = "".join(part.capitalize() for part in operation.split("-"))
            if absent and re.search(
                rb"(?m)^An error occurred \(" + re.escape(absent.encode("ascii"))
                + rb"\) when calling the " + re.escape(expected_operation.encode("ascii"))
                + rb" operation:", result.stderr
            ):
                return None
            raise FenceError(f"AWS {operation} failed; outcome unconfirmed")
        if len(result.stdout) > MAX_PLAN_BYTES:
            raise FenceError(f"AWS {operation} returned oversized response")
        if operation == "put-bucket-policy":
            return None
        payload = parse_json(result.stdout)
        if not isinstance(payload, dict):
            raise FenceError(f"AWS {operation} returned invalid response shape")
        return payload

    def get_role_identities(self, roles):
        identities = {}
        for arn in validate_roles(roles, self.target["owner"]):
            args = ["aws", "--no-cli-pager", "--no-cli-auto-prompt", "--output", "json",
                    "--region", "us-east-1", "--endpoint-url", "https://iam.amazonaws.com"]
            if self.profile:
                args += ["--profile", self.profile]
            args += ["iam", "get-role", "--role-name", arn.rsplit("/", 1)[-1]]
            try:
                result = subprocess.run(args, capture_output=True, timeout=90, check=False)
            except (OSError, subprocess.TimeoutExpired) as exc:
                raise FenceError("AWS GetRole unavailable; identity unconfirmed") from exc
            if result.returncode or len(result.stdout) > MAX_PLAN_BYTES:
                raise FenceError("AWS GetRole failed; identity unconfirmed")
            response = parse_json(result.stdout)
            role = response.get("Role") if isinstance(response, dict) else None
            if not isinstance(role, dict) or role.get("Arn") != arn:
                raise FenceError("AWS GetRole returned a different role")
            trust = role.get("AssumeRolePolicyDocument")
            if isinstance(trust, str):
                trust = parse_json(unquote(trust))
            identities[arn] = {"role_id": role.get("RoleId"), "trust_policy": trust}
        return validate_role_identities(roles, identities)

    def verify_preconditions(self):
        location = self.call("get-bucket-location")
        if not isinstance(location, dict) or "LocationConstraint" not in location:
            raise FenceError("AWS bucket region could not be established")
        actual = location["LocationConstraint"]
        if actual is not None and not isinstance(actual, str):
            raise FenceError("invalid AWS bucket region response")
        actual = {None: "us-east-1", "EU": "eu-west-1"}.get(actual, actual)
        if actual != self.target["region"]:
            raise FenceError("AWS bucket region mismatch")
        ownership = self.call("get-bucket-ownership-controls")
        if ownership != {"OwnershipControls": {"Rules": [{"ObjectOwnership": "BucketOwnerEnforced"}]}}:
            raise FenceError("AWS BucketOwnerEnforced ownership is required")
        lifecycle = self.call("get-bucket-lifecycle-configuration", absent="NoSuchLifecycleConfiguration")
        if lifecycle is not None:
            raise FenceError("remove existing lifecycle configuration under coordinated maintenance first")
        replication = self.call("get-bucket-replication", absent="ReplicationConfigurationNotFoundError")
        if replication is not None:
            raise FenceError("remove existing replication configuration under coordinated maintenance first")

    def get_policy(self):
        response = self.call("get-bucket-policy", absent="NoSuchBucketPolicy")
        if response is None:
            return None
        if not isinstance(response, dict) or not isinstance(response.get("Policy"), str):
            raise FenceError("invalid AWS bucket policy response")
        policy = parse_json(response["Policy"])
        if not isinstance(policy, dict):
            raise FenceError("invalid AWS bucket policy document")
        return policy

    def put_policy(self, policy):
        # Private temp directory; don't expose policy in process arguments.
        with tempfile.TemporaryDirectory(prefix="rustok-cas-fence-") as directory:
            path = Path(directory) / "policy.json"
            with path.open("xb") as handle:
                handle.write(canonical(policy))
            self.call("put-bucket-policy", extra=("--policy", "file://" + str(path)))


def verify_role_identities(client, plan):
    observed = client.get_role_identities(plan["generation_writer_roles"])
    if observed != plan["generation_role_identities"]:
        raise FenceError("generation IAM role identity or trust policy drifted; outcome unconfirmed")


def execute_plan(client, plan, expected_digest, *, apply=False, exclusive=False):
    validate_plan(plan, expected_digest)
    if client.target != plan["target"]:
        raise FenceError("AWS client target differs from reviewed plan")
    if apply and not exclusive:
        raise FenceError("exclusive bucket policy administration must be explicitly confirmed")
    client.verify_preconditions()
    verify_role_identities(client, plan)
    live = client.get_policy()
    desired = plan["desired_policy"]
    if live != desired:
        if not apply:
            raise FenceError("desired bucket policy is not currently installed")
        if live != plan["previous_policy"]:
            raise FenceError("bucket policy drifted since plan; no replacement")
        # AWS PutBucketPolicy has no compare-and-swap precondition. The
        # operator's exclusive administration guarantee is mandatory.
        client.put_policy(desired)
    client.verify_preconditions()
    verify_role_identities(client, plan)
    if client.get_policy() != desired:
        raise FenceError("AWS bucket policy readback did not match; outcome unconfirmed")
    return {
        "schema": "rustok-aws-s3-cas-policy-observation-v2",
        "target": plan["target"], "drain_id": plan["drain_id"],
        "manifest_digest": plan["manifest_digest"],
        "plan_digest": expected_digest, "policy_digest": digest(desired),
        "observed_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "policy_readback_matches": True,
        "generation_role_identities_digest": digest(plan["generation_role_identities"]),
        "generation_role_identity_readback_matches": True,
        "complete_credential_fence_verified": False,
        "external_quiescence_verified": False,
    }


def read_plan(path):
    with path.open("rb") as handle:
        raw = handle.read(MAX_PLAN_BYTES + 1)
    if len(raw) > MAX_PLAN_BYTES:
        raise FenceError("fence plan exceeds size limit")
    return parse_json(raw)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", help="explicit AWS CLI profile (optional)")
    commands = parser.add_subparsers(dest="command", required=True)
    plan_cmd = commands.add_parser("plan", help="read-only preflight and proposed policy")
    for name in ("bucket", "owner", "region", "drain-id", "manifest-digest"):
        plan_cmd.add_argument("--" + name, required=True)
    plan_cmd.add_argument("--generation-writer-role", action="append", required=True)
    for name in ("apply", "inspect"):
        cmd = commands.add_parser(name)
        cmd.add_argument("--plan", type=Path, required=True)
        cmd.add_argument("--confirm-plan-sha256", required=True)
        if name == "apply":
            cmd.add_argument("--exclusive-policy-admin", action="store_true", required=True)
    args = parser.parse_args(argv)
    try:
        if args.command == "plan":
            target = {"bucket": args.bucket, "owner": args.owner, "region": args.region}
            validate_target(target)
            validate_identity(args.drain_id, args.manifest_digest)
            validate_roles(args.generation_writer_role, args.owner)
            client = AwsS3(target, args.profile)
            client.verify_preconditions()
            result = make_plan(target, args.drain_id, args.manifest_digest,
                               args.generation_writer_role, client.get_policy(),
                               client.get_role_identities(args.generation_writer_role))
            print("Plan SHA-256: " + digest(result), file=sys.stderr)
        else:
            plan = read_plan(args.plan)
            validate_plan(plan, args.confirm_plan_sha256)
            client = AwsS3(plan["target"], args.profile)
            result = execute_plan(client, plan, args.confirm_plan_sha256,
                                  apply=args.command == "apply",
                                  exclusive=getattr(args, "exclusive_policy_admin", False))
        print(json.dumps(result, indent=2, sort_keys=True))
        return 0
    except (FenceError, OSError) as exc:
        print(str(exc) if isinstance(exc, FenceError) else "fence plan file unavailable", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
