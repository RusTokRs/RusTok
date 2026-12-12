#!/usr/bin/env python3
"""Read-only AWS general-purpose S3 evidence for an exact abandoned restore.

An owner-reviewed manifest is required. No deletion, abort, policy changes,
credential revocation or finalization authority is provided by this tool.
"""
import argparse
from datetime import date, datetime, timezone
import hashlib
import hmac
import importlib.util
import json
from pathlib import Path
import re
import sys
import uuid

_SPEC = importlib.util.spec_from_file_location(
    "multipart", Path(__file__).with_name("aws-s3-multipart-maintenance.py")
)
_m = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_m)
Error = _m.Error
MAX_MANIFEST = 65536
MAX_KEYS = 64
MAX_PAGES = 512
MAX_ROWS = 10000
MAX_REPORT = 4 * 1024 * 1024
SCHEMA = "rustok-aws-s3-restore-cleanup-selection-v1"
UUID_FIELDS = ("tenant_id", "data_owner_id", "namespace_instance_id",
               "snapshot_id", "restore_id", "cancel_id", "evidence_id")
DIGEST_FIELDS = ("inventory_digest", "evidence_digest", "deployment_digest")


def canonical_uuid(value):
    if not isinstance(value, str):
        raise Error("canonical non-nil UUID required")
    try:
        parsed = uuid.UUID(value)
    except ValueError as exc:
        raise Error("canonical non-nil UUID required") from exc
    if parsed.int == 0 or str(parsed) != value:
        raise Error("canonical non-nil UUID required")
    return parsed


def validate_selection(selection):
    fields = {"schema", "target", "target_keys", *UUID_FIELDS, *DIGEST_FIELDS}
    if not isinstance(selection, dict) or set(selection) != fields or selection["schema"] != SCHEMA:
        raise Error("invalid restore cleanup selection")
    _m._shared.validate_target(selection["target"])
    for field in UUID_FIELDS:
        canonical_uuid(selection[field])
    if selection["restore_id"] == selection["cancel_id"]:
        raise Error("restore and cancel identities must differ")
    for field in DIGEST_FIELDS:
        if not isinstance(selection[field], str) or not re.fullmatch(r"sha256:[0-9a-f]{64}", selection[field]):
            raise Error("canonical SHA-256 commitment required")
    prefix = ("module-artifact-data/objects/tenants/" + selection["tenant_id"]
              + "/owners/" + selection["data_owner_id"]
              + "/instances/" + selection["namespace_instance_id"] + "/")
    keys = selection["target_keys"]
    if not isinstance(keys, list) or len(keys) > MAX_KEYS:
        raise Error("restore cleanup key bound exceeded")
    seen = set()
    for key in keys:
        if not isinstance(key, str) or not key.startswith(prefix):
            raise Error("key outside exact restore namespace")
        match = re.fullmatch(r"(\d{4})/(\d{2})/(\d{2})/([0-9a-f]{2})/([0-9a-f-]{36})\.restore",
                             key[len(prefix):], flags=re.ASCII)
        if not match:
            raise Error("noncanonical restore key")
        year, month, day, shard, object_id = match.groups()
        try:
            date(int(year), int(month), int(day))
        except ValueError as exc:
            raise Error("invalid restore key date") from exc
        if canonical_uuid(object_id).hex[-2:] != shard or key in seen:
            raise Error("wrong restore key shard or duplicate")
        seen.add(key)
    return keys


def read_selection(path, expected_digest):
    if not re.fullmatch(r"[0-9a-f]{64}", expected_digest):
        raise Error("reviewed selection SHA-256 required")
    with open(path, "rb") as handle:
        raw = handle.read(MAX_MANIFEST + 1)
    if len(raw) > MAX_MANIFEST or not hmac.compare_digest(hashlib.sha256(raw).hexdigest(), expected_digest):
        raise Error("selection digest mismatch or size bound exceeded")
    selection = _m._shared.parse_json(raw)
    validate_selection(selection)
    return selection


class Budget:
    def __init__(self):
        self.pages = 0
        self.rows = 0

    def page(self, count):
        self.pages += 1
        self.rows += count
        if self.pages > MAX_PAGES or self.rows > MAX_ROWS:
            raise Error("whole-inspection inventory bound exceeded")


def opaque(value):
    return (isinstance(value, str) and 0 < len(value) <= 2048
            and value.isascii() and all(32 < ord(c) < 127 for c in value))


