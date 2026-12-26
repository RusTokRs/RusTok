#!/usr/bin/env python3
"""Disposable HTTPS OCI, Cosign, mTLS workers and PostgreSQL admission rehearsal.

Use Cosign 3.x with legacy OCI signatures; this fixture uses ephemeral local
keys and an explicitly private key-only trust policy, never production secrets.
Start after publication: the owner seeds only the catalog read projection.
"""
import argparse
import base64
import importlib.util
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlencode

REPO = Path(__file__).resolve().parents[2]
SUPPORT = REPO / "crates/workers/rustok-registry-validation-worker/tests/support/run_private_registry_pull_fixture.py"
SPEC = importlib.util.spec_from_file_location("private_registry_fixture", SUPPORT)
fixture = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fixture)
MEDIA = "application/vnd.rustok.wasm.component.v1+wasm"
MANIFEST = "application/vnd.oci.image.manifest.v1+json"
BUILDER = "https://fixture.rustok.invalid/builder"
SOURCE = "https://fixture.rustok.invalid/source"
BUILD_TYPE = "https://rustok.dev/build/wasm/v1"
SLUG = "signed_private_module"
REPOSITORY = "rustok/private-signed"
OTHER_REPOSITORY = "rustok/other-private"
TRANSPARENT_REPOSITORY = "rustok/marketplace"
ROUTING_TEST = "routed_verification_isolates_live_oci_evidence"
TEST = "services::artifact_initial_admission::mounted_tests::mounted_signed_private_admission_verifies_real_cosign_cas_and_replay"


def write_json(path, data):
    path.write_bytes(fixture.compact(data))
    path.chmod(0o600)


def issue(root, name, server):
    csr = root / f"{name}.csr"
    ext = root / f"{name}.ext"
    fixture.run("openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", f"/CN={name}",
                "-keyout", str(root / f"{name}.key"), "-out", str(csr))
    ext.write_text("basicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\n" +
                   ("extendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n"
                    if server else "extendedKeyUsage=clientAuth\n"))
    fixture.run("openssl", "x509", "-req", "-in", str(csr), "-CA", str(root / "ca.pem"),
                "-CAkey", str(root / "ca.key"), "-CAcreateserial", "-days", "2",
                "-extfile", str(ext), "-out", str(root / f"{name}.pem"))


def docker_config(root, name, registry, credential):
    folder = root / name
    folder.mkdir(mode=0o700)
    write_json(folder / "config.json", {"auths": {registry: {
        "auth": base64.b64encode(credential.encode()).decode()}}})
    return folder


def leb128(value):
    result = bytearray()
    while value >= 128:
        result.append((value & 127) | 128)
        value >>= 7
    result.append(value)
    return bytes(result)


def publish(root, port, credential, label, index):
    repository = (OTHER_REPOSITORY if label == "unapproved_repository" else
                  TRANSPARENT_REPOSITORY if label == "transparent_without_log" else REPOSITORY)
    custom = b"\x07fixture" + label.encode() + bytes(150_000)
    payload = b"\x00asm\x0d\x00\x01\x00\x00" + leb128(len(custom)) + custom
    descriptor = {
        "schema_version": 4, "slug": SLUG, "version": f"1.0.{index}",
        "payload_kind": "wasm_component", "module_kind": "optional",
        "runtime_abi": "rustok:module/runtime@1", "platform_compatibility": "*",
        "entrypoint": "module.wasm", "artifact_digest": fixture.digest(payload),
        "permissions": [{"key": SLUG + ".read", "localizations": [
            {"locale": "en", "label": "Read signed fixture", "description": "Read signed fixture permission"}]}],
    }
    config = fixture.compact(descriptor)
    for blob in (config, payload):
        status, headers, _ = fixture.request(root, port, "POST",
            f"/v2/{repository}/blobs/uploads/", credential, b"")
        assert status == 202
        location = fixture.checked_upload_location(headers["location"], port)
        location += ("&" if "?" in location else "?") + urlencode({"digest": fixture.digest(blob)})
        status, _, _ = fixture.request(root, port, "PUT", location, credential, blob,
                                       "application/octet-stream")
        assert status == 201
    manifest = fixture.compact({"schemaVersion": 2, "mediaType": MANIFEST,
        "config": {"mediaType": "application/vnd.rustok.module.descriptor.v1+json",
                   "size": len(config), "digest": fixture.digest(config)},
        "layers": [{"mediaType": MEDIA, "size": len(payload), "digest": fixture.digest(payload)}]})
    digest = fixture.digest(manifest)
    status, headers, _ = fixture.request(root, port, "PUT",
        f"/v2/{repository}/manifests/fixture-{index}", credential, manifest, MANIFEST)
    assert status == 201 and headers.get("docker-content-digest") == digest
    assert fixture.request(root, port, "GET", f"/v2/{repository}/manifests/{digest}")[0] == 401
    payload_file = f"payload-{label}.bin"
    (root / payload_file).write_bytes(payload)
    return {"label": label, "reference": {"registry": f"127.0.0.1:{port}",
            "repository": repository, "digest": digest}, "descriptor": descriptor,
            "media_type": MEDIA, "payload_file": payload_file}


