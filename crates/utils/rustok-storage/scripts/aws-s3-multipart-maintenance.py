#!/usr/bin/env python3
"""AWS general-purpose S3 multipart inventory and single-upload maintenance.

Never deletes completed objects, versions, or changes bucket configuration.
Requires external writer/provider quiescence for abort; no automatic retry.
"""
import argparse
import hashlib
import hmac
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys

_SPEC = importlib.util.spec_from_file_location(
    "aws_target", Path(__file__).with_name("aws-s3-cas-credential-fence.py")
)
_shared = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_shared)
Error = _shared.FenceError
MAX_ROWS = 10000
MAX_PAGES = 200
MAX_RESPONSE = 4 * 1024 * 1024
MAX_PLAN = 4 * 1024 * 1024


def validate_prefix(prefix):
    if not isinstance(prefix, str) or len(prefix) > 512 or not prefix.endswith("/"):
        raise Error("explicit component-boundary owner prefix required")
    segments = prefix[:-1].split("/")
    if len(segments) < 3 or segments[1] not in ("objects", "staging"):
        raise Error("prefix must select an owner storage zone and scope")
    if any(not re.fullmatch(r"[a-z0-9][a-z0-9-]*", x) for x in segments):
        raise Error("unsupported prefix component")
    return prefix


def validate_selection(prefix, key, upload_id):
    validate_prefix(prefix)
    if (not isinstance(key, str) or not key.startswith(prefix) or len(key) > 1024
            or any(not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._~-]*", s) or s in (".", "..")
                   for s in key.split("/"))):
        raise Error("exact portable key under the reviewed prefix required")
    if (not isinstance(upload_id, str) or not 1 <= len(upload_id) <= 2048
            or not upload_id.isascii() or any(ord(c) <= 32 or ord(c) >= 127 for c in upload_id)):
        raise Error("exact nonempty opaque upload ID required")


class Aws:
    def __init__(self, target, profile, *, executable="aws"):
        _shared.validate_target(target)
        self.target = target
        self.profile = profile
        self.executable = executable

    def call(self, operation, options=(), absent=None):
        # All operations use a fixed commercial AWS endpoint and owner check.
        args = [self.executable, "--no-cli-pager", "--no-cli-auto-prompt", "--output", "json",
                "--region", self.target["region"], "--endpoint-url",
                "https://s3." + self.target["region"] + ".amazonaws.com"]
        if self.profile:
            args += ["--profile", self.profile]
        args += ["s3api", operation, "--bucket", self.target["bucket"],
                 "--expected-bucket-owner", self.target["owner"], *options]
        env = {**os.environ, "AWS_MAX_ATTEMPTS": "1", "AWS_RETRY_MODE": "standard"}
        try:
            result = subprocess.run(args, capture_output=True, timeout=90, check=False, env=env)
        except (OSError, subprocess.TimeoutExpired) as exc:
            raise Error(f"AWS {operation} unavailable or outcome uncertain") from exc
        if result.returncode:
            name = "".join(part.capitalize() for part in operation.split("-"))
            if absent and re.search(
                rb"(?m)^An error occurred \(" + re.escape(absent.encode("ascii"))
                + rb"\) when calling the " + re.escape(name.encode("ascii")) + rb" operation:",
                result.stderr,
            ):
                return None
            raise Error(f"AWS {operation} failed; outcome uncertain")
        if len(result.stdout) > MAX_RESPONSE:
            raise Error("AWS response exceeds size bound")
        if operation == "abort-multipart-upload":
            return None
        # An unversioned bucket may return an empty successful response.
        if operation == "get-bucket-versioning" and not result.stdout.strip():
            return {}
        value = _shared.parse_json(result.stdout)
        if not isinstance(value, dict):
            raise Error("invalid AWS response shape")
        return value


