#!/usr/bin/env python3
"""Verify bounded CloudTrail digest selections against pinned AWS keys.

Offline only. A successful result authenticates the selected digest/log bytes
relative to independently obtained keys. It cannot establish S3 provenance,
backfill coverage, event completeness, effective permissions or revocation.
"""
import argparse
import base64
import binascii
import datetime as dt
import gzip
import hashlib
import importlib.util
import io
import os
from pathlib import Path
import re
import sys
import tempfile
import time
import zlib

_DIR = Path(__file__).resolve().parent


def load_sibling(name, filename):
    spec = importlib.util.spec_from_file_location(name, _DIR / filename)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


obs = load_sibling("sts_observation", "aws-cloudtrail-sts-observation.py")
transport = load_sibling("iam_observation", "aws-iam-principal-inventory.py")
Error = obs.ObservationError
SCHEMA = "rustok-aws-cloudtrail-digest-chain-v1"
KEY_SCHEMA = "rustok-aws-cloudtrail-public-keys-v1"
REPORT_SCHEMA = "rustok-aws-cloudtrail-chain-observation-v1"
COVERAGE_SCHEMA = "rustok-aws-cloudtrail-ordinary-coverage-v1"
REGIONAL_KEYS_SCHEMA = "rustok-aws-cloudtrail-regional-keys-v1"
COVERAGE_REPORT_SCHEMA = "rustok-aws-cloudtrail-ordinary-coverage-observation-v1"
STREAM_FIELDS = ("account", "region", "trail", "home_region", "bucket", "prefix")
MAX_STREAMS = 128
MAX_DIGESTS = 1024
MAX_KEYS = 128
MAX_DIGEST_BYTES = 4 * 1024 * 1024
MAX_TOTAL = 512 * 1024 * 1024
MAX_REPORT = 16 * 1024 * 1024
REGION = re.compile(r"(?:us|eu|ap|sa|ca|me|af|il|mx)-[a-z]+-[0-9]+")
TRAIL = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{2,127}")
BUCKET = re.compile(r"[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]")
PREFIX = re.compile(r"(?:[A-Za-z0-9_.-]+/)*AWSLogs/(?:o-[a-z0-9]+/)?[0-9]{12}/")
HEX64 = re.compile(r"[0-9a-f]{64}")
FINGERPRINT = re.compile(r"[0-9a-f]{32}")
SIGNATURE = re.compile(r"(?:[0-9a-f]{2}){256,512}")
EXACT_TIME = re.compile(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z")


def require(condition, message):
    if not condition:
        raise Error(message)


def checked_time(value):
    require(obs.match(EXACT_TIME, value), "expected exact UTC timestamp")
    result = obs.timestamp(value)
    require(result is not None, "invalid UTC timestamp")
    return result


def committed(raw, expected):
    require(obs.match(obs.DIGEST, expected) and obs.digest(raw) == expected,
            "reviewed input commitment mismatch")
    return obs.parse(raw)


def shape(value, keys):
    return isinstance(value, dict) and set(value) == set(keys)


def unpack(raw, limit):
    try:
        with gzip.GzipFile(fileobj=io.BytesIO(raw)) as handle:
            result = handle.read(limit + 1)
    except (OSError, EOFError, ValueError, zlib.error) as exc:
        raise Error("invalid gzip archive") from exc
    require(len(result) <= limit, "decompressed input exceeds bound")
    return result


def load_keys(raw, expected, region):
    value = committed(raw, expected)
    require(shape(value, ("schema", "region", "keys"))
            and value["schema"] == KEY_SCHEMA and value["region"] == region
            and isinstance(value["keys"], list) and 1 <= len(value["keys"]) <= MAX_KEYS,
            "invalid trusted regional key bundle")
    result = {}
    for item in value["keys"]:
        require(shape(item, ("fingerprint", "valid_from", "valid_until", "der_base64"))
                and obs.match(FINGERPRINT, item["fingerprint"])
                and item["fingerprint"] not in result
                and isinstance(item["der_base64"], str) and len(item["der_base64"]) <= 2048,
                "invalid or duplicate public key")
        start, end = checked_time(item["valid_from"]), checked_time(item["valid_until"])
        require(start < end, "invalid public key validity interval")
        try:
            der = base64.b64decode(item["der_base64"], validate=True)
        except (ValueError, binascii.Error) as exc:
            raise Error("invalid public key encoding") from exc
        require(256 <= len(der) <= 1024, "invalid RSA public key size")
        result[item["fingerprint"]] = (start, end, der)
    return result


class OpenSslVerifier:
    """Use deployment-pinned OpenSSL, not hand-rolled RSA or ambient config."""

    def __init__(self, executable, expected_digest):
        self.executable = executable
        self.expected_digest = expected_digest
        self.deadline = time.monotonic() + 600
        transport.verify_binary(executable, expected_digest)

    def __call__(self, der, message, signature):
        transport.verify_binary(self.executable, self.expected_digest)
        with tempfile.TemporaryDirectory(prefix="rustok-cloudtrail-verify-") as tmp:
            directory = Path(tmp)
            key, data, sig = (directory / name for name in ("key.der", "message", "signature"))
            for path, raw in ((key, der), (data, message), (sig, bytes.fromhex(signature))):
                with path.open("xb") as handle:
                    handle.write(raw)
            # OpenSSL 3 supports both PKCS#1 and SPKI DER public keys.
            # No private key, config, provider path or environment override.
            result = transport.bounded_command(
                [str(self.executable), "dgst", "-sha256", "-keyform", "DER",
                 "-verify", str(key), "-signature", str(sig), str(data)],
                {"OPENSSL_CONF": "/dev/null", "LC_ALL": "C"},
                min(self.deadline, time.monotonic() + 15))
            require(result.strip() == b"Verified OK", "RSA signature not verified")


def scope(value):
    required = {"schema", "deployment_id", "account", "region", "trail",
                "home_region", "bucket", "prefix", "delivery_start", "delivery_end",
                "head_signature", "digests", "logs"}
    require(isinstance(value, dict) and set(value) in (required, required | {"backfills"})
            and value["schema"] == SCHEMA and obs.valid_uuid(value["deployment_id"])
            and obs.match(obs.ACCOUNT, value["account"])
            and obs.match(REGION, value["region"]) and obs.match(REGION, value["home_region"])
            and obs.match(TRAIL, value["trail"]) and obs.match(BUCKET, value["bucket"])
            and obs.match(PREFIX, value["prefix"])
            and value["prefix"].endswith("/" + value["account"] + "/")
            and all(part not in (".", "..") for part in value["prefix"].split("/"))
            and obs.match(SIGNATURE, value["head_signature"]),
            "invalid ordinary digest chain scope")
    start, end = checked_time(value["delivery_start"]), checked_time(value["delivery_end"])
    require(start < end, "invalid delivery interval")
    require(isinstance(value["digests"], list) and 1 <= len(value["digests"]) <= MAX_DIGESTS
            and isinstance(value["logs"], list) and len(value["logs"]) <= obs.MAX_FILES,
            "archive selection exceeds bounds")
    backfills = value.get("backfills", [])
    require(isinstance(backfills, list) and len(value["digests"]) + len(backfills) <= MAX_DIGESTS,
            "backfill selection exceeds bounds")
    seen_names, seen_objects = set(), set()
    for item, is_backfill in ([(x, False) for x in value["digests"] + value["logs"]]
                              + [(x, True) for x in backfills]):
        fields = ("name", "object", "sha256", "signature", "generated_at") if is_backfill else (
            "name", "object", "sha256")
        require(shape(item, fields) and obs.match(obs.FILENAME, item["name"])
                and obs.match(obs.DIGEST, item["sha256"])
                and isinstance(item["object"], str) and 1 <= len(item["object"]) <= 1024
                and item["name"] not in seen_names and item["object"] not in seen_objects,
                "duplicate or invalid archive location")
        if is_backfill:
            require(obs.match(SIGNATURE, item["signature"])
                    and obs.timestamp(item["generated_at"]) is not None,
                    "invalid backfill signature metadata")
        seen_names.add(item["name"])
        seen_objects.add(item["object"])
    return start, end


def digest_path(value, end, *, backfill=False):
    region, account, trail, home = (value[k] for k in ("region", "account", "trail", "home_region"))
    return (value["prefix"] + f"CloudTrail-Digest/{region}/" + end.strftime("%Y/%m/%d/")
            + f"{account}_CloudTrail-Digest_{region}_{trail}_{home}_"
            + end.strftime("%Y%m%dT%H%M%SZ") + ("_backfill" if backfill else "") + ".json.gz")


def log_path(value, name):
    region, account = value["region"], value["account"]
    pattern = (re.escape(value["prefix"] + f"CloudTrail/{region}/")
               + r"([0-9]{4}/[0-9]{2}/[0-9]{2})/"
               + re.escape(f"{account}_CloudTrail_{region}_")
               + r"([0-9]{8})T[0-9]{4}Z_[A-Za-z0-9]+\.json\.gz")
    found = re.fullmatch(pattern, name)
    return bool(found and found[1].replace("/", "") == found[2])


def previous_fields(document):
    fields = ("previousDigestS3Bucket", "previousDigestS3Object", "previousDigestHashValue",
              "previousDigestHashAlgorithm", "previousDigestSignature")
    require(all(field in document for field in fields), "incomplete previous digest link")
    bucket, key, hashed, algorithm, signature = (document[field] for field in fields)
    if all(document[field] is None for field in fields):
        return None, None, None, None
    require(isinstance(bucket, str) and isinstance(key, str)
            and obs.match(HEX64, hashed) and algorithm == "SHA-256"
            and obs.match(SIGNATURE, signature), "starting, broken or unsupported digest link")
    return bucket, key, hashed, signature


def validate(directory, manifest_raw, expected, keys_raw, keys_expected, verify, *, budget=None):
    value = committed(manifest_raw, expected)
    start, end = scope(value)
    keys = load_keys(keys_raw, keys_expected, value["region"])
    logs = {item["object"]: item for item in value["logs"]}
    selected_logs = {}
    authenticated = []
    authenticated_backfills = []
    signed_log_hashes = {}
    current_end, signature = end, value["head_signature"]
    expected_previous_hash = None
    if budget is None:
        budget = [MAX_TOTAL]

    def read_item(item, max_size):
        raw = obs.read_regular(item["name"], obs.MAX_COMPRESSED, dir_fd=fd)
        require(obs.digest(raw) == item["sha256"], "compressed archive commitment mismatch")
        decoded = unpack(raw, min(max_size, budget[0]))
        budget[0] -= len(decoded)
        return decoded

    def read_digest(item, *, backfill=False):
        raw = read_item(item, MAX_DIGEST_BYTES)
        hashed = hashlib.sha256(raw).hexdigest()
        doc = obs.parse(raw)
        require(isinstance(doc, dict)
                and doc.get("awsAccountId") == value["account"]
                and doc.get("digestS3Bucket") == value["bucket"]
                and doc.get("digestS3Object") == item["object"]
                and doc.get("digestSignatureAlgorithm") == "SHA256withRSA",
                "digest identity or signature algorithm mismatch")
        digest_start = checked_time(doc.get("digestStartTime"))
        digest_end = checked_time(doc.get("digestEndTime"))
        require(digest_start < digest_end and item["object"] == digest_path(value, digest_end, backfill=backfill),
                "digest location or interval mismatch")
        return doc, hashed, digest_start, digest_end

    def authenticate(item, doc, hashed, digest_start, digest_end, signature, signing_time,
                     prev_signature, *, backfill=False):
        fingerprint = doc.get("digestPublicKeyFingerprint")
        require(obs.match(FINGERPRINT, fingerprint) and fingerprint in keys,
                "unknown regional signing key")
        valid_from, valid_until, der = keys[fingerprint]
        require(valid_from <= signing_time <= valid_until, "signing key outside validity interval")
        # AWS CLI uses the literal string 'null' for a starting digest.
        message = "\n".join((doc["digestEndTime"], value["bucket"] + "/" + item["object"],
                             hashed, prev_signature if prev_signature is not None else "null")).encode("ascii")
        verify(der, message, signature)
        entries = doc.get("logFiles")
        require(isinstance(entries, list) and len(entries) <= obs.MAX_FILES,
                "invalid digest log inventory")
        seen = set()
        for entry in entries:
            require(isinstance(entry, dict) and entry.get("s3Bucket") == value["bucket"]
                    and entry.get("hashAlgorithm") == "SHA-256"
                    and obs.match(HEX64, entry.get("hashValue"))
                    and isinstance(entry.get("s3Object"), str)
                    and log_path(value, entry["s3Object"]),
                    "invalid signed log reference")
            key = entry["s3Object"]
            require(key in logs and key not in seen, "missing or duplicate signed log object")
            seen.add(key)
            if key in selected_logs:
                # A supplemental digest may repeat an already authenticated log,
                # but may never change its signed uncompressed hash.
                require(backfill and signed_log_hashes[key] == entry["hashValue"],
                        "conflicting or duplicate signed log object")
                continue
            local = logs[key]
            log = read_item(local, obs.MAX_UNCOMPRESSED)
            require(hashlib.sha256(log).hexdigest() == entry["hashValue"],
                    "signed uncompressed log hash mismatch")
            selected_logs[key] = {"name": local["name"], "sha256": local["sha256"]}
            signed_log_hashes[key] = entry["hashValue"]
        return {"object": item["object"], "sha256": item["sha256"],
                "uncompressed_sha256": "sha256:" + hashed,
                "start": obs.stamp(digest_start), "end": obs.stamp(digest_end),
                "fingerprint": fingerprint, "log_count": len(entries)}

    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        # Exact ordered newest-to-oldest selection, no omitted middle digest.
        for index, item in enumerate(value["digests"]):
            doc, hashed, digest_start, digest_end = read_digest(item)
            require(expected_previous_hash is None or hashed == expected_previous_hash,
                    "previous digest hash mismatch")
            require(digest_end == current_end and digest_start >= start,
                    "digest delivery interval gap or overlap")
            prev_bucket, prev_object, prev_hash, prev_signature = previous_fields(doc)
            if prev_signature is None:
                require(index == len(value["digests"]) - 1 and digest_start == start,
                        "starting digest inside selected delivery interval")
            else:
                require(prev_bucket == value["bucket"] and prev_object == digest_path(value, digest_start),
                        "previous digest is outside the selected ordinary chain")
            row = authenticate(item, doc, hashed, digest_start, digest_end, signature,
                               digest_end, prev_signature)
            row["starts_chain"] = prev_signature is None
            authenticated.append(row)
            current_end, signature, expected_previous_hash = digest_start, prev_signature, prev_hash

        # Supplemental backfills are individually authenticated with their
        # original S3 signature and generation metadata. They are not used
        # to bridge a gap in the ordinary chain or assert backfill completeness.
        for item in sorted(value.get("backfills", []), key=lambda x: x["object"]):
            doc, hashed, digest_start, digest_end = read_digest(item, backfill=True)
            require(start <= digest_start < digest_end <= end,
                    "backfill outside selected delivery interval")
            generated = obs.timestamp(item["generated_at"])
            require(generated >= digest_end, "backfill generation precedes delivery interval")
            prev_bucket, prev_object, _, prev_signature = previous_fields(doc)
            # A predecessor in the backfill series can be non-adjacent. The
            # signature authenticates its reference, not the omitted object.
            if prev_signature is not None:
                require(isinstance(prev_object, str) and prev_object != item["object"],
                        "invalid backfill predecessor")
            row = authenticate(item, doc, hashed, digest_start, digest_end, item["signature"],
                               generated, prev_signature, backfill=True)
            row["generated_at"] = obs.stamp(generated)
            authenticated_backfills.append(row)
    finally:
        os.close(fd)
    require(current_end == start and set(selected_logs) == set(logs),
            "incomplete delivery interval or unreferenced log selection")
    report = {"schema": REPORT_SCHEMA, "deployment_id": value["deployment_id"],
              "account": value["account"], "region": value["region"], "trail": value["trail"],
              "home_region": value["home_region"], "delivery_start": value["delivery_start"],
              "delivery_end": value["delivery_end"], "manifest_digest": expected,
              "trusted_keys_digest": keys_expected, "digests": authenticated,
              "backfills": authenticated_backfills,
              "verified_log_files": sorted(selected_logs.values(), key=lambda x: x["name"]),
              "selected_signatures_and_log_hashes_verified": True,
              "selected_delivery_chain_contiguous": True,
              "original_s3_provenance_proven": False, "backfill_coverage_proven": False,
              "historical_completeness_proven": False, "prior_sessions_revoked": False,
              "effective_permissions_proven": False, "external_quiescence_proven": False,
              "admission_authority": False}
    raw = obs.canonical(report) + b"\n"
    require(len(raw) <= MAX_REPORT, "chain report exceeds evidence bound")
    return raw


def analyze_verified_selection(directory, manifest_raw, expected, keys_raw, keys_expected,
                               verify, selection_raw, selection_expected):
    # This bridge never accepts a caller-provided "verified" report.
    # Authenticate the chain again in the same operation, then check the
    # complete selection before invoking the existing STS parser.
    chain_raw = validate(directory, manifest_raw, expected, keys_raw, keys_expected, verify)
    chain = obs.parse(chain_raw)
    selection, _, _ = obs.validate_manifest(selection_raw, selection_expected, allow_empty=True)
    require(selection["deployment_id"] == chain["deployment_id"]
            and selection["accounts"] == [chain["account"]]
            and sorted(selection["files"], key=lambda x: x["name"]) == chain["verified_log_files"],
            "STS selection does not match complete authenticated log set")
    # The existing parser rechecks each compressed byte hash, so replacement
    # between verification and parsing cannot silently alter the observations.
    sts_raw = obs.analyze(directory, selection_raw, selection_expected, allow_empty=True)
    result = {"schema": "rustok-aws-cloudtrail-verified-sts-observation-v1",
              "chain_report_digest": obs.digest(chain_raw), "chain": chain,
              "sts_report_digest": obs.digest(sts_raw), "sts": obs.parse(sts_raw),
              "historical_completeness_proven": False, "admission_authority": False,
              "prior_sessions_revoked": False, "external_quiescence_proven": False}
    raw = obs.canonical(result) + b"\n"
    require(len(raw) <= MAX_REPORT, "combined observation exceeds evidence bound")
    return raw


def stream_id(value):
    require(isinstance(value, dict) and all(isinstance(value.get(k), str) for k in STREAM_FIELDS),
            "invalid expected stream identity")
    return tuple(value[k] for k in STREAM_FIELDS)


def analyze_coverage(directory, manifest_raw, expected, keys_raw, keys_expected, verify,
                     selection_raw=None, selection_expected=None):
    """Authenticate the declared ordinary stream matrix, not all AWS history."""
    require(len(manifest_raw) <= obs.MAX_MANIFEST and len(keys_raw) <= obs.MAX_MANIFEST,
            "coverage input exceeds bound")
    value = committed(manifest_raw, expected)
    require(shape(value, ("schema", "deployment_id", "delivery_start", "delivery_end",
                          "expected_streams", "chains"))
            and value["schema"] == COVERAGE_SCHEMA and obs.valid_uuid(value["deployment_id"]),
            "invalid coverage manifest")
    start, end = checked_time(value["delivery_start"]), checked_time(value["delivery_end"])
    require(start < end, "invalid coverage interval")
    streams, chains = value["expected_streams"], value["chains"]
    require(isinstance(streams, list) and 1 <= len(streams) <= MAX_STREAMS
            and isinstance(chains, list) and len(chains) == len(streams),
            "missing or excessive ordinary streams")
    expected_ids = set()
    for stream in streams:
        require(shape(stream, STREAM_FIELDS), "invalid expected stream")
        identity = stream_id(stream)
        require(identity not in expected_ids, "duplicate expected stream")
        expected_ids.add(identity)
    by_stream = {}
    digest_count = log_count = 0
    for chain in chains:
        chain_start, chain_end = scope(chain)
        identity = stream_id(chain)
        require(identity in expected_ids and identity not in by_stream
                and chain["deployment_id"] == value["deployment_id"]
                and (chain_start, chain_end) == (start, end),
                "unexpected, duplicate or incomplete ordinary stream")
        by_stream[identity] = chain
        digest_count += len(chain["digests"]) + len(chain.get("backfills", []))
        log_count += len(chain["logs"])
    require(set(by_stream) == expected_ids and digest_count <= MAX_DIGESTS
            and log_count <= obs.MAX_FILES, "coverage matrix or aggregate archive bound violated")

    regional = committed(keys_raw, keys_expected)
    require(shape(regional, ("schema", "bundles")) and regional["schema"] == REGIONAL_KEYS_SCHEMA
            and isinstance(regional["bundles"], list)
            and 1 <= len(regional["bundles"]) <= MAX_STREAMS, "invalid regional key collection")
    bundles = {}
    for bundle in regional["bundles"]:
        require(shape(bundle, ("schema", "region", "keys")) and obs.match(REGION, bundle["region"])
                and bundle["region"] not in bundles, "invalid or duplicate regional bundle")
        raw = obs.canonical(bundle)
        load_keys(raw, obs.digest(raw), bundle["region"])
        bundles[bundle["region"]] = raw
    require(set(bundles) == {chain["region"] for chain in chains}, "regional key coverage mismatch")

    budget = [MAX_TOTAL]
    reports, log_names, original_logs = [], {}, {}
    for identity in sorted(by_stream):
        chain = by_stream[identity]
        raw, keys = obs.canonical(chain), bundles[chain["region"]]
        report_raw = validate(directory, raw, obs.digest(raw), keys, obs.digest(keys), verify,
                              budget=budget)
        reports.append({"stream": dict(zip(STREAM_FIELDS, identity)),
                        "report_digest": obs.digest(report_raw), "report": obs.parse(report_raw)})
        for log in chain["logs"]:
            name, hashed = log["name"], log["sha256"]
            location = (chain["bucket"], log["object"])
            require(name not in log_names or log_names[name] == hashed,
                    "conflicting local log identity across streams")
            require(location not in original_logs or original_logs[location] == (name, hashed),
                    "conflicting original log identity across streams")
            log_names[name] = hashed
            original_logs[location] = (name, hashed)
    verified_logs = [{"name": name, "sha256": log_names[name]} for name in sorted(log_names)]
    accounts = sorted({chain["account"] for chain in chains})
    result = {"schema": COVERAGE_REPORT_SCHEMA, "deployment_id": value["deployment_id"],
              "accounts": accounts, "delivery_start": value["delivery_start"],
              "delivery_end": value["delivery_end"], "coverage_manifest_digest": expected,
              "regional_keys_digest": keys_expected, "streams": reports,
              "verified_log_files": verified_logs,
              "declared_ordinary_streams_contiguous": True,
              "original_s3_provenance_proven": False, "backfill_coverage_proven": False,
              "historical_completeness_proven": False, "prior_sessions_revoked": False,
              "effective_permissions_proven": False, "external_quiescence_proven": False,
              "admission_authority": False}
    require((selection_raw is None) == (selection_expected is None),
            "STS selection and commitment must be supplied together")
    if selection_raw is not None:
        selection, _, _ = obs.validate_manifest(selection_raw, selection_expected, allow_empty=True)
        require(selection["deployment_id"] == value["deployment_id"]
                and sorted(selection["accounts"]) == accounts
                and sorted(selection["files"], key=lambda item: item["name"]) == verified_logs,
                "STS selection does not match authenticated ordinary coverage")
        sts_raw = obs.analyze(directory, selection_raw, selection_expected, allow_empty=True)
        result["sts_report_digest"] = obs.digest(sts_raw)
        result["sts"] = obs.parse(sts_raw)
    raw = obs.canonical(result) + b"\n"
    require(len(raw) <= MAX_REPORT, "coverage observation exceeds evidence bound")
    return raw


def compare_principal_history(sts, history_raw, history_expected, iam_inputs):
    """Compare the existing owner import request, not a second registry.

    All observations are diagnostic. An unclassified AWS role is not
    necessarily a storage role, and a missing observation proves no absence.
    """
    require(len(history_raw) <= 2 * 1024 * 1024, "history request exceeds owner bound")
    history = committed(history_raw, history_expected)
    require(shape(history, ("evidence_id", "evidence_digest", "attestor_id", "entries"))
            and obs.valid_uuid(history["evidence_id"]) and obs.valid_uuid(history["attestor_id"])
            and obs.match(obs.DIGEST, history["evidence_digest"])
            and isinstance(history["entries"], list) and len(history["entries"]) <= 4096,
            "invalid owner history request")
    accounts = set(sts["accounts"])
    purposes = ("legacy", "generation", "generation_issuer", "restore_cleanup", "restore_issuer")
    registered = {}
    for entry in history["entries"]:
        require(shape(entry, ("account", "role_id", "purpose", "dispatch_allowed"))
                and obs.match(obs.ACCOUNT, entry["account"]) and entry["account"] in accounts
                and obs.match(obs.ROLE_ID, entry["role_id"])
                and entry["purpose"] in purposes and type(entry["dispatch_allowed"]) is bool
                and not (entry["purpose"] == "legacy" and entry["dispatch_allowed"]),
                "invalid or uncovered owner role")
        identity = obs.role_digest(entry["account"], entry["role_id"])
        require(identity not in registered, "duplicate owner role")
        registered[identity] = entry

    input_count, inputs = iam_inputs
    require(input_count == len(accounts), "IAM account coverage mismatch")
    current, snapshots = set(), {}
    remaining = MAX_TOTAL
    for raw, expected in inputs:
        remaining -= len(raw)
        require(remaining >= 0 and len(raw) <= transport.MAX_BYTES, "IAM input exceeds bound")
        report = committed(raw, expected)
        require(isinstance(report, dict) and report.get("schema") == transport.SCHEMA
                and report.get("deployment_id") == sts["deployment_id"]
                and obs.match(obs.ACCOUNT, report.get("account"))
                and report["account"] in accounts and report["account"] not in snapshots
                and report.get("admission_authority") is False,
                "invalid or duplicate IAM observation scope")
        account = report["account"]
        inventory = report.get("inventory")
        require(shape(inventory, transport.COLLECTIONS)
                and all(isinstance(items, list) for items in inventory.values())
                and sum(map(len, inventory.values())) <= transport.MAX_ITEMS
                and report.get("inventory_digest") == obs.digest(obs.canonical(inventory)),
                "invalid IAM inventory commitment")
        started, ended = report.get("started_at"), report.get("ended_at")
        require(type(started) is int and type(ended) is int
                and 0 <= started <= ended <= 253402300799
                and ended - started <= transport.TOTAL_TIMEOUT,
                "invalid IAM observation interval")
        seen_arns = set()
        for role in inventory["RoleDetailList"]:
            require(isinstance(role, dict) and obs.match(obs.ROLE_ID, role.get("RoleId"))
                    and obs.match(obs.ROLE_ARN, role.get("Arn"))
                    and obs.match(obs.ROLE_ARN, role["Arn"])[1] == account
                    and obs.match(obs.ROLE_ARN, role["Arn"])[2] == role.get("RoleName"),
                    "invalid current IAM role")
            identity = obs.role_digest(account, role["RoleId"])
            require(identity not in current and role["Arn"] not in seen_arns,
                    "duplicate current IAM role")
            current.add(identity)
            seen_arns.add(role["Arn"])
        snapshots[account] = {"account": account, "observation_digest": expected,
                              "started_at": started, "ended_at": ended}
    require(set(snapshots) == accounts, "IAM account coverage mismatch")

    observed = {row["identity_digest"]: row for row in sts["observed_roles"]}
    session_counts = {}
    def increment(identity, status):
        counts = session_counts.setdefault(identity, {})
        counts[status] = counts.get(status, 0) + 1
    for session in sts["sessions"]:
        increment(session["identity_digest"], session["expiry_status_at_selection_end"])
    for usage in sts["unmatched_session_use"]:
        increment(usage["identity_digest"], "use_without_observed_issuance")
    rows = []
    for identity, entry in sorted(registered.items()):
        rows.append({"identity_digest": identity, **entry,
                     "present_in_iam_snapshot": identity in current,
                     "observed_in_selected_sts_history": identity in observed,
                     "observed_session_counts_at_selection_end": session_counts.get(identity, {})})
    return {"history_request_digest": history_expected,
            "iam_observations": [snapshots[a] for a in sorted(snapshots)],
            "session_assessment_at": sts["end"],
            "registered_roles": rows,
            "roles_requiring_session_review": [
                row["identity_digest"] for row in rows
                if any(status != "observed_expiration_reached"
                       for status in row["observed_session_counts_at_selection_end"])],
            "unresolved_archive_gaps": sts["gaps"],
            "dispatch_allowed_missing_from_iam_snapshot": [
                row["identity_digest"] for row in rows
                if row["dispatch_allowed"] and not row["present_in_iam_snapshot"]],
            "unclassified_observed_roles": [
                {**observed[i], "present_in_iam_snapshot": i in current}
                for i in sorted(set(observed) - set(registered))],
            "unclassified_current_iam_role_count": len(current - set(registered)),
            "owner_registry_state_proven": False,
            "historical_completeness_proven": False,
            "effective_permissions_proven": False,
            "prior_sessions_revoked": False,
            "admission_authority": False}


def attach_principal_comparison(output, history_raw, history_expected, iam_inputs):
    # Only called with an in-process authenticated STS result, never an
    # externally supplied report claiming to have passed verification.
    report = obs.parse(output)
    report["principal_comparison"] = compare_principal_history(
        report["sts"], history_raw, history_expected, iam_inputs)
    raw = obs.canonical(report) + b"\n"
    require(len(raw) <= MAX_REPORT, "combined observation exceeds evidence bound")
    return raw


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive-dir", type=Path, required=True)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--manifest-sha256", required=True)
    parser.add_argument("--trusted-keys", type=Path, required=True)
    parser.add_argument("--trusted-keys-sha256", required=True)
    parser.add_argument("--openssl", type=Path, required=True)
    parser.add_argument("--openssl-sha256", required=True)
    parser.add_argument("--ordinary-coverage", action="store_true",
                        help="verify an explicit multi-stream ordinary coverage manifest")
    parser.add_argument("--sts-selection", type=Path)
    parser.add_argument("--sts-selection-sha256")
    parser.add_argument("--principal-history", type=Path)
    parser.add_argument("--principal-history-sha256")
    parser.add_argument("--iam-observation", nargs=2, action="append", default=[],
                        metavar=("FILE", "SHA256"))
    args = parser.parse_args(argv)
    try:
        require(sys.platform == "linux", "Linux reviewer host required")
        verify = OpenSslVerifier(args.openssl, args.openssl_sha256)
        require((args.sts_selection is None) == (args.sts_selection_sha256 is None),
                "STS selection and its reviewed hash must be supplied together")
        compare = args.principal_history is not None
        require(compare == (args.principal_history_sha256 is not None)
                and compare == bool(args.iam_observation)
                and (not compare or args.sts_selection is not None)
                and len(args.iam_observation) <= MAX_STREAMS,
                "principal comparison requires verified STS, history and IAM commitments")
        inputs = (args.archive_dir, obs.read_regular(args.manifest, obs.MAX_MANIFEST),
                  args.manifest_sha256, obs.read_regular(args.trusted_keys, obs.MAX_MANIFEST),
                  args.trusted_keys_sha256, verify)
        selection = (None if args.sts_selection is None else
                     obs.read_regular(args.sts_selection, obs.MAX_MANIFEST))
        if args.ordinary_coverage:
            output = analyze_coverage(*inputs, selection, args.sts_selection_sha256)
        elif selection is None:
            output = validate(*inputs)
        else:
            output = analyze_verified_selection(*inputs, selection, args.sts_selection_sha256)
        if compare:
            iam_inputs = ((obs.read_regular(Path(path), transport.MAX_BYTES), expected)
                          for path, expected in args.iam_observation)
            # Process one bounded IAM report at a time.
            output = attach_principal_comparison(
                output, obs.read_regular(args.principal_history, 2 * 1024 * 1024),
                args.principal_history_sha256, (len(args.iam_observation), iam_inputs))
        sys.stdout.buffer.write(output)
        sys.stdout.buffer.flush()
        print(obs.digest(output), file=sys.stderr)
        return 0
    except (Error, transport.ObservationError, OSError, UnicodeError, RecursionError):
        print("CloudTrail digest validation failed; no evidence produced", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