def sign(root, cosign, env, artifact):
    label, reference = artifact["label"], artifact["reference"]
    if label == "unsigned":
        return
    locator = "{registry}/{repository}@{digest}".format(**reference)
    key = root / ("wrong-key" if label == "wrong_key" else "key") / "cosign.key"
    # Fixture-local signing only. The production signing adapter is not
    # configured by this test; it retains its normal transparency policy.
    common = ["--key", str(key), "--tlog-upload=false", "--use-signing-config=false",
              "--new-bundle-format=false", "--yes"]
    def invoke(command, *args):
        with (root / "signing.log").open("ab") as log:
            subprocess.run([str(cosign), command, *common, *args, locator],
                           env=env, cwd=root, stdout=log, stderr=log, check=True, timeout=90)
    invoke("sign", "--registry-referrers-mode=legacy", "--bundle", str(root / f"{label}.sig.bundle"))
    predicates = [
        ("slsa", "https://slsa.dev/provenance/v1", {
            "buildDefinition": {"buildType": BUILD_TYPE, "externalParameters": {
                "source": {"uri": SOURCE, "ref": "refs/heads/main"}}},
            "runDetails": {"builder": {"id": BUILDER if label != "bad_provenance"
                                      else "https://fixture.rustok.invalid/untrusted"}}}),
        ("sbom", "https://cyclonedx.org/bom", {
            "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
            "metadata": {"component": {"type": "application", "name": SLUG,
                "licenses": [{"license": {"id": "GPL-3.0-only" if label == "bad_sbom" else "MIT"}}]}},
            "components": []}),
    ]
    for name, kind, value in predicates:
        predicate = root / f"{label}-{name}.json"
        write_json(predicate, value)
        invoke("attest", "--bundle", str(root / f"{label}.{name}.bundle"),
               "--type", kind, "--predicate", str(predicate))


def listener_env(root, prefix, name, port, timeout, size):
    return {f"{prefix}_LISTEN_ADDR": f"127.0.0.1:{port}",
            f"{prefix}_SERVER_CERT_PEM": str(root / f"{name}.pem"),
            f"{prefix}_SERVER_KEY_PEM": str(root / f"{name}.key"),
            f"{prefix}_CLIENT_CA_PEM": str(root / "ca.pem"),
            f"{prefix}_REQUEST_TIMEOUT_MS": str(timeout),
            f"{prefix}_CONCURRENCY_LIMIT": "2",
            f"{prefix}_MAX_MESSAGE_SIZE": str(size)}