def pages(aws, operation, options, collection, markers, *, absent=None, expected=None):
    """Use service continuation markers, never CLI client pagination tokens."""
    seen = set()
    total = 0
    extra = []
    for page_index in range(MAX_PAGES):
        response = aws.call(operation, [*options, "--no-paginate", *extra], absent=absent)
        if response is None:
            if page_index:
                raise Error("upload disappeared during paginated read")
            return None
        if expected and any(response.get(field) != value for field, value in expected.items()):
            raise Error("AWS page target identity mismatch")
        rows = response.get(collection, [])
        if not isinstance(rows, list) or any(not isinstance(row, dict) for row in rows):
            raise Error("invalid AWS page rows")
        total += len(rows)
        if total > MAX_ROWS:
            raise Error("inventory bound exceeded; narrow the prefix")
        yield rows
        truncated = response.get("IsTruncated")
        if truncated is False:
            return True
        if truncated is not True:
            raise Error("missing pagination completion evidence")
        next_markers = tuple(response.get(field) for field, _ in markers)
        if any(not isinstance(v, (str, int)) or isinstance(v, bool) or v == "" for v in next_markers):
            raise Error("missing continuation marker")
        if next_markers in seen:
            raise Error("pagination did not advance")
        seen.add(next_markers)
        extra = [f"{flag}={value}" for (_, flag), value in zip(markers, next_markers)]
    raise Error("page bound exceeded; narrow the prefix")


def collect(iterator):
    result = []
    while True:
        try:
            result.extend(next(iterator))
        except StopIteration as stop:
            return None if stop.value is None else result


def list_uploads(aws, prefix):
    validate_prefix(prefix)
    rows = collect(pages(aws, "list-multipart-uploads",
                         [f"--prefix={prefix}", "--max-uploads=100"],
                         "Uploads", [("NextKeyMarker", "--key-marker"),
                                     ("NextUploadIdMarker", "--upload-id-marker")],
                         expected={"Bucket": aws.target["bucket"], "Prefix": prefix}))
    if rows is None:
        raise Error("missing multipart inventory")
    seen = set()
    result = []
    for row in rows:
        key, upload_id, initiated = row.get("Key"), row.get("UploadId"), row.get("Initiated")
        if (not isinstance(key, str) or not key.startswith(prefix)
                or not isinstance(upload_id, str) or not upload_id
                or not isinstance(initiated, str) or not initiated):
            raise Error("invalid or out-of-scope upload")
        pair = (key, upload_id)
        if pair in seen:
            raise Error("duplicate upload across pages; inventory changed")
        seen.add(pair)
        result.append({"key": key, "upload_id": upload_id, "initiated": initiated})
    return sorted(result, key=lambda row: (row["key"], row["upload_id"]))


def list_parts(aws, key, upload_id):
    rows = collect(pages(aws, "list-parts",
                         [f"--key={key}", f"--upload-id={upload_id}", "--max-parts=100"],
                         "Parts", [("NextPartNumberMarker", "--part-number-marker")],
                         absent="NoSuchUpload",
                         expected={"Bucket": aws.target["bucket"], "Key": key, "UploadId": upload_id}))
    if rows is None:
        return None
    result = []
    seen = set()
    for row in rows:
        number, size, etag, modified = (row.get(field) for field in
                                         ("PartNumber", "Size", "ETag", "LastModified"))
        if (type(number) is not int or not 1 <= number <= 10000 or number in seen
                or type(size) is not int or size < 0
                or not isinstance(etag, str) or not etag
                or not isinstance(modified, str) or not modified):
            raise Error("invalid or duplicate multipart part")
        seen.add(number)
        result.append({"number": number, "size": size, "etag": etag, "modified": modified})
    return sorted(result, key=lambda row: row["number"])


def configuration(aws):
    # Read only. Preserve the actual rules for operator review, not an
    # inference that any rule covers the selected prefix.
    lifecycle = aws.call("get-bucket-lifecycle-configuration", absent="NoSuchLifecycleConfiguration")
    versioning = aws.call("get-bucket-versioning")
    return {"lifecycle": lifecycle, "versioning": versioning}


def inventory(aws, prefix):
    uploads = list_uploads(aws, prefix)
    return {"target": aws.target, "prefix": prefix, "uploads": uploads, "upload_count": len(uploads),
            "configuration": configuration(aws), "snapshot": False, "abort_authority": False}


def selected(aws, prefix, key, upload_id):
    validate_selection(prefix, key, upload_id)
    return next((row for row in list_uploads(aws, prefix)
                 if (row["key"], row["upload_id"]) == (key, upload_id)), None)


