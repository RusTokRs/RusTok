#!/usr/bin/env python3
"""Reviewed single-version removal for an abandoned, already hidden restore key.

Commercial AWS general-purpose buckets only. No retention bypass, unversioned
delete, multipart abort, automatic retry, policy changes or finalization.
"""
import argparse
import copy
import hashlib
import hmac
import importlib.util
import json
import os
from pathlib import Path
import re
import sys
import stat

_SPEC = importlib.util.spec_from_file_location(
    "restore_inspect", Path(__file__).with_name("aws-s3-restore-cleanup-inspect.py")
)
_i = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_i)
Error = _i.Error
MAX_PLAN = _i.MAX_REPORT
SCHEMA = "rustok-aws-s3-restore-version-delete-v1"
SEAL = ".migration-sealed"
RECORD_NAME = re.compile(r"([0-9a-f]{64})\.(intent|receipt)\.json")
MAX_JOURNAL_RECORDS = 8192
MAX_JOURNAL_RECORD = 64 * 1024


def protection(aws):
    # Denied or ambiguous responses are not evidence of absent protection.
    config = _i.configuration(aws)
    lock = aws.call("get-object-lock-configuration", absent="ObjectLockConfigurationNotFoundError")
    replication = aws.call("get-bucket-replication", absent="ReplicationConfigurationNotFoundError")
    versioning = config["versioning"]
    if (versioning.get("Status") != "Enabled"
            or versioning.get("MFADelete", "Disabled") != "Disabled"):
        raise Error("versioning must be enabled and MFA Delete disabled")
    if lock is not None:
        raise Error("Object Lock configured; protected bucket is outside supported deletion scope")
    if replication is not None or config["lifecycle"] is not None:
        raise Error("Lifecycle or replication configured; use separate reviewed maintenance")
    return {"configuration": config, "object_lock": lock, "replication": replication}


def validate_identity(selection, key, version_id, kind):
    keys = _i.validate_selection(selection)
    if key not in keys or kind not in ("version", "delete_marker"):
        raise Error("exact authorized restore key and entry kind required")
    if not _i.opaque(version_id) or version_id == "null":
        raise Error("exact non-null version ID required")


def observe(aws, selection, selection_sha256):
    before = protection(aws)
    observation = _i.inspect(aws, selection, selection_sha256)
    after = protection(aws)
    if before != after or before["configuration"] != observation["configuration"]:
        raise Error("bucket protections changed during inspection")
    return {"protection": after, "objects": observation["objects"]}


def find_key(state, key):
    rows = [row for row in state["objects"] if row["key"] == key]
    if len(rows) != 1:
        raise Error("missing or duplicate exact key")
    return rows[0]


def validate_hidden(row):
    # Never expose an older payload by removing the last hiding marker.
    # Null versions are mutable under a different versioning configuration.
    if row["current_objects"] or row["uploads"]:
        raise Error("selected key has live data or multipart effects")
    entries = row["versions"] + row["delete_markers"]
    ids = [entry["version_id"] for entry in entries]
    if len(ids) != len(set(ids)) or "null" in ids:
        raise Error("ambiguous or null version identity")
    if entries:
        latest = [entry for entry in entries if entry["latest"]]
        if len(latest) != 1 or latest[0] not in row["delete_markers"]:
            raise Error("selected key is not consistently hidden by a latest delete marker")


def selected_entry(row, version_id, kind):
    field = "versions" if kind == "version" else "delete_markers"
    matches = [entry for entry in row[field] if entry["version_id"] == version_id]
    if len(matches) != 1:
        raise Error("reviewed exact version is not present")
    if kind == "delete_marker" and row["versions"]:
        raise Error("remove all payload versions before any delete marker")
    return field, matches[0]


def make_plan(aws, selection, selection_sha256, key, version_id, kind):
    validate_identity(selection, key, version_id, kind)
    state = observe(aws, selection, selection_sha256)
    row = find_key(state, key)
    validate_hidden(row)
    selected_entry(row, version_id, kind)
    return {"schema": SCHEMA, "selection": selection, "selection_sha256": selection_sha256,
            "key": key, "version_id": version_id, "kind": kind, "before": state}


