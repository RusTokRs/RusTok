#!/usr/bin/env python3
"""Offline CloudTrail STS archive observation; never an admission decision.

Consume explicitly committed log files exported by an independent reviewer.
File hashes bind bytes, not AWS provenance or complete trail coverage.
No AWS credentials, network, signing, deletion or revocation operations.
"""
import argparse
import datetime as dt
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import stat
import sys
import uuid
import zlib

SCHEMA = "rustok-aws-cloudtrail-sts-observation-v1"
MANIFEST = "rustok-aws-cloudtrail-archive-selection-v1"
MAX_MANIFEST = 1024 * 1024
MAX_FILES = 1024
MAX_COMPRESSED = 16 * 1024 * 1024
MAX_UNCOMPRESSED = 32 * 1024 * 1024
MAX_TOTAL_BYTES = 512 * 1024 * 1024
MAX_EVENTS = 250000
MAX_REPORT = 16 * 1024 * 1024
ACCOUNT = re.compile(r"[0-9]{12}")
ROLE_ID = re.compile(r"AROA[A-Z0-9]{12,124}")
SEGMENT = r"[A-Za-z0-9+=,.@_-]{1,64}"
ROLE_ARN = re.compile(r"arn:aws:iam::([0-9]{12}):role/(?:[A-Za-z0-9+=,.@_-]+/)*(" + SEGMENT + r")")
SESSION_ARN = re.compile(r"arn:aws:sts::([0-9]{12}):assumed-role/(" + SEGMENT + r")/(" + SEGMENT + r")")
KEY_ID = re.compile(r"ASIA[A-Z0-9]{12,124}")
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
FILENAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,240}\.json\.gz")
ISSUANCE = {"AssumeRole", "AssumeRoleWithSAML", "AssumeRoleWithWebIdentity"}
UTC = dt.timezone.utc


class ObservationError(Exception):
    """Redacted archive error."""


def match(pattern, value):
    return pattern.fullmatch(value) if isinstance(value, str) else None


def unique_object(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ObservationError("duplicate JSON member")
        obj[key] = value
    return obj


def parse(raw):
    try:
        return json.loads(raw, object_pairs_hook=unique_object,
                          parse_constant=lambda _: (_ for _ in ()).throw(
                              ObservationError("nonfinite JSON number")))
    except (ValueError, UnicodeError, RecursionError) as exc:
        raise ObservationError("invalid archive JSON") from exc


def canonical(value):
    try:
        return json.dumps(value, sort_keys=True, separators=(",", ":"),
                          ensure_ascii=True, allow_nan=False).encode("ascii")
    except (ValueError, TypeError, RecursionError) as exc:
        raise ObservationError("invalid archive value") from exc


def digest(raw):
    return "sha256:" + hashlib.sha256(raw).hexdigest()


def valid_uuid(value):
    try:
        v = uuid.UUID(value)
        return v.int != 0 and str(v) == value
    except (ValueError, TypeError, AttributeError):
        return False


def timestamp(value):
    # Never guess the timezone of a legacy human-formatted expiration.
    if not isinstance(value, str) or not re.fullmatch(
            r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,6})?(?:Z|[+-]\d{2}:\d{2})", value):
        return None
    try:
        return dt.datetime.fromisoformat(value.replace("Z", "+00:00")).astimezone(UTC)
    except (ValueError, OverflowError):
        return None


def stamp(value):
    return value.isoformat().replace("+00:00", "Z")


def role_digest(account, role_id):
    # Same ASCII compact array as the Rust owner identity commitment.
    return digest(canonical(["rustok.storage.principal.aws-role.v1", "aws", account, role_id]))


def read_regular(path, limit, *, dir_fd=None):
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=dir_fd)
        with os.fdopen(fd, "rb") as handle:
            before = os.fstat(handle.fileno())
            if not stat.S_ISREG(before.st_mode) or before.st_size > limit:
                raise ObservationError("archive input is not a bounded regular file")
            raw = handle.read(limit + 1)
            after = os.fstat(handle.fileno())
            if (len(raw) > limit or len(raw) != before.st_size
                    or (before.st_size, before.st_mtime_ns, before.st_ctime_ns) !=
                       (after.st_size, after.st_mtime_ns, after.st_ctime_ns)):
                raise ObservationError("archive input changed or exceeded bound")
            return raw
    except OSError as exc:
        raise ObservationError("archive input unavailable") from exc