def wait_port(process, port):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError("fixture service exited before listening")
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.5):
                return
        except OSError:
            time.sleep(0.05)
    raise RuntimeError("fixture service did not listen")


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def run(args, root):
    fixture.generate_tls(root)
    issue(root, "verifier", True)
    issue(root, "verify-client", False)
    (root / "stage").mkdir(mode=0o700)
    (root / "cas").mkdir(mode=0o700)
    credentials = {user: secrets.token_hex(24) for user in ("publisher", "pull", "verifier")}
    for user, password in credentials.items():
        fixture.make_htpasswd(root / f"{user}.htpasswd", user, password)
    htpasswd = root / "htpasswd"
    htpasswd.write_bytes(b"".join((root / f"{user}.htpasswd").read_bytes() for user in credentials))
    htpasswd.chmod(0o600)
    port = fixture.free_port()
    registry = f"127.0.0.1:{port}"
    write_json(root / "registry.json", {"version": "0.1", "log": {"level": "error"},
        "storage": {"filesystem": {"rootdirectory": str(root / "registry-data")}},
        "http": {"addr": registry, "relativeurls": True,
                 "tls": {"certificate": str(root / "registry.pem"), "key": str(root / "registry.key")}},
        "auth": {"htpasswd": {"realm": "disposable-fixture", "path": str(htpasswd)}}})
    processes = []
    pg_data = root / "pg"
    def spawn(name, command, env=None):
        with (root / f"{name}.log").open("wb") as log:
            process = subprocess.Popen(command, env=env, stdout=log, stderr=log)
        processes.append(process)
        return process
    try:
        registry_process = spawn("registry", [str(args.registry), "serve", str(root / "registry.json")])
        wait_port(registry_process, port)
        publisher = "publisher:" + credentials["publisher"]
        # Verify registry authentication and hostname with our disposable CA.
        assert fixture.request(root, port, "GET", "/v2/", publisher)[0] == 200
        publisher_docker = docker_config(root, "publisher-docker", registry, publisher)
        verifier_docker = docker_config(root, "verifier-docker", registry, "verifier:" + credentials["verifier"])
        env = {"HOME": str(root), "DOCKER_CONFIG": str(publisher_docker),
               "SSL_CERT_FILE": str(root / "ca.pem"), "TUF_ROOT": str(root / "tuf"), "COSIGN_PASSWORD": ""}
        for name in ("key", "wrong-key"):
            key_dir = root / name
            key_dir.mkdir(mode=0o700)
            subprocess.run([str(args.cosign), "generate-key-pair"], env=env, cwd=key_dir,
                           check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=30)
        artifacts = []
        for index, label in enumerate(("valid", "unsigned", "wrong_key", "bad_provenance",
                                       "bad_sbom", "unapproved_repository", "fresh_after_loss",
                                       "transparent_without_log")):
            artifact = publish(root, port, publisher, label, index)
            sign(root, args.cosign, env, artifact)
            artifacts.append(artifact)
            print(f"Prepared OCI fixture: {label}", flush=True)

        repos = [{"registry": registry, "repository": repo} for repo in (REPOSITORY, OTHER_REPOSITORY, TRANSPARENT_REPOSITORY)]
        broker = root / "pull-broker"
        broker.write_text(f"""#!{sys.executable}
import json, sys, time
request = json.load(sys.stdin)
assert request["contract"] == "rustok.registry_credential.pull.request"
assert request["registry"] == {registry!r}
assert request["repository"] in {(REPOSITORY, OTHER_REPOSITORY, TRANSPARENT_REPOSITORY)!r}
assert request["minimum_ttl_seconds"] == 360
with open({str(root / "pull.calls")!r}, "a") as log:
    log.write("pull\\n")
json.dump({{"contract":"rustok.registry_credential.pull.response",
    "registry":request["registry"],"repository":request["repository"],
    "username":"pull","password":{credentials["pull"]!r},
    "expires_at_unix_seconds":int(time.time())+600}}, sys.stdout)
""")
        broker.chmod(0o700)
        pull_port, verify_port = fixture.free_port(), fixture.free_port()
        pull_env = listener_env(root, "RUSTOK_REGISTRY_PULL", "worker", pull_port, 360000, 524288)
        pull_env.update({"RUSTOK_INSTANCE_ROOT": str(root),
            "RUSTOK_REGISTRY_PULL_PEER_POLICY_JSON": json.dumps([{
                "peer_fingerprint": (root / "allowed.fingerprint").read_text().strip(),
                "repositories": repos}]),
            "RUSTOK_REGISTRY_PULL_CREDENTIAL_BROKER": broker.name,
            "RUSTOK_REGISTRY_PULL_CREDENTIAL_BROKER_DIGEST": fixture.digest(broker.read_bytes()),
            "SSL_CERT_FILE": str(root / "ca.pem"), "TMPDIR": str(root / "stage")})
        pull = spawn("pull", [str(args.pull_worker)], pull_env)
        wait_port(pull, pull_port)
        policy = {"repositories": [repos[0]], "trust_policy_revision": 3, "capability_policy_revision": 5,
            "trust_root": {"active": {"kind": "private_kms_key",
                "key_reference": str(root / "key/cosign.pub"), "signer_identity": "fixture-first-party"}},
            "allowed_builders": [BUILDER], "allowed_source_repositories": [SOURCE],
            "allowed_source_refs": ["refs/heads/main"], "allowed_build_types": [BUILD_TYPE],
            "allowed_licenses": ["MIT"], "allowed_cyclonedx_spec_versions": ["1.6"],
            "maximum_vulnerability_severity": "medium"}
        # The same signed local-key artifact in the other repository must
        # pass ordinary transparency validation, never the private policy.
        transparent = {**policy, "repositories": [repos[2]], "trust_root": {"active": {
            "kind": "kms_key", "key_reference": str(root / "key/cosign.pub"),
            "signer_identity": "fixture-marketplace", "require_transparency_bundle": True}}}
        verify_env = listener_env(root, "RUSTOK_VERIFICATION", "verifier", verify_port, 120000, 1048576)
        verify_env.update({"RUSTOK_VERIFICATION_POLICIES_JSON": json.dumps([policy, transparent]),
            "RUSTOK_COSIGN_PROGRAM": str(args.cosign),
            "RUSTOK_COSIGN_PROGRAM_DIGEST": fixture.digest(args.cosign.read_bytes()),
            "RUSTOK_COSIGN_ENV_NAMES_JSON": '["DOCKER_CONFIG","SSL_CERT_FILE"]',
            "DOCKER_CONFIG": str(verifier_docker), "SSL_CERT_FILE": str(root / "ca.pem")})
        verifier = spawn("verifier", [str(args.verification_worker)], verify_env)
        wait_port(verifier, verify_port)
        pg_port = fixture.free_port()
        subprocess.run([str(args.pg_bindir / "initdb"), "-D", str(pg_data), "-L", str(args.pg_sharedir),
            "--encoding=UTF8", "--no-locale", "-A", "trust", "-U", "fixture"],
            check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        subprocess.run([str(args.pg_bindir / "pg_ctl"), "-D", str(pg_data), "-l", str(root / "pg.log"),
            "-o", f"-h 127.0.0.1 -p {pg_port} -c unix_socket_directories=''", "-w", "start"], check=True)
        write_json(root / "fixture.json", {"pull_endpoint": f"https://127.0.0.1:{pull_port}",
            "verification_endpoint": f"https://127.0.0.1:{verify_port}", "artifacts": artifacts})
        test_env = dict(os.environ, RUSTOK_SIGNED_ADMISSION_FIXTURE=str(root),
                        RUSTOK_SIGNED_ADMISSION_POSTGRES_URL=f"postgresql://fixture@127.0.0.1:{pg_port}/postgres",
                        RUST_MIN_STACK="8388608")
        test_name = ROUTING_TEST if args.verification_only else TEST
        cargo_args = (["-p", "rustok-verification-worker", "--test", "routing_live"]
                      if args.verification_only else ["-p", "rustok-server", "--no-default-features", "--lib"])
        command = ([str(args.test_binary), test_name, "--exact", "--ignored", "--nocapture"]
                   if args.test_binary else ["cargo", "test", *cargo_args,
                       test_name, "--", "--exact", "--ignored", "--nocapture"])
        print("Running mounted verifier routing test" if args.verification_only
              else "Running mounted admission and durable replay test", flush=True)
        test = subprocess.Popen(command, env=test_env, cwd=REPO)
        processes.append(test)
        while test.poll() is None:
            if (root / "stop-workers").exists() and not (root / "workers-stopped").exists():
                stop(pull)
                stop(verifier)
                (root / "workers-stopped").touch()
            time.sleep(0.1)
        if test.returncode or not (root / "workers-stopped").exists():
            raise RuntimeError(f"mounted admission test did not complete the worker-loss boundary: {test.returncode}")
    except BaseException:
        # These logs contain only disposable fixture data; omit credential files.
        for name in ("registry", "pull", "verifier", "signing", "pg"):
            path = root / f"{name}.log"
            if path.exists():
                print(f"--- {name} ---\n{path.read_text(errors='replace')[-6000:]}", file=sys.stderr)
        raise
    finally:
        for process in reversed(processes):
            stop(process)
        # Also settle a server that started but whose pg_ctl acknowledgement
        # failed. This root belongs exclusively to this fixture.
        if (pg_data / "postmaster.pid").exists():
            subprocess.run([str(args.pg_bindir / "pg_ctl"), "-D", str(pg_data), "-m", "immediate",
                            "-w", "stop"], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("registry", "cosign", "pull-worker", "verification-worker", "pg-bindir", "pg-sharedir"):
        parser.add_argument("--" + name, type=lambda value: Path(value).resolve(strict=True), required=True)
    parser.add_argument("--test-binary", type=lambda value: Path(value).resolve(strict=True))
    parser.add_argument("--verification-only", action="store_true", help="Exercise the actual routed verifier over mTLS without linking the server")
    args = parser.parse_args()
    def terminate(_signum, _frame):
        raise KeyboardInterrupt("fixture termination requested")
    signal.signal(signal.SIGTERM, terminate)
    with tempfile.TemporaryDirectory(prefix="rustok-signed-admission-") as directory:
        run(args, Path(directory))


if __name__ == "__main__":
    main()