def exact_rows(aws, key, operation, collections, marker_fields, limit_flag, bucket_field, budget):
    # A prefix is NOT an exact selector: report only equal keys, never a
    # neighboring key with the same prefix. Paginate all rows, including
    # neighbors, and validate every response before claiming completion.
    markers = []
    seen_markers = set()
    seen_rows = set()
    result = {name: [] for name in collections}
    while True:
        if budget.pages >= MAX_PAGES:
            raise Error("whole-inspection page bound exceeded")
        response = aws.call(operation, [f"--prefix={key}", limit_flag, "--no-paginate", *markers])
        if not isinstance(response, dict) or response.get(bucket_field) != aws.target["bucket"] or response.get("Prefix") != key:
            raise Error("AWS response target or prefix mismatch")
        if response.get("CommonPrefixes") or response.get("Delimiter"):
            raise Error("unexpected grouped listing")
        count = 0
        for name in collections:
            rows = response.get(name, [])
            if not isinstance(rows, list):
                raise Error("malformed listing collection")
            count += len(rows)
            for row in rows:
                if not isinstance(row, dict):
                    raise Error("malformed listing row")
                row_key = row.get("Key")
                if not isinstance(row_key, str) or not row_key.startswith(key):
                    raise Error("out-of-prefix listing row")
                if name == "Contents":
                    identity = row_key
                    if type(row.get("Size")) is not int or row["Size"] < 0:
                        raise Error("invalid current object size")
                    item = {"size": row["Size"]}
                elif name == "Uploads":
                    upload_id = row.get("UploadId")
                    if not opaque(upload_id) or not isinstance(row.get("Initiated"), str) or not row["Initiated"]:
                        raise Error("invalid multipart identity")
                    identity = (row_key, upload_id)
                    item = {"upload_id": upload_id, "initiated": row["Initiated"]}
                else:
                    version = row.get("VersionId")
                    if not opaque(version) or type(row.get("IsLatest")) is not bool:
                        raise Error("invalid object version identity")
                    identity = (row_key, version)
                    item = {"version_id": version, "latest": row["IsLatest"]}
                    if name == "Versions":
                        if type(row.get("Size")) is not int or row["Size"] < 0:
                            raise Error("invalid version size")
                        item["size"] = row["Size"]
                if identity in seen_rows:
                    raise Error("duplicate listing identity across pages")
                seen_rows.add(identity)
                if row_key == key:
                    result[name].append(item)
        budget.page(count)
        truncated = response.get("IsTruncated")
        if truncated is False:
            break
        if truncated is not True:
            raise Error("missing pagination completion evidence")
        next_markers = tuple(response.get(field) for field, _ in marker_fields)
        if any(not opaque(value) for value in next_markers) or next_markers in seen_markers:
            raise Error("missing or repeated continuation marker")
        # Key markers must remain in the exact requested prefix, and may
        # stay equal only while traversing distinct versions/uploads.
        if len(next_markers) == 2 and not next_markers[0].startswith(key):
            raise Error("out-of-prefix continuation marker")
        seen_markers.add(next_markers)
        markers = [f"{flag}={value}" for (_, flag), value in zip(marker_fields, next_markers)]
    for rows in result.values():
        rows.sort(key=_m._shared.canonical)
    return result


def configuration(aws):
    config = _m.configuration(aws)
    versioning = config["versioning"]
    if not isinstance(versioning, dict) or versioning.get("Status") not in (None, "Enabled", "Suspended"):
        raise Error("unknown bucket versioning status")
    if "Status" in versioning and versioning["Status"] is None:
        raise Error("invalid bucket versioning status")
    if config["lifecycle"] is not None and not isinstance(config["lifecycle"], dict):
        raise Error("invalid Lifecycle configuration")
    return config


def scan(aws, keys, budget):
    result = []
    for key in keys:
        versions = exact_rows(aws, key, "list-object-versions", ("Versions", "DeleteMarkers"),
                              (("NextKeyMarker", "--key-marker"), ("NextVersionIdMarker", "--version-id-marker")),
                              "--max-keys=100", "Name", budget)
        current = exact_rows(aws, key, "list-objects-v2", ("Contents",),
                             (("NextContinuationToken", "--continuation-token"),),
                             "--max-keys=100", "Name", budget)
        uploads = exact_rows(aws, key, "list-multipart-uploads", ("Uploads",),
                             (("NextKeyMarker", "--key-marker"), ("NextUploadIdMarker", "--upload-id-marker")),
                             "--max-uploads=100", "Bucket", budget)
        result.append({"key": key, "versions": versions["Versions"],
                       "delete_markers": versions["DeleteMarkers"],
                       "current_objects": current["Contents"], "uploads": uploads["Uploads"]})
    return result


def inspect(aws, selection, selection_sha256):
    keys = validate_selection(selection)
    if aws.target != selection["target"]:
        raise Error("selection and AWS target differ")
    if not re.fullmatch(r"[0-9a-f]{64}", selection_sha256):
        raise Error("invalid selection digest")
    started = datetime.now(timezone.utc).isoformat()
    before = configuration(aws)
    budget = Budget()
    first = scan(aws, keys, budget)
    # Two full scans require at least 6 pages per key; the global page
    # bound includes all scans. Large selections must fit that bound.
    second = scan(aws, keys, budget)
    after = configuration(aws)
    if before != after or first != second:
        raise Error("provider inventory or bucket configuration changed during inspection")
    counts = {field: sum(len(row[field]) for row in second)
              for field in ("current_objects", "versions", "delete_markers", "uploads")}
    return {
        "schema": "rustok-aws-s3-restore-cleanup-observation-v1",
        "selection": selection, "selection_sha256": "sha256:" + selection_sha256,
        "started_at": started, "observed_at": datetime.now(timezone.utc).isoformat(),
        "configuration": after, "objects": second, "counts": counts,
        "pages": budget.pages, "scanned_rows": budget.rows,
        "all_listings_empty": not any(counts.values()),
        "atomic_snapshot": False, "external_quiescence_proven": False,
        "deployment_identity_proven": False, "physical_reclamation_proven": False,
        "finalization_authority": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile")
    parser.add_argument("--selection", required=True)
    parser.add_argument("--confirm-selection-sha256", required=True)
    args = parser.parse_args()
    try:
        selection = read_selection(args.selection, args.confirm_selection_sha256)
        report = inspect(_m.Aws(selection["target"], args.profile), selection, args.confirm_selection_sha256)
        raw = (json.dumps(report, ensure_ascii=True, sort_keys=True, indent=2) + "\n").encode("ascii")
        if len(raw) > MAX_REPORT:
            raise Error("observation exceeds report bound")
        sys.stdout.buffer.write(raw)
        print("observation sha256: " + hashlib.sha256(raw).hexdigest(), file=sys.stderr)
        # Distinguish a completed but nonempty inspection from clean
        # listings and from failed/incomplete inspection.
        return 0 if report["all_listings_empty"] else 2
    except (Error, OSError, ValueError, TypeError, KeyError) as exc:
        print(f"restore cleanup inspection failed: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
