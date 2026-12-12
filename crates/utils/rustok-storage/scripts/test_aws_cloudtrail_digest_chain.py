"""Offline regressions for the ordinary CloudTrail digest-chain verifier."""
import base64
import copy
import gzip
import hashlib
import importlib.util
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location(
    "chain", Path(__file__).with_name("aws-cloudtrail-digest-chain.py"))
CHAIN = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CHAIN)
OBS = CHAIN.obs
ACCOUNT = "123456789012"
REGION = "us-east-1"
START, MID, END = ("2026-01-01T00:00:00Z", "2026-01-01T01:00:00Z", "2026-01-01T02:00:00Z")
FINGERPRINT = "a" * 32
SIG0, SIG1, SIG2 = ("11" * 256, "22" * 256, "33" * 256)


class ChainTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.value = {"schema": CHAIN.SCHEMA, "deployment_id": "11111111-1111-4111-8111-111111111111",
                      "account": ACCOUNT, "region": REGION, "home_region": REGION,
                      "trail": "review-trail", "bucket": "archive-bucket", "prefix": f"AWSLogs/{ACCOUNT}/",
                      "delivery_start": START, "delivery_end": END, "head_signature": SIG2,
                      "digests": [], "logs": []}
        self.keys = {"schema": CHAIN.KEY_SCHEMA, "region": REGION, "keys": [
            {"fingerprint": FINGERPRINT, "valid_from": START, "valid_until": END,
             "der_base64": base64.b64encode(b"k" * 300).decode()}]}
        log_path = self.value["prefix"] + f"CloudTrail/{REGION}/2026/01/01/{ACCOUNT}_CloudTrail_{REGION}_20260101T0030Z_example.json.gz"
        raw = b'{"Records":[]}'
        self.value["logs"] = [self.write("log.json.gz", log_path, raw)]
        log_ref = {"s3Bucket": self.value["bucket"], "s3Object": log_path,
                   "hashAlgorithm": "SHA-256", "hashValue": hashlib.sha256(raw).hexdigest()}
        self.old = self.document(START, MID, "0" * 64, SIG0, [log_ref])
        old_raw = OBS.canonical(self.old)
        self.new = self.document(MID, END, hashlib.sha256(old_raw).hexdigest(), SIG1, [])
        self.value["digests"] = [
            self.write("new.json.gz", self.new["digestS3Object"], OBS.canonical(self.new)),
            self.write("old.json.gz", self.old["digestS3Object"], old_raw)]
        self.calls = []

    def write(self, name, key, raw):
        encoded = gzip.compress(raw)
        (self.root / name).write_bytes(encoded)
        return {"name": name, "object": key, "sha256": OBS.digest(encoded)}

    def document(self, start, end, previous_hash, previous_sig, logs):
        return {"awsAccountId": ACCOUNT, "digestStartTime": start, "digestEndTime": end,
                "digestS3Bucket": self.value["bucket"],
                "digestS3Object": CHAIN.digest_path(self.value, OBS.timestamp(end)),
                "digestPublicKeyFingerprint": FINGERPRINT, "digestSignatureAlgorithm": "SHA256withRSA",
                "previousDigestS3Bucket": self.value["bucket"],
                "previousDigestS3Object": CHAIN.digest_path(self.value, OBS.timestamp(start)),
                "previousDigestHashValue": previous_hash, "previousDigestHashAlgorithm": "SHA-256",
                "previousDigestSignature": previous_sig, "logFiles": logs}

    def fake_verify(self, key, message, signature):
        self.calls.append((message, signature))

    def validate(self):
        raw, keys = OBS.canonical(self.value), OBS.canonical(self.keys)
        return OBS.parse(CHAIN.validate(self.root, raw, OBS.digest(raw), keys, OBS.digest(keys),
                                        self.fake_verify))

    def test_contiguous_chain_and_exact_signing_bytes(self):
        result = self.validate()
        self.assertEqual(result["verified_log_files"], [
            {"name": "log.json.gz", "sha256": self.value["logs"][0]["sha256"]}])
        message = "\n".join((END, self.value["bucket"] + "/" + self.new["digestS3Object"],
                             hashlib.sha256(OBS.canonical(self.new)).hexdigest(), SIG1)).encode()
        self.assertEqual(self.calls[0], (message, SIG2))
        self.assertEqual(self.calls[1][1], SIG1)
        self.assertTrue(result["selected_delivery_chain_contiguous"])
        for flag in ("admission_authority", "historical_completeness_proven",
                     "original_s3_provenance_proven", "backfill_coverage_proven",
                     "prior_sessions_revoked"):
            self.assertIs(result[flag], False)

    def test_missing_digest_or_referenced_log_fails(self):
        self.value["digests"].pop()
        with self.assertRaises(CHAIN.Error):
            self.validate()
        self.setUp()
        self.value["logs"] = []
        with self.assertRaises(CHAIN.Error):
            self.validate()

    def test_tampered_log_even_with_updated_local_hash_fails(self):
        self.value["logs"][0] = self.write("log.json.gz", self.value["logs"][0]["object"], b"tampered")
        with self.assertRaises(CHAIN.Error):
            self.validate()

    def test_key_region_validity_and_prev_hash(self):
        self.keys["region"] = "us-west-2"
        with self.assertRaises(CHAIN.Error):
            self.validate()
        self.keys["region"] = REGION
        self.keys["keys"][0]["valid_until"] = MID
        with self.assertRaises(CHAIN.Error):
            self.validate()
        self.keys["keys"][0]["valid_until"] = END
        self.new["previousDigestHashValue"] = "f" * 64
        self.value["digests"][0] = self.write("new.json.gz", self.new["digestS3Object"], OBS.canonical(self.new))
        with self.assertRaises(CHAIN.Error):
            self.validate()

    def test_sts_bridge_requires_same_complete_selection(self):
        raw, keys = OBS.canonical(self.value), OBS.canonical(self.keys)
        selection = {"schema": OBS.MANIFEST, "deployment_id": self.value["deployment_id"],
                     "accounts": [ACCOUNT], "start": START, "end": END,
                     "files": [{"name": x["name"], "sha256": x["sha256"]} for x in self.value["logs"]]}

        def run():
            selected = OBS.canonical(selection)
            return OBS.parse(CHAIN.analyze_verified_selection(
                self.root, raw, OBS.digest(raw), keys, OBS.digest(keys),
                self.fake_verify, selected, OBS.digest(selected)))

        report = run()
        self.assertEqual(report["sts"]["sessions"], [])
        self.assertEqual(report["chain_report_digest"], OBS.digest(OBS.canonical(report["chain"]) + b"\n"))
        self.assertEqual(report["sts_report_digest"], OBS.digest(OBS.canonical(report["sts"]) + b"\n"))
        self.assertIs(report["admission_authority"], False)
        self.assertIs(report["historical_completeness_proven"], False)
        for field, replacement in (
            ("accounts", ["999999999999"]),
            ("deployment_id", "22222222-2222-4222-8222-222222222222"),
            ("files", [{"name": "extra.json.gz", "sha256": self.value["logs"][0]["sha256"]}]),
        ):
            original = selection[field]
            selection[field] = replacement
            with self.assertRaises(CHAIN.Error):
                run()
            selection[field] = original

    def coverage_fixture(self):
        second = copy.deepcopy(self.value)
        second.update(account="999999999999", region="us-west-2", home_region="us-west-2",
                      prefix="AWSLogs/999999999999/")
        log = second["logs"][0]
        log["object"] = log["object"].replace(ACCOUNT, second["account"]).replace(REGION, second["region"])
        log["name"] = "west-log.json.gz"
        (self.root / log["name"]).write_bytes((self.root / "log.json.gz").read_bytes())
        old, new = copy.deepcopy(self.old), copy.deepcopy(self.new)
        for doc, end, start in ((old, MID, START), (new, END, MID)):
            doc.update(awsAccountId=second["account"],
                       digestS3Object=CHAIN.digest_path(second, OBS.timestamp(end)),
                       previousDigestS3Object=CHAIN.digest_path(second, OBS.timestamp(start)))
        old["logFiles"][0]["s3Object"] = log["object"]
        old_raw = OBS.canonical(old)
        new["previousDigestHashValue"] = hashlib.sha256(old_raw).hexdigest()
        second["digests"] = [
            self.write("west-new.json.gz", new["digestS3Object"], OBS.canonical(new)),
            self.write("west-old.json.gz", old["digestS3Object"], old_raw)]
        chains = [self.value, second]
        manifest = {"schema": CHAIN.COVERAGE_SCHEMA, "deployment_id": self.value["deployment_id"],
                    "delivery_start": START, "delivery_end": END,
                    "expected_streams": [{k: chain[k] for k in CHAIN.STREAM_FIELDS} for chain in chains],
                    "chains": chains}
        keys = {"schema": CHAIN.REGIONAL_KEYS_SCHEMA,
                "bundles": [self.keys, dict(self.keys, region=second["region"])]}
        selection = {"schema": OBS.MANIFEST, "deployment_id": self.value["deployment_id"],
                     "accounts": [ACCOUNT, second["account"]], "start": START, "end": END,
                     "files": [{k: item[k] for k in ("name", "sha256")}
                               for chain in chains for item in chain["logs"]]}
        return manifest, keys, selection

    def run_coverage(self, manifest, keys, selection=None):
        raw, key_raw = OBS.canonical(manifest), OBS.canonical(keys)
        selected = None if selection is None else OBS.canonical(selection)
        return OBS.parse(CHAIN.analyze_coverage(
            self.root, raw, OBS.digest(raw), key_raw, OBS.digest(key_raw), self.fake_verify,
            selected, None if selected is None else OBS.digest(selected)))

    def test_multi_account_region_coverage_and_exact_sts_union(self):
        manifest, keys, selection = self.coverage_fixture()
        report = self.run_coverage(manifest, keys, selection)
        self.assertTrue(report["declared_ordinary_streams_contiguous"])
        self.assertEqual(len(report["streams"]), 2)
        self.assertEqual(len(self.calls), 4)
        self.assertEqual(report["sts"]["accounts"], selection["accounts"])
        self.assertEqual(report["verified_log_files"], selection["files"])
        self.assertIs(report["historical_completeness_proven"], False)
        self.assertIs(report["backfill_coverage_proven"], False)
        self.assertIs(report["admission_authority"], False)
        for stream in report["streams"]:
            self.assertEqual(stream["report_digest"], OBS.digest(OBS.canonical(stream["report"]) + b"\n"))
        selection["files"].pop()
        with self.assertRaises(CHAIN.Error):
            self.run_coverage(manifest, keys, selection)

    def test_coverage_rejects_missing_duplicate_short_and_untrusted_streams(self):
        manifest, keys, selection = self.coverage_fixture()
        for change in ("missing", "duplicate", "short", "extra_expected", "missing_key"):
            altered, altered_keys = copy.deepcopy(manifest), copy.deepcopy(keys)
            if change == "missing":
                altered["chains"].pop()
            elif change == "duplicate":
                altered["chains"][1] = altered["chains"][0]
            elif change == "short":
                altered["chains"][1]["delivery_start"] = MID
            elif change == "extra_expected":
                altered["expected_streams"][1]["trail"] = "other-trail"
            else:
                altered_keys["bundles"].pop()
            with self.subTest(change=change), self.assertRaises(CHAIN.Error):
                self.run_coverage(altered, altered_keys, selection)

    def test_coverage_applies_aggregate_digest_and_decompressed_bounds(self):
        from unittest.mock import patch
        manifest, keys, selection = self.coverage_fixture()
        with patch.object(CHAIN, "MAX_DIGESTS", 3), self.assertRaises(CHAIN.Error):
            self.run_coverage(manifest, keys, selection)
        one_stream_bytes = sum(len(gzip.decompress((self.root / item["name"]).read_bytes()))
                               for item in self.value["digests"] + self.value["logs"])
        with patch.object(CHAIN, "MAX_TOTAL", one_stream_bytes), self.assertRaises(CHAIN.Error):
            self.run_coverage(manifest, keys, selection)

    def test_verified_empty_log_selection_is_observation_only(self):
        self.old["logFiles"] = []
        old_raw = OBS.canonical(self.old)
        self.new["previousDigestHashValue"] = hashlib.sha256(old_raw).hexdigest()
        self.value["digests"] = [
            self.write("new.json.gz", self.new["digestS3Object"], OBS.canonical(self.new)),
            self.write("old.json.gz", self.old["digestS3Object"], old_raw)]
        self.value["logs"] = []
        raw, keys = OBS.canonical(self.value), OBS.canonical(self.keys)
        selection = OBS.canonical({"schema": OBS.MANIFEST, "deployment_id": self.value["deployment_id"],
                                  "accounts": [ACCOUNT], "start": START, "end": END, "files": []})
        result = OBS.parse(CHAIN.analyze_verified_selection(
            self.root, raw, OBS.digest(raw), keys, OBS.digest(keys), self.fake_verify,
            selection, OBS.digest(selection)))
        self.assertEqual(result["sts"]["files"], 0)
        self.assertIs(result["historical_completeness_proven"], False)
        with self.assertRaises(OBS.ObservationError):
            OBS.analyze(self.root, selection, OBS.digest(selection))

    def test_starting_digest_is_valid_only_at_lower_boundary(self):
        for field in ("previousDigestS3Bucket", "previousDigestS3Object",
                      "previousDigestHashValue", "previousDigestHashAlgorithm",
                      "previousDigestSignature"):
            self.old[field] = None
        old_raw = OBS.canonical(self.old)
        self.new["previousDigestHashValue"] = hashlib.sha256(old_raw).hexdigest()
        self.value["digests"] = [
            self.write("new.json.gz", self.new["digestS3Object"], OBS.canonical(self.new)),
            self.write("old.json.gz", self.old["digestS3Object"], old_raw)]
        report = self.validate()
        self.assertTrue(report["digests"][-1]["starts_chain"])
        self.assertTrue(self.calls[-1][0].endswith(b"\nnull"))
        self.value["delivery_start"] = "2025-12-31T23:00:00Z"
        with self.assertRaises(CHAIN.Error):
            self.validate()

    def test_backfill_uses_generation_key_and_includes_supplemental_log(self):
        raw = b'{"Records":[]}'
        object_key = self.value["logs"][0]["object"].replace("_example", "_late")
        self.value["logs"].append(self.write("late.json.gz", object_key, raw))
        backfill = self.document(START, MID, "0" * 64, SIG0, [{
            "s3Bucket": self.value["bucket"], "s3Object": object_key,
            "hashAlgorithm": "SHA-256", "hashValue": hashlib.sha256(raw).hexdigest()}])
        backfill["digestS3Object"] = CHAIN.digest_path(self.value, OBS.timestamp(MID), backfill=True)
        for field in ("previousDigestS3Bucket", "previousDigestS3Object",
                      "previousDigestHashValue", "previousDigestHashAlgorithm",
                      "previousDigestSignature"):
            backfill[field] = None
        generated = "2026-02-01T00:00:00.000Z"
        fingerprint = "b" * 32
        backfill["digestPublicKeyFingerprint"] = fingerprint
        self.keys["keys"].append(dict(self.keys["keys"][0], fingerprint=fingerprint,
                                      valid_from="2026-01-31T00:00:00Z",
                                      valid_until="2026-02-02T00:00:00Z"))
        item = self.write("backfill.json.gz", backfill["digestS3Object"], OBS.canonical(backfill))
        item.update(signature=SIG0, generated_at=generated)
        self.value["backfills"] = [item]
        report = self.validate()
        self.assertEqual(len(report["verified_log_files"]), 2)
        self.assertEqual(report["backfills"][0]["fingerprint"], fingerprint)
        self.assertTrue(self.calls[-1][0].endswith(b"\nnull"))
        self.assertIs(report["backfill_coverage_proven"], False)
        item["generated_at"] = MID
        with self.assertRaises(CHAIN.Error):
            self.validate()
        item["generated_at"] = generated
        self.value["logs"].pop()
        with self.assertRaises(CHAIN.Error):
            self.validate()

    def test_partial_null_predecessor_fails(self):
        self.new["previousDigestSignature"] = None
        self.value["digests"][0] = self.write("new.json.gz", self.new["digestS3Object"],
                                             OBS.canonical(self.new))
        with self.assertRaises(CHAIN.Error):
            self.validate()

    def test_owner_history_comparison_does_not_infer_role_purpose(self):
        role, old, other = ("AROAABCDEFGHIJKLMNOP", "AROAZYXWVUTSRQPONM",
                            "AROA1234567890123456")
        def entry(role_id, purpose, allowed):
            return {"account": ACCOUNT, "role_id": role_id, "purpose": purpose,
                    "dispatch_allowed": allowed}
        history = {"evidence_id": self.value["deployment_id"],
                   "attestor_id": "22222222-2222-4222-8222-222222222222",
                   "evidence_digest": "sha256:" + "a" * 64,
                   "entries": [entry(role, "generation", True), entry(old, "legacy", False)]}
        def observed(role_id):
            return {"account": ACCOUNT, "role_id": role_id,
                    "identity_digest": OBS.role_digest(ACCOUNT, role_id)}
        sts = {"accounts": [ACCOUNT], "deployment_id": self.value["deployment_id"],
               "observed_roles": [observed(old), observed(other)],
               "end": END, "gaps": {"observed_use_without_issuance": 1},
               "sessions": [{"identity_digest": OBS.role_digest(ACCOUNT, role),
                             "expiry_status_at_selection_end": "potentially_unexpired"}],
               "unmatched_session_use": [{"identity_digest": OBS.role_digest(ACCOUNT, old)}]}
        inventory = {name: [] for name in CHAIN.transport.COLLECTIONS}
        inventory["RoleDetailList"] = [{"RoleId": other, "RoleName": "reused",
                                        "Arn": f"arn:aws:iam::{ACCOUNT}:role/reused"}]
        iam = {"schema": CHAIN.transport.SCHEMA, "deployment_id": self.value["deployment_id"],
               "account": ACCOUNT, "started_at": 10, "ended_at": 11,
               "inventory": inventory, "inventory_digest": OBS.digest(OBS.canonical(inventory)),
               "admission_authority": False}
        def run():
            raw, snapshot = OBS.canonical(history), OBS.canonical(iam)
            return CHAIN.compare_principal_history(sts, raw, OBS.digest(raw),
                                                   (1, [(snapshot, OBS.digest(snapshot))]))
        report = run()
        self.assertEqual(report["dispatch_allowed_missing_from_iam_snapshot"],
                         [OBS.role_digest(ACCOUNT, role)])
        self.assertEqual(report["unclassified_observed_roles"],
                         [dict(observed(other), present_in_iam_snapshot=True)])
        self.assertEqual(report["unclassified_current_iam_role_count"], 1)
        self.assertEqual(report["session_assessment_at"], END)
        self.assertEqual(set(report["roles_requiring_session_review"]),
                         {OBS.role_digest(ACCOUNT, role), OBS.role_digest(ACCOUNT, old)})
        self.assertEqual(report["unresolved_archive_gaps"], {"observed_use_without_issuance": 1})
        self.assertIs(report["admission_authority"], False)
        self.assertIs(report["owner_registry_state_proven"], False)
        self.assertTrue(any(row["role_id"] == old and row["observed_in_selected_sts_history"]
                            and not row["present_in_iam_snapshot"] for row in report["registered_roles"]))
        iam["deployment_id"] = history["attestor_id"]
        with self.assertRaises(CHAIN.Error):
            run()
        iam["deployment_id"] = self.value["deployment_id"]
        history["entries"].append(history["entries"][0])
        with self.assertRaises(CHAIN.Error):
            run()

    def test_real_rsa_transport_rejects_changed_message(self):
        path = shutil.which("openssl")
        if not path:
            self.skipTest("OpenSSL 3 not installed")
        exe = Path(path).resolve()
        key = self.root / "private-test.pem"
        public = self.root / "public.der"
        data, signature = self.root / "data", self.root / "sig"
        data.write_bytes(b"fixture message")
        env = {"OPENSSL_CONF": "/dev/null", "LC_ALL": "C"}
        for args in (
            ["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", str(key)],
            ["rsa", "-in", str(key), "-RSAPublicKey_out", "-outform", "DER", "-out", str(public)],
            ["dgst", "-sha256", "-sign", str(key), "-out", str(signature), str(data)],
        ):
            subprocess.run([str(exe), *args], env=env, check=True, capture_output=True, timeout=30)
        verifier = CHAIN.OpenSslVerifier(exe, OBS.digest(exe.read_bytes()))
        verifier(public.read_bytes(), data.read_bytes(), signature.read_bytes().hex())
        with self.assertRaises((CHAIN.Error, CHAIN.transport.ObservationError)):
            verifier(public.read_bytes(), b"altered", signature.read_bytes().hex())


if __name__ == "__main__":
    unittest.main()
