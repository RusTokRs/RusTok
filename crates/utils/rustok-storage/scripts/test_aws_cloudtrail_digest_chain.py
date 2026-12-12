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