def make_plan(aws, prefix, key, upload_id):
    upload = selected(aws, prefix, key, upload_id)
    if upload is None:
        raise Error("exact upload not listed")
    parts = list_parts(aws, key, upload_id)
    if parts is None:
        raise Error("upload no longer exists")
    return {"schema": "rustok-aws-s3-multipart-abort-v1", "target": aws.target,
            "prefix": prefix, "upload": upload, "parts": parts,
            "configuration": configuration(aws)}


def validate_plan(aws, plan):
    if not isinstance(plan, dict) or set(plan) != {
        "schema", "target", "prefix", "upload", "parts", "configuration"
    } or plan["schema"] != "rustok-aws-s3-multipart-abort-v1" or plan["target"] != aws.target:
        raise Error("invalid or wrong-target plan")
    upload = plan["upload"]
    if not isinstance(upload, dict) or set(upload) != {"key", "upload_id", "initiated"}:
        raise Error("invalid selected upload")
    validate_selection(plan["prefix"], upload["key"], upload["upload_id"])
    return upload["key"], upload["upload_id"]


def inspect(aws, plan):
    key, upload_id = validate_plan(aws, plan)
    listed = selected(aws, plan["prefix"], key, upload_id)
    parts = list_parts(aws, key, upload_id)
    return {"target": aws.target, "upload": plan["upload"], "listed": listed is not None,
            "remaining_parts": parts, "remaining_bytes": None if parts is None else sum(p["size"] for p in parts),
            "absence_observed": listed is None and parts is None,
            "physical_reclamation_proven": False, "external_quiescence_proven": False}


def apply(aws, plan):
    key, upload_id = validate_plan(aws, plan)
    # Any difference, including disappearance, must be inspected, not
    # treated as this command's successful abort.
    if make_plan(aws, plan["prefix"], key, upload_id) != plan:
        raise Error("reviewed upload, parts or bucket configuration drift")
    aws.call("abort-multipart-upload", [f"--key={key}", f"--upload-id={upload_id}"])
    result = inspect(aws, plan)
    if not result["absence_observed"]:
        raise Error("abort acknowledged but absence not confirmed; inspect before further action")
    return result


def read_plan(path, confirmed_digest):
    with open(path, "rb") as handle:
        raw = handle.read(MAX_PLAN + 1)
    if len(raw) > MAX_PLAN or not hmac.compare_digest(hashlib.sha256(raw).hexdigest(), confirmed_digest):
        raise Error("reviewed plan digest mismatch or size bound exceeded")
    value = _shared.parse_json(raw)
    if not isinstance(value, dict):
        raise Error("invalid plan")
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile")
    sub = parser.add_subparsers(dest="action", required=True)
    for action in ("inventory", "plan"):
        command = sub.add_parser(action)
        for field in ("bucket", "owner", "region", "prefix"):
            command.add_argument("--" + field, required=True)
        if action == "plan":
            command.add_argument("--key", required=True)
            command.add_argument("--upload-id", required=True)
    for action in ("inspect", "apply"):
        command = sub.add_parser(action)
        command.add_argument("--plan", required=True)
        command.add_argument("--confirm-plan-sha256", required=True)
        if action == "apply":
            command.add_argument("--exclusive-drain", action="store_true", required=True)
            command.add_argument("--owner-approved-abandonment", action="store_true", required=True)
    args = parser.parse_args()
    try:
        if args.action in ("inventory", "plan"):
            aws = Aws({field: getattr(args, field) for field in ("bucket", "owner", "region")}, args.profile)
            if args.action == "inventory":
                result = inventory(aws, args.prefix)
            else:
                result = make_plan(aws, args.prefix, args.key, args.upload_id)
        else:
            plan = read_plan(args.plan, args.confirm_plan_sha256)
            aws = Aws(plan["target"], args.profile)
            result = inspect(aws, plan) if args.action == "inspect" else apply(aws, plan)
        raw = (json.dumps(result, ensure_ascii=True, sort_keys=True, indent=2) + "\n").encode("ascii")
        if len(raw) > MAX_PLAN:
            raise Error("report exceeds size bound; narrow prefix")
        sys.stdout.buffer.write(raw)
        if args.action == "plan":
            print("plan sha256: " + hashlib.sha256(raw).hexdigest(), file=sys.stderr)
    except (Error, OSError, ValueError, TypeError, KeyError) as exc:
        print(f"{args.action} failed: {exc}; inspect exact upload before any retry", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