def validate_plan(aws, plan):
    if not isinstance(plan, dict) or set(plan) != {
        "schema", "selection", "selection_sha256", "key", "version_id", "kind", "before"
    } or plan["schema"] != SCHEMA:
        raise Error("invalid version removal plan")
    if not isinstance(plan["selection_sha256"], str) or not re.fullmatch(r"[0-9a-f]{64}", plan["selection_sha256"]):
        raise Error("invalid selection commitment")
    validate_identity(plan["selection"], plan["key"], plan["version_id"], plan["kind"])
    if plan["selection"]["target"] != aws.target:
        raise Error("plan and AWS target differ")
    before = plan["before"]
    if not isinstance(before, dict) or set(before) != {"protection", "objects"}:
        raise Error("invalid reviewed observation")
    row = find_key(before, plan["key"])
    validate_hidden(row)
    selected_entry(row, plan["version_id"], plan["kind"])


def normalized_after(plan, state):
    # Deleting a latest marker can change which remaining marker is latest.
    # Compare every other field and all other keys exactly; only the chosen
    # entry's disappearance and selected-key latest flags may differ.
    expected = copy.deepcopy(plan["before"])
    actual = copy.deepcopy(state)
    expected_key = find_key(expected, plan["key"])
    actual_key = find_key(actual, plan["key"])
    validate_hidden(actual_key)
    field, entry = selected_entry(expected_key, plan["version_id"], plan["kind"])
    expected_key[field].remove(entry)
    for row in (expected_key, actual_key):
        for name in ("versions", "delete_markers"):
            for item in row[name]:
                item.pop("latest")
            row[name].sort(key=_i._m._shared.canonical)
    return expected == actual


def inspect(aws, plan):
    validate_plan(aws, plan)
    state = observe(aws, plan["selection"], plan["selection_sha256"])
    if state == plan["before"]:
        status = "unchanged"
    elif normalized_after(plan, state):
        status = "selected_version_absent"
    else:
        raise Error("unexpected provider drift; preserve reviewed plan and inspect manually")
    return {"schema": "rustok-aws-s3-restore-version-observation-v1",
            "target": aws.target, "selection_sha256": plan["selection_sha256"],
            "key": plan["key"], "version_id": plan["version_id"], "kind": plan["kind"],
            "status": status, "state": state, "physical_reclamation_proven": False,
            "external_quiescence_proven": False, "finalization_authority": False}


def journal_identity(plan):
    # A new plan, approval, deployment digest or region must not reset a
    # previously attempted physical version in this commercial AWS bucket.
    target = plan["selection"]["target"]
    return {"bucket": target["bucket"], "owner": target["owner"],
            "key": plan["key"], "version_id": plan["version_id"]}


def open_journal(directory):
    # Require an independently provisioned private directory on a durable
    # local filesystem. Never create or replace the journal root implicitly.
    if not all(hasattr(os, flag) for flag in ("O_DIRECTORY", "O_NOFOLLOW", "geteuid")):
        raise Error("durable journal requires a supported Unix host")
    try:
        import fcntl
    except ImportError as exc:
        raise Error("durable journal requires Unix file locking") from exc
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as exc:
            raise Error("version already attempted or journal busy; never dispatch concurrently") from exc
        info = os.fstat(fd)
        if info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o700:
            raise Error("journal directory must be owned by the operator with mode 0700")
        os.fsync(fd)
        return fd
    except BaseException:
        os.close(fd)
        raise


def journal_record(directory_fd, name, value):
    # Exclusive creation is the admission fence for cooperating invocations.
    # Even an empty/partial record after a crash consumes this identity.
    raw = _i._m._shared.canonical(value) + b"\n"
    try:
        fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                     0o600, dir_fd=directory_fd)
    except FileExistsError as exc:
        raise Error("version already attempted or journal record exists; never resend") from exc
    with os.fdopen(fd, "wb") as handle:
        handle.write(raw)
        handle.flush()
        os.fsync(handle.fileno())
    os.fsync(directory_fd)


