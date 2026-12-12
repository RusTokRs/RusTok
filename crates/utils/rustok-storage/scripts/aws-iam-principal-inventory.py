#!/usr/bin/env python3
"""Read-only, independent commercial AWS IAM account observation.

Never signs an admission, issues credentials, mutates IAM or proves revocation.
Run with a separately provisioned temporary read-only reviewer session, on a
trusted Linux host outside the serving deployment.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import selectors
import signal
import stat
import subprocess
import sys
import time
import uuid
from urllib.parse import unquote

SCHEMA = "rustok-aws-iam-account-observation-v1"
MAX_BYTES = 16 * 1024 * 1024
MAX_PAGE_BYTES = 4 * 1024 * 1024
MAX_PAGES = 512
MAX_ITEMS = 32768
TIMEOUT = 60
TOTAL_TIMEOUT = 600
COLLECTIONS = {
    "UserDetailList": "UserId", "GroupDetailList": "GroupId",
    "RoleDetailList": "RoleId", "Policies": "PolicyId",
}
ROLE_ID = re.compile(r"AROA[A-Z0-9]{12,124}")
ROLE_NAME = re.compile(r"[A-Za-z0-9+=,.@_-]{1,64}")
ACCOUNT = re.compile(r"[0-9]{12}")
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")


class ObservationError(Exception):
    """Redacted observation failure, not evidence of absence."""


def unique_object(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ObservationError("duplicate JSON member")
        obj[key] = value
    return obj


def parse_json(raw):
    try:
        return json.loads(raw, object_pairs_hook=unique_object,
                          parse_constant=lambda _: (_ for _ in ()).throw(
                              ObservationError("invalid JSON number")))
    except (ValueError, UnicodeError, RecursionError) as exc:
        raise ObservationError("invalid JSON response") from exc


def canonical(value):
    try:
        return json.dumps(value, sort_keys=True, separators=(",", ":"),
                          ensure_ascii=True, allow_nan=False).encode("ascii")
    except (ValueError, TypeError, RecursionError) as exc:
        raise ObservationError("invalid observation value") from exc


def digest(raw):
    return "sha256:" + hashlib.sha256(raw).hexdigest()


def match(pattern, value):
    return isinstance(value, str) and pattern.fullmatch(value) is not None


def nonnil_uuid(value):
    try:
        parsed = uuid.UUID(value)
        return str(parsed) == value and parsed.int != 0
    except (ValueError, TypeError, AttributeError):
        return False


def verify_binary(path, expected):
    if not path.is_absolute() or not match(DIGEST, expected):
        raise ObservationError("absolute pinned AWS CLI required")
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as handle:
            if not stat.S_ISREG(os.fstat(handle.fileno()).st_mode):
                raise ObservationError("AWS CLI must be a regular file")
            hashed = hashlib.sha256()
            for chunk in iter(lambda: handle.read(65536), b""):
                hashed.update(chunk)
    except OSError as exc:
        raise ObservationError("AWS CLI pin unavailable") from exc
    if "sha256:" + hashed.hexdigest() != expected:
        raise ObservationError("AWS CLI pin mismatch")


def reviewer_environment(source):
    env = {}
    for key in ("AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN"):
        value = source.get(key)
        if (not isinstance(value, str) or not 1 <= len(value) <= 16384
                or not value.isascii() or any(not 33 <= ord(c) <= 126 for c in value)):
            raise ObservationError("explicit temporary reviewer credentials required")
        env[key] = value
    if not env["AWS_ACCESS_KEY_ID"].startswith("ASIA"):
        raise ObservationError("permanent access keys are not accepted")
    return {**env, "AWS_CONFIG_FILE": "/dev/null",
            "AWS_SHARED_CREDENTIALS_FILE": "/dev/null",
            "AWS_EC2_METADATA_DISABLED": "true", "AWS_MAX_ATTEMPTS": "1",
            "AWS_RETRY_MODE": "standard", "AWS_PAGER": "",
            "AWS_CLI_AUTO_PROMPT": "off", "LC_ALL": "C.UTF-8"}


def bounded_command(args, env, deadline):
    """Bound actual pipe reads and terminate the process group on all exits."""
    if deadline <= time.monotonic():
        raise ObservationError("AWS observation deadline exceeded")
    try:
        with subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              start_new_session=True) as child:
            try:
                output = bytearray()
                with selectors.DefaultSelector() as selector:
                    selector.register(child.stdout, selectors.EVENT_READ)
                    while True:
                        remaining = deadline - time.monotonic()
                        if remaining <= 0 or not selector.select(remaining):
                            raise ObservationError("AWS observation timed out")
                        chunk = os.read(child.stdout.fileno(), 65536)
                        if not chunk:
                            break
                        if len(output) + len(chunk) > MAX_PAGE_BYTES:
                            raise ObservationError("AWS response exceeds bound")
                        output.extend(chunk)
                remaining = deadline - time.monotonic()
                if remaining <= 0 or child.wait(timeout=remaining) != 0:
                    raise ObservationError("AWS observation failed")
                return bytes(output)
            finally:
                if child.returncode is None:
                    try:
                        os.killpg(child.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    child.wait()
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ObservationError("AWS observation unavailable") from exc


class AwsReader:
    def __init__(self, executable, executable_digest, env):
        if sys.platform != "linux":
            raise ObservationError("reviewer transport requires Linux")
        self.executable = executable
        self.executable_digest = executable_digest
        self.env = reviewer_environment(env)
        self.deadline = time.monotonic() + TOTAL_TIMEOUT
        verify_binary(executable, executable_digest)

    def call(self, service, operation, parameters=None):
        # No arbitrary operation, endpoint, profile, plugin or AWS config input.
        endpoints = {("sts", "get-caller-identity"): "https://sts.us-east-1.amazonaws.com",
                     ("iam", "get-account-authorization-details"): "https://iam.amazonaws.com"}
        endpoint = endpoints.get((service, operation))
        if endpoint is None:
            raise ObservationError("operation outside read-only inventory")
        verify_binary(self.executable, self.executable_digest)
        args = [str(self.executable), "--no-cli-pager", "--no-cli-auto-prompt",
                "--output", "json", "--region", "us-east-1", "--endpoint-url", endpoint,
                "--no-paginate", service, operation]
        if parameters is not None:
            # Pass the service Marker via modeled input JSON, not the CLI's
            # opaque starting-token (which has different semantics).
            args += ["--cli-input-json", canonical(parameters).decode("ascii")]
        response = parse_json(bounded_command(
            args, self.env, min(self.deadline, time.monotonic() + TIMEOUT)))
        if not isinstance(response, dict):
            raise ObservationError("invalid AWS response shape")
        return response


def caller(reader, account, role_id, role_name):
    result = reader.call("sts", "get-caller-identity")
    arn, user_id = result.get("Arn"), result.get("UserId")
    prefix = f"arn:aws:sts::{account}:assumed-role/{role_name}/"
    if (result.get("Account") != account or not isinstance(arn, str)
            or not arn.startswith(prefix) or not match(ROLE_NAME, arn[len(prefix):])
            or user_id != role_id + ":" + arn[len(prefix):]):
        raise ObservationError("unexpected independent reviewer identity")
    return {"Account": account, "Arn": arn, "UserId": user_id}


def policy_document(value):
    if isinstance(value, str):
        # IAM documents can be RFC 3986 encoded; do not decode '+' as space.
        value = parse_json(unquote(value, errors="strict") if not value.lstrip().startswith("{") else value)
    if (not isinstance(value, dict) or not isinstance(value.get("Statement"), (dict, list))):
        raise ObservationError("missing or invalid IAM policy document")
    return value


def policy_refs(entity, inline_key):
    refs = set()
    inline = entity.get(inline_key, [])
    attached = entity.get("AttachedManagedPolicies", [])
    if not isinstance(inline, list) or not isinstance(attached, list):
        raise ObservationError("invalid IAM policy list")
    names = set()
    for item in inline:
        if not isinstance(item, dict) or not match(ROLE_NAME, item.get("PolicyName")):
            # Inline policy names can be up to 128 characters.
            if not isinstance(item, dict) or not match(
                    re.compile(r"[A-Za-z0-9+=,.@_-]{1,128}"), item.get("PolicyName")):
                raise ObservationError("invalid inline policy identity")
        if item["PolicyName"] in names:
            raise ObservationError("duplicate inline policy")
        names.add(item["PolicyName"])
        policy_document(item.get("PolicyDocument"))
    for item in attached:
        arn = item.get("PolicyArn") if isinstance(item, dict) else None
        if not isinstance(arn, str) or arn in refs:
            raise ObservationError("invalid or duplicate attached policy")
        refs.add(arn)
    boundary = entity.get("PermissionsBoundary")
    if boundary is not None:
        arn = boundary.get("PermissionsBoundaryArn") if isinstance(boundary, dict) else None
        if not isinstance(arn, str) or boundary.get("PermissionsBoundaryType") != "Policy":
            raise ObservationError("invalid permissions boundary")
        refs.add(arn)
    return refs


def validate_snapshot(inventory, account, reviewer_role_id, reviewer_role_name):
    policy_arns = set()
    for policy in inventory["Policies"]:
        arn = policy["Arn"]
        if not arn.startswith((f"arn:aws:iam::{account}:policy/", "arn:aws:iam::aws:policy/")):
            raise ObservationError("unexpected managed policy account")
        versions = policy.get("PolicyVersionList")
        default = policy.get("DefaultVersionId")
        if not isinstance(versions, list) or not isinstance(default, str) or not versions:
            raise ObservationError("missing managed policy version")
        seen, defaults = set(), []
        for version in versions:
            if (not isinstance(version, dict) or not isinstance(version.get("VersionId"), str)
                    or version["VersionId"] in seen or type(version.get("IsDefaultVersion")) is not bool):
                raise ObservationError("invalid managed policy version")
            seen.add(version["VersionId"])
            policy_document(version.get("Document"))
            if version["IsDefaultVersion"]:
                defaults.append(version["VersionId"])
        if defaults != [default]:
            raise ObservationError("managed policy default version mismatch")
        policy_arns.add(arn)
    groups = set()
    for group in inventory["GroupDetailList"]:
        name = group.get("GroupName")
        if (not match(ROLE_NAME, name) or name in groups
                or not group["Arn"].startswith(f"arn:aws:iam::{account}:group/")):
            # IAM group names may be 128 chars.
            if (not match(re.compile(r"[A-Za-z0-9+=,.@_-]{1,128}"), name) or name in groups
                    or not group["Arn"].startswith(f"arn:aws:iam::{account}:group/")):
                raise ObservationError("invalid IAM group")
        groups.add(name)
        if not policy_refs(group, "GroupPolicyList") <= policy_arns:
            raise ObservationError("unresolved group policy")
    for user in inventory["UserDetailList"]:
        memberships = user.get("GroupList", [])
        if (not user["Arn"].startswith(f"arn:aws:iam::{account}:user/")
                or not isinstance(memberships, list)
                or any(not isinstance(v, str) for v in memberships)
                or len(set(memberships)) != len(memberships) or not set(memberships) <= groups
                or not policy_refs(user, "UserPolicyList") <= policy_arns):
            raise ObservationError("unresolved IAM user policy or group")
    reviewer = []
    for role in inventory["RoleDetailList"]:
        name = role.get("RoleName")
        if (not match(ROLE_ID, role["RoleId"]) or not match(ROLE_NAME, name)
                or not role["Arn"].startswith(f"arn:aws:iam::{account}:role/")
                or role["Arn"].rsplit("/", 1)[-1] != name):
            raise ObservationError("invalid IAM role identity")
        policy_document(role.get("AssumeRolePolicyDocument"))
        if not policy_refs(role, "RolePolicyList") <= policy_arns:
            raise ObservationError("unresolved role policy or permissions boundary")
        if role["RoleId"] == reviewer_role_id:
            reviewer.append(name)
    if reviewer != [reviewer_role_name]:
        raise ObservationError("reviewer role missing from IAM inventory")


def read_snapshot(reader, account, reviewer_role_id, reviewer_role_name):
    inventory = {key: [] for key in COLLECTIONS}
    identities = {key: set() for key in COLLECTIONS}
    arns = set()
    markers = set()
    marker = None
    bytes_read = 0
    count = 0
    for page_number in range(1, MAX_PAGES + 1):
        params = {"MaxItems": 100}
        if marker is not None:
            params["Marker"] = marker
        page = reader.call("iam", "get-account-authorization-details", params)
        bytes_read += len(canonical(page))
        if bytes_read > MAX_BYTES or type(page.get("IsTruncated")) is not bool:
            raise ObservationError("incomplete or oversized IAM inventory")
        for key, identity_key in COLLECTIONS.items():
            items = page.get(key, [])
            if not isinstance(items, list):
                raise ObservationError("invalid IAM inventory page")
            for item in items:
                identity = item.get(identity_key) if isinstance(item, dict) else None
                arn = item.get("Arn") if isinstance(item, dict) else None
                if (not isinstance(identity, str) or not identity or identity in identities[key]
                        or not isinstance(arn, str) or not arn or arn in arns):
                    raise ObservationError("duplicate or invalid IAM inventory identity")
                identities[key].add(identity)
                arns.add(arn)
                inventory[key].append(item)
                count += 1
                if count > MAX_ITEMS:
                    raise ObservationError("IAM inventory exceeds item bound")
        if not page["IsTruncated"]:
            if page.get("Marker") not in (None, ""):
                raise ObservationError("unexpected terminal IAM marker")
            for key in COLLECTIONS:
                inventory[key].sort(key=lambda item: item["Arn"])
            validate_snapshot(inventory, account, reviewer_role_id, reviewer_role_name)
            return inventory, page_number
        marker = page.get("Marker")
        if (not isinstance(marker, str) or not 1 <= len(marker) <= 4096
                or marker in markers or any(ord(c) < 32 or ord(c) == 127 for c in marker)):
            raise ObservationError("invalid or repeated IAM continuation marker")
        markers.add(marker)
    raise ObservationError("IAM inventory exceeds page bound")


def collect(reader, deployment_id, account, reviewer_role_id, reviewer_role_name):
    if (not nonnil_uuid(deployment_id) or not match(ACCOUNT, account)
            or not match(ROLE_ID, reviewer_role_id) or not match(ROLE_NAME, reviewer_role_name)):
        raise ObservationError("invalid observation scope")
    started = int(time.time())
    before = caller(reader, account, reviewer_role_id, reviewer_role_name)
    first, pages_first = read_snapshot(reader, account, reviewer_role_id, reviewer_role_name)
    second, pages_second = read_snapshot(reader, account, reviewer_role_id, reviewer_role_name)
    after = caller(reader, account, reviewer_role_id, reviewer_role_name)
    if before != after or canonical(first) != canonical(second):
        raise ObservationError("IAM inventory or reviewer drifted during collection")
    ended = int(time.time())
    if ended < started or ended - started > TOTAL_TIMEOUT:
        raise ObservationError("invalid observation time interval")
    result = {"schema": SCHEMA, "deployment_id": deployment_id, "account": account,
              "reviewer": before, "started_at": started, "ended_at": ended,
              "page_counts": [pages_first, pages_second], "inventory": second,
              "inventory_digest": digest(canonical(second)),
              "historical_completeness_proven": False,
              "effective_permissions_proven": False, "prior_sessions_revoked": False,
              "exclusive_administration_proven": False, "external_quiescence_proven": False,
              "admission_authority": False}
    raw = canonical(result)
    if len(raw) + 1 > MAX_BYTES:
        raise ObservationError("observation exceeds owner evidence bound")
    return raw


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--aws-executable", type=Path, required=True)
    parser.add_argument("--aws-sha256", required=True, help="sha256: followed by lowercase hex")
    parser.add_argument("--deployment-id", required=True)
    parser.add_argument("--account", required=True)
    parser.add_argument("--reviewer-role-id", required=True)
    parser.add_argument("--reviewer-role-name", required=True)
    args = parser.parse_args(argv)
    try:
        reader = AwsReader(args.aws_executable, args.aws_sha256, os.environ)
        output = collect(reader, args.deployment_id, args.account,
                         args.reviewer_role_id, args.reviewer_role_name) + b"\n"
        # Exact stdout bytes, including newline, are the evidence commitment.
        sys.stdout.buffer.write(output)
        sys.stdout.buffer.flush()
        print(digest(output), file=sys.stderr)
        return 0
    except (ObservationError, UnicodeError, RecursionError) as exc:
        message = str(exc) if isinstance(exc, ObservationError) else "invalid AWS observation"
        print(message, file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