def validate_manifest(raw, expected, *, allow_empty=False):
    if len(raw) > MAX_MANIFEST or not match(DIGEST, expected) or digest(raw) != expected:
        raise ObservationError("archive selection commitment mismatch")
    value = parse(raw)
    if not isinstance(value, dict) or set(value) != {
            "schema", "deployment_id", "accounts", "start", "end", "files"}:
        raise ObservationError("invalid archive selection")
    start, end = timestamp(value["start"]), timestamp(value["end"])
    accounts, files = value["accounts"], value["files"]
    if (value["schema"] != MANIFEST or not valid_uuid(value["deployment_id"])
            or start is None or end is None or start >= end
            or not isinstance(accounts, list) or not 1 <= len(accounts) <= 128
            or any(not match(ACCOUNT, a) for a in accounts)
            or len(set(accounts)) != len(accounts)
            or not isinstance(files, list) or not (0 if allow_empty else 1) <= len(files) <= MAX_FILES):
        raise ObservationError("invalid archive scope or bounds")
    names = set()
    for item in files:
        if (not isinstance(item, dict) or set(item) != {"name", "sha256"}
                or not match(FILENAME, item["name"]) or not match(DIGEST, item["sha256"])
                or item["name"] in names):
            raise ObservationError("invalid or duplicate archive file selection")
        names.add(item["name"])
    return value, start, end


def records(raw, remaining):
    try:
        with gzip.GzipFile(fileobj=io.BytesIO(raw)) as handle:
            decoded = handle.read(min(MAX_UNCOMPRESSED, remaining) + 1)
    except (OSError, EOFError, ValueError, zlib.error) as exc:
        raise ObservationError("invalid compressed CloudTrail log") from exc
    if len(decoded) > min(MAX_UNCOMPRESSED, remaining):
        raise ObservationError("decompressed archive exceeds bound")
    value = parse(decoded)
    if not isinstance(value, dict) or set(value) != {"Records"} or not isinstance(value["Records"], list):
        raise ObservationError("invalid CloudTrail log envelope")
    return value["Records"], len(decoded)


def session_identity(principal, arn):
    parts = match(SESSION_ARN, arn)
    if not parts or not isinstance(principal, str):
        return None
    role_id, sep, session = principal.partition(":")
    account, name, arn_session = parts.groups()
    if sep != ":" or not match(ROLE_ID, role_id) or session != arn_session:
        return None
    return account, role_id, name, session


def key_commitment(value):
    if not match(KEY_ID, value):
        return None
    return digest(canonical(["rustok.storage.aws-sts-access-key.v1", value]))


def caller_role(event):
    user = event.get("userIdentity")
    if not isinstance(user, dict) or user.get("type") != "AssumedRole":
        return None
    result = session_identity(user.get("principalId"), user.get("arn"))
    if not result or user.get("accountId") != result[0]:
        return None
    account, role_id, name, _ = result
    context = user.get("sessionContext")
    issuer = context.get("sessionIssuer") if isinstance(context, dict) else None
    if not isinstance(issuer, dict):
        return None
    arn = match(ROLE_ARN, issuer.get("arn"))
    if (issuer.get("type") != "Role" or issuer.get("principalId") != role_id
            or issuer.get("accountId") != account or not arn
            or arn.groups() != (account, name)):
        return None
    return account, role_id, key_commitment(user.get("accessKeyId"))


def issuance(event, at):
    response = event.get("responseElements")
    request = event.get("requestParameters")
    if not isinstance(response, dict) or not isinstance(request, dict):
        return None, "missing_issuance_details"
    user, credentials = response.get("assumedRoleUser"), response.get("credentials")
    if not isinstance(user, dict):
        return None, "missing_issuance_details"
    identity = session_identity(user.get("assumedRoleId"), user.get("arn"))
    requested = match(ROLE_ARN, request.get("roleArn"))
    if not identity or not requested:
        return None, "unresolved_role_identity"
    account, role_id, name, session = identity
    if (requested.groups() != (account, name)
            or ("roleSessionName" in request and request["roleSessionName"] != session)):
        return None, "conflicting_role_identity"
    if not isinstance(credentials, dict):
        return (account, role_id, None, None), "missing_issuance_details"
    key = key_commitment(credentials.get("accessKeyId"))
    if key is None:
        return (account, role_id, None, None), "missing_access_key_identity"
    expiry = timestamp(credentials.get("expiration"))
    if expiry is None or expiry <= at:
        return (account, role_id, key, None), "unresolved_expiration"
    return (account, role_id, key, stamp(expiry)), None