def journal_exists(directory_fd, name):
    try:
        os.stat(name, dir_fd=directory_fd, follow_symlinks=False)
        return True
    except FileNotFoundError:
        return False


def journal_file_digest(directory_fd, name):
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory_fd)
    with os.fdopen(fd, "rb") as handle:
        info = os.fstat(handle.fileno())
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid()
                or stat.S_IMODE(info.st_mode) != 0o600 or info.st_nlink != 1):
            raise Error("journal record is not an exclusively owned private regular file")
        raw = handle.read(MAX_JOURNAL_RECORD + 1)
        if len(raw) > MAX_JOURNAL_RECORD or len(raw) != info.st_size:
            raise Error("journal record exceeds bound or changed during export")
        os.fsync(handle.fileno())
        return "sha256:" + hashlib.sha256(raw).hexdigest(), len(raw)


def seal_journal(directory):
    """Irrevocably stop cooperating local writers and export every consumed stem.

    A filename is the durable admission identity even when its body is empty,
    truncated or unreadable as JSON. Never interpret a receipt as settlement.
    External credential revocation and complete journal discovery are required.
    """
    directory_fd = open_journal(directory)
    try:
        if not journal_exists(directory_fd, SEAL):
            journal_record(directory_fd, SEAL, {"schema": "rustok-aws-s3-journal-seal-v1"})
        # A partial seal still blocks writers. Keep it and bind its exact bytes.
        seal_digest, seal_size = journal_file_digest(directory_fd, SEAL)
        os.fsync(directory_fd)
        records = []
        with os.scandir(directory_fd) as entries:
            for entry in entries:
                if entry.name == SEAL:
                    continue
                match = RECORD_NAME.fullmatch(entry.name)
                if match is None:
                    raise Error("unexpected journal entry; preserve and investigate before migration")
                if len(records) >= MAX_JOURNAL_RECORDS:
                    raise Error("journal export exceeds record bound; keep sealed")
                digest, size = journal_file_digest(directory_fd, entry.name)
                records.append({"identity_sha256": "sha256:" + match[1],
                                "record": match[2], "record_digest": digest, "size": size})
        records.sort(key=lambda record: (record["identity_sha256"], record["record"]))
        return {"schema": "rustok-aws-s3-version-journal-export-v1",
                "seal_digest": seal_digest, "seal_size": seal_size, "records": records}
    finally:
        os.close(directory_fd)


def apply(aws, plan, journal_dir):
    validate_plan(aws, plan)
    # A plan is single-use in normal operation: an absent or altered version
    # is not permission to issue another delete. Uncertain outcomes must be
    # investigated rather than automatically retried.
    if make_plan(aws, plan["selection"], plan["selection_sha256"], plan["key"],
                 plan["version_id"], plan["kind"]) != plan:
        raise Error("reviewed version inventory or protection drift")
    identity = journal_identity(plan)
    shared = _i._m._shared
    stem = shared.digest(identity).split(":", 1)[1]
    commitment = {"schema": "rustok-aws-s3-version-attempt-v1", "identity": identity,
                  "plan_digest": shared.digest(plan)}
    directory_fd = open_journal(journal_dir)
    try:
        if journal_exists(directory_fd, SEAL):
            raise Error("journal sealed for migration; local dispatch permanently disabled")
        # A receipt-only history (including a partial receipt) also consumes
        # the physical identity. Check under the same exclusive journal lock.
        if journal_exists(directory_fd, stem + ".receipt.json"):
            raise Error("version already attempted or journal record exists; never resend")
        journal_record(directory_fd, stem + ".intent.json", commitment)
        result = aws.call("delete-object", [f"--key={plan['key']}", f"--version-id={plan['version_id']}"])
        if (not isinstance(result, dict) or result.get("VersionId") != plan["version_id"]
                or result.get("DeleteMarker", False) is not (plan["kind"] == "delete_marker")):
            raise Error("delete response did not identify reviewed version; inspect before further action")
        observation = inspect(aws, plan)
        if observation["status"] != "selected_version_absent":
            raise Error("delete acknowledged but exact absence not confirmed")
        journal_record(directory_fd, stem + ".receipt.json",
                       {"schema": "rustok-aws-s3-version-observed-v1",
                        "intent": commitment, "observation_digest": shared.digest(observation)})
        return observation
    finally:
        os.close(directory_fd)


def read_plan(path, digest):
    if not re.fullmatch(r"[0-9a-f]{64}", digest):
        raise Error("reviewed plan SHA-256 required")
    if path == "-":
        raw = sys.stdin.buffer.read(MAX_PLAN + 1)
    else:
        with open(path, "rb") as handle:
            raw = handle.read(MAX_PLAN + 1)
    if len(raw) > MAX_PLAN or not hmac.compare_digest(hashlib.sha256(raw).hexdigest(), digest):
        raise Error("reviewed plan digest mismatch or size bound exceeded")
    plan = _i._m._shared.parse_json(raw)
    if not isinstance(plan, dict):
        raise Error("invalid plan")
    return plan


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile")
    parser.add_argument("--aws-executable", default="aws",
                        help="deployment-pinned absolute AWS CLI path for owner broker")
    sub = parser.add_subparsers(dest="action", required=True)
    command = sub.add_parser("plan")
    command.add_argument("--selection", required=True)
    command.add_argument("--confirm-selection-sha256", required=True)
    command.add_argument("--key", required=True)
    command.add_argument("--version-id", required=True)
    command.add_argument("--kind", required=True, choices=("version", "delete_marker"))
    for action in ("apply", "inspect"):
        command = sub.add_parser(action)
        command.add_argument("--plan", required=True)
        command.add_argument("--confirm-plan-sha256", required=True)
        if action == "apply":
            command.add_argument("--journal-dir", required=True,
                                 help="existing private durable directory shared by all invocations")
            command.add_argument("--exclusive-drain", action="store_true", required=True)
            command.add_argument("--owner-approved-abandonment", action="store_true", required=True)
            command.add_argument("--retention-reviewed", action="store_true", required=True)
    command = sub.add_parser("seal-journal", help="seal local dispatch and export all consumed identities; no AWS calls")
    command.add_argument("--journal-dir", required=True)
    args = parser.parse_args()
    try:
        if args.aws_executable != "aws" and not Path(args.aws_executable).is_absolute():
            raise Error("explicit AWS executable must be absolute")
        if args.action == "seal-journal":
            report = seal_journal(args.journal_dir)
        elif args.action == "plan":
            selection = _i.read_selection(args.selection, args.confirm_selection_sha256)
            aws = _i._m.Aws(selection["target"], args.profile, executable=args.aws_executable)
            report = make_plan(aws, selection, args.confirm_selection_sha256, args.key, args.version_id, args.kind)
        else:
            plan = read_plan(args.plan, args.confirm_plan_sha256)
            aws = _i._m.Aws(plan["selection"]["target"], args.profile, executable=args.aws_executable)
            report = apply(aws, plan, args.journal_dir) if args.action == "apply" else inspect(aws, plan)
        raw = (json.dumps(report, ensure_ascii=True, sort_keys=True, indent=2) + "\n").encode("ascii")
        if len(raw) > MAX_PLAN:
            raise Error("report exceeds size bound")
        sys.stdout.buffer.write(raw)
        print("report sha256: " + hashlib.sha256(raw).hexdigest(), file=sys.stderr)
    except (Error, OSError, ValueError, TypeError, KeyError, AttributeError) as exc:
        print(f"{args.action} failed: {exc}; preserve reviewed plan; inspect before further action", file=sys.stderr)
        return 1
    return 2 if args.action == "inspect" and report["status"] == "unchanged" else 0


if __name__ == "__main__":
    sys.exit(main())