def analyze(directory, raw_manifest, expected, *, allow_empty=False):
    manifest, start, end = validate_manifest(raw_manifest, expected, allow_empty=allow_empty)
    accounts = set(manifest["accounts"])
    events, sessions, uses, gaps, counts = {}, {}, {}, {}, {}
    observed_roles = {}
    issuance_conflicts = set()
    total_bytes = 0
    total_events = 0

    def gap(reason):
        gaps[reason] = gaps.get(reason, 0) + 1

    def observe_role(account, role_id):
        identity = role_digest(account, role_id)
        observed_roles[identity] = {"account": account, "role_id": role_id,
                                    "identity_digest": identity}
        return identity

    try:
        dir_fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    except OSError as exc:
        raise ObservationError("archive directory unavailable") from exc
    try:
        for selected in sorted(manifest["files"], key=lambda v: v["name"]):
            compressed = read_regular(selected["name"], MAX_COMPRESSED, dir_fd=dir_fd)
            if digest(compressed) != selected["sha256"]:
                raise ObservationError("CloudTrail log commitment mismatch")
            page, size = records(compressed, MAX_TOTAL_BYTES - total_bytes)
            total_bytes += size
            for event in page:
                total_events += 1
                if total_events > MAX_EVENTS:
                    raise ObservationError("archive event count exceeds bound")
                if not isinstance(event, dict) or not valid_uuid(event.get("eventID")):
                    raise ObservationError("invalid CloudTrail event identity")
                event_id = event["eventID"]
                hashed = digest(canonical(event))
                if event_id in events:
                    if events[event_id] != hashed:
                        raise ObservationError("conflicting duplicate CloudTrail event")
                    continue
                events[event_id] = hashed
                at = timestamp(event.get("eventTime"))
                if at is None:
                    raise ObservationError("invalid CloudTrail event time")
                if not start <= at < end:
                    continue
                source, name = event.get("eventSource"), event.get("eventName")
                if not isinstance(source, str) or not isinstance(name, str):
                    raise ObservationError("invalid CloudTrail operation")
                # Capture observed assumed-role use even if its issuance is
                # absent. Never correlate solely by reusable session name.
                user = event.get("userIdentity")
                observed = caller_role(event)
                if isinstance(user, dict) and user.get("type") == "AssumedRole":
                    if observed is None:
                        gap("unresolved_assumed_role_caller")
                    else:
                        account, role_id, key = observed
                        if account in accounts:
                            identity = observe_role(account, role_id)
                            if key is None:
                                gap("missing_caller_access_key_identity")
                            else:
                                k = (identity, key)
                                previous = uses.get(k)
                                uses[k] = (at, at) if previous is None else (
                                    min(previous[0], at), max(previous[1], at))
                if source != "sts.amazonaws.com":
                    continue
                if name not in ISSUANCE:
                    # New and alternative STS APIs must not silently become
                    # evidence that every possible credential was inventoried.
                    counts["other_sts"] = counts.get("other_sts", 0) + 1
                    continue
                if event.get("errorCode") is not None or event.get("errorMessage") is not None:
                    counts["failed_issuance"] = counts.get("failed_issuance", 0) + 1
                    continue
                result, issue = issuance(event, at)
                if result is None:
                    gap(issue)
                    continue
                account, role_id, key, expires = result
                if account not in accounts:
                    counts["outside_selected_accounts"] = counts.get("outside_selected_accounts", 0) + 1
                    continue
                if issue:
                    gap(issue)
                identity = observe_role(account, role_id)
                if key is None:
                    continue
                k = (identity, key)
                row = {"account": account, "role_id": role_id, "identity_digest": identity,
                       "access_key_digest": key, "issued_at": stamp(at), "expires_at": expires,
                       "operation": name}
                # Cross-account trail copies may use distinct event IDs.
                # Deduplicate by the access-key commitment and exact facts.
                existing = sessions.get(k)
                if existing is None:
                    sessions[k] = row
                elif existing != row:
                    # Count one conflict per session, irrespective of log
                    # ordering or how many copies of the issuance are seen.
                    if k not in issuance_conflicts:
                        gap("conflicting_session_observation")
                        issuance_conflicts.add(k)
                    # Retain a deterministic representative for diagnostics;
                    # no conflicting issuance can support an expiry decision.
                    sessions[k] = min((existing, row), key=canonical)
                counts["issuance_events"] = counts.get("issuance_events", 0) + 1
    finally:
        os.close(dir_fd)

    # A single key commitment associated with multiple immutable roles is
    # inconsistent even if each individual role/session record is well formed.
    key_roles = {}
    for identity, key in set(sessions) | set(uses):
        key_roles.setdefault(key, set()).add(identity)
    conflicting_keys = {key for key, identities in key_roles.items() if len(identities) > 1}
    if conflicting_keys:
        gaps["conflicting_access_key_role"] = len(conflicting_keys)
    # Keep the entire observed interval for known sessions as well. A
    # successful or failed API event is still an observation of key use,
    # not proof the provider accepted that key.
    for k, row in sessions.items():
        observed = uses.get(k)
        row["first_observed_at"] = stamp(observed[0]) if observed else None
        row["last_observed_at"] = stamp(observed[1]) if observed else None
        expiry = timestamp(row["expires_at"])
        inconsistent = k in issuance_conflicts or k[1] in conflicting_keys
        if observed:
            if observed[0] < timestamp(row["issued_at"]):
                gap("session_use_before_observed_issuance")
                inconsistent = True
            if expiry is not None and observed[1] >= expiry:
                gap("session_use_at_or_after_observed_expiration")
                inconsistent = True
        if k in issuance_conflicts:
            row["expires_at"] = None
        # Only compare against the explicit event-time selection boundary,
        # never the review host clock. Expiration is not revocation proof.
        if inconsistent or expiry is None:
            row["expiry_status_at_selection_end"] = "unresolved"
        elif expiry <= end:
            row["expiry_status_at_selection_end"] = "observed_expiration_reached"
        else:
            row["expiry_status_at_selection_end"] = "potentially_unexpired"
    unmatched = [{"identity_digest": k[0], "access_key_digest": k[1],
                  "first_observed_at": stamp(interval[0]), "last_observed_at": stamp(interval[1])}
                 for k, interval in sorted(uses.items()) if k not in sessions]
    if unmatched:
        gaps["observed_use_without_issuance"] = len(unmatched)
    output = {"schema": SCHEMA, "deployment_id": manifest["deployment_id"],
              "accounts": sorted(accounts), "start": stamp(start), "end": stamp(end),
              "archive_manifest_digest": expected, "files": len(manifest["files"]),
              "unique_events": len(events), "event_counts": counts,
              "gaps": gaps, "observed_roles": [observed_roles[k] for k in sorted(observed_roles)],
              "sessions": [sessions[k] for k in sorted(sessions)],
              "unmatched_session_use": unmatched,
              "aws_archive_authenticity_proven": False, "historical_completeness_proven": False,
              "prior_sessions_revoked": False, "effective_permissions_proven": False,
              "external_quiescence_proven": False, "admission_authority": False}
    raw = canonical(output) + b"\n"
    if len(raw) > MAX_REPORT:
        raise ObservationError("archive observation exceeds evidence bound")
    return raw


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive-dir", required=True, type=Path)
    parser.add_argument("--manifest", required=True, type=Path)
    parser.add_argument("--manifest-sha256", required=True)
    args = parser.parse_args(argv)
    try:
        if sys.platform != "linux":
            raise ObservationError("archive reader requires Linux")
        raw = analyze(args.archive_dir, read_regular(args.manifest, MAX_MANIFEST),
                      args.manifest_sha256)
        sys.stdout.buffer.write(raw)
        sys.stdout.buffer.flush()
        print(digest(raw), file=sys.stderr)
        return 0
    except (ObservationError, OSError, UnicodeError, RecursionError):
        # Never print raw CloudTrail records or provider-supplied error text.
        print("CloudTrail archive observation failed; no evidence produced", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
