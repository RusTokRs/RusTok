#!/usr/bin/env python3
"""Exercise the real Rust publisher + independent verifier on disposable TLS
Distribution and Vault Transit. Optional owner modes add the real migrated
PostgreSQL writer; platform mode includes a local test-only build supervisor.
No production identity, token or registry is read.

Usage: python3 scripts/verify/run-kms-publication-fixture.py \
  /absolute/path/to/docker-registry /absolute/path/to/cosign /absolute/path/to/vault
"""
import argparse
import asyncio
import base64
import importlib.util
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

REPO = Path(__file__).resolve().parents[2]
SUPPORT = REPO / "crates/workers/rustok-registry-validation-worker/tests/support/run_private_registry_pull_fixture.py"
SPEC = importlib.util.spec_from_file_location("registry_fixture", SUPPORT)
fixture = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fixture)
PLATFORM_SUPPORT = SUPPORT.with_name("platform_build_fixture.py")
PLATFORM_SPEC = importlib.util.spec_from_file_location("platform_fixture", PLATFORM_SUPPORT)
platform_fixture = importlib.util.module_from_spec(PLATFORM_SPEC)
PLATFORM_SPEC.loader.exec_module(platform_fixture)
SANDBOX_SUPPORT = SUPPORT.with_name("sandbox_worker_fixture.py")
SANDBOX_SPEC = importlib.util.spec_from_file_location("sandbox_worker_fixture", SANDBOX_SUPPORT)
sandbox_fixture = importlib.util.module_from_spec(SANDBOX_SPEC)
SANDBOX_SPEC.loader.exec_module(sandbox_fixture)
REPOSITORY = "rustok/kms-fixture"
KEY = "rustok-fixture-release"


def write_json(path, value):
    path.write_bytes(fixture.compact(value))
    path.chmod(0o600)


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def vault_request(address, ca, token, method, path, body=None):
    request = urllib.request.Request(address + "/v1/" + path, method=method,
        headers={"X-Vault-Token": token, "Content-Type": "application/json"},
        data=fixture.compact(body) if body is not None else None)
    # Disable ambient proxy use; the fixture is strictly local and TLS-verified.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}),
        urllib.request.HTTPSHandler(context=ssl.create_default_context(cafile=str(ca))))
    with opener.open(request, timeout=10) as response:
        payload = response.read()
        return json.loads(payload) if payload else None


def wait_ready(process, probe):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError("fixture process exited before readiness")
        try:
            if probe():
                return
        except (OSError, urllib.error.URLError):
            pass
        time.sleep(0.05)
    raise RuntimeError("fixture readiness deadline exceeded")


def build_test_binary(package, test_name="kms_publication_live", features=None):
    # Capture the actual executable identity so tests never contend for Cargo's
    # build lock after the disposable provider credentials have been issued.
    command = ["cargo", "test", "--locked", "-p", package,
        "--test", test_name, "--no-run", "--message-format=json-render-diagnostics"]
    if features:
        command += ["--features", features]
    result = subprocess.run(command, cwd=REPO, check=True, stdout=subprocess.PIPE, text=True)
    executables = []
    for line in result.stdout.splitlines():
        message = json.loads(line)
        if (message.get("reason") == "compiler-artifact" and message.get("executable")
                and message.get("target", {}).get("name") == test_name
                and "test" in message["target"]["kind"]):
            executables.append(Path(message["executable"]).resolve(strict=True))
    if len(executables) != 1:
        raise RuntimeError(f"expected exactly one integration test binary for {package}")
    return executables[0]


def start_pull_worker(args, root, env, registry_host):
    pull_port = fixture.free_port()
    pull_root = root / "pull-instance"
    pull_root.mkdir()
    (pull_root / "pull-broker").write_bytes((root / "pull-broker").read_bytes())
    (pull_root / "pull-broker").chmod(0o700)
    # The second CA-issued client is approved only on this
    # pull endpoint; verifier calls retain the first identity.
    client_fingerprint = fixture.digest(subprocess.check_output(["openssl", "x509", "-in", str(root / "denied.pem"), "-outform", "DER"]))
    pull_env = {**env, "RUSTOK_INSTANCE_ROOT": str(pull_root),
        "RUSTOK_REGISTRY_PULL_CREDENTIAL_BROKER": "pull-broker",
        "RUSTOK_REGISTRY_PULL_CREDENTIAL_BROKER_DIGEST": fixture.digest((pull_root / "pull-broker").read_bytes()),
        "RUSTOK_REGISTRY_PULL_LISTEN_ADDR": f"127.0.0.1:{pull_port}",
        "RUSTOK_REGISTRY_PULL_SERVER_CERT_PEM": str(root / "worker.pem"),
        "RUSTOK_REGISTRY_PULL_SERVER_KEY_PEM": str(root / "worker.key"),
        "RUSTOK_REGISTRY_PULL_CLIENT_CA_PEM": str(root / "ca.pem"),
        "RUSTOK_REGISTRY_PULL_MAX_MESSAGE_SIZE": "524288",
        "RUSTOK_REGISTRY_PULL_CONCURRENCY_LIMIT": "2",
        "RUSTOK_REGISTRY_PULL_REQUEST_TIMEOUT_MS": "360000",
        "RUSTOK_REGISTRY_PULL_PEER_POLICY_JSON": json.dumps([{"peer_fingerprint":client_fingerprint,"repositories":[{"registry":registry_host,"repository":REPOSITORY}]}]),
    }
    with (root / "pull-worker.log").open("wb") as log:
        pull_worker = subprocess.Popen([str(args.pull_worker)], env=pull_env, stdout=log, stderr=log)
    def pull_probe():
        with socket.create_connection(("127.0.0.1", pull_port), timeout=0.5):
            return True
    try:
        wait_ready(pull_worker, pull_probe)
    except BaseException:
        stop(pull_worker)
        raise
    return pull_worker, f"https://127.0.0.1:{pull_port}"

def run_owner_publication(args, root, env, registry_host, test_binary):
    """Mount the actual registry worker and verifier on one migrated database.

    The Rust test drives owner commands. The external crash scenario injects a
    failed result transaction and advances the disposable claim clock age only.
    """
    pg_data = root / "pg-data"
    pg_port = fixture.free_port()
    pg_url = f"postgresql://fixture@127.0.0.1:{pg_port}/postgres"
    subprocess.run([str(args.pg_bindir / "initdb"), "-D", str(pg_data), "-L", str(args.pg_sharedir),
        "--encoding=UTF8", "--no-locale", "-A", "trust", "-U", "fixture"], check=True,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    verifier = None
    denied_verifier = None
    pull_worker = None
    try:
        subprocess.run([str(args.pg_bindir / "pg_ctl"), "-D", str(pg_data), "-l", str(root / "pg.log"),
            "-o", f"-h 127.0.0.1 -p {pg_port} -c unix_socket_directories=''", "-w", "start"], check=True)
        # Run the real, linked Core installation migration inventory, not
        # hand-authored fixture tables or SQL seeds.
        migrate_env = {**sandbox_fixture.without_sandbox_environment(os.environ), "DATABASE_URL": pg_url}
        with (root / "migration.log").open("wb") as log:
            result = subprocess.run([str(args.migrate), "up"], env=migrate_env, cwd=REPO, stdout=log, stderr=log)
        if result.returncode != 0:
            print((root / "migration.log").read_text()[-4000:], file=sys.stderr)
            result.check_returncode()
        verify_port = fixture.free_port()
        verify_env = {**env, "RUSTOK_VERIFICATION_LISTEN_ADDR": f"127.0.0.1:{verify_port}",
            "RUSTOK_VERIFICATION_SERVER_CERT_PEM": str(root / "worker.pem"),
            "RUSTOK_VERIFICATION_SERVER_KEY_PEM": str(root / "worker.key"),
            "RUSTOK_VERIFICATION_CLIENT_CA_PEM": str(root / "ca.pem"),
            "RUSTOK_VERIFICATION_REQUEST_TIMEOUT_MS": "90000", "RUSTOK_VERIFICATION_CONCURRENCY_LIMIT": "2",
            "RUSTOK_VERIFICATION_MAX_MESSAGE_SIZE": "1048576",
            "RUSTOK_VERIFICATION_POLICIES_JSON": json.dumps([json.loads((root / "policy.json").read_bytes())]),
            "RUSTOK_COSIGN_PROGRAM": str(args.cosign),
            "RUSTOK_COSIGN_PROGRAM_DIGEST": fixture.digest(args.cosign.read_bytes())}
        with (root / "verifier.log").open("wb") as log:
            verifier = subprocess.Popen([str(args.verification_worker)], env=verify_env, stdout=log, stderr=log)
        def probe():
            with socket.create_connection(("127.0.0.1", verify_port), timeout=0.5):
                return True
        wait_ready(verifier, probe)
        test_env = {**env, "RUSTOK_INSTANCE_ROOT": str(root / "instance"),
            "RUSTOK_OWNER_PUBLICATION_WORKER": str(args.owner_worker),
            "RUSTOK_REGISTRY_VALIDATION_DATABASE_URL": pg_url,
            "RUSTOK_REGISTRY_VALIDATION_STORAGE_CONFIG_JSON": '{"driver":"local"}',
            "RUSTOK_REGISTRY_VALIDATION_WORKER_ID": "fixture-validation-worker",
            "RUSTOK_REGISTRY_VALIDATION_POLL_DELAY_MS": "100",
            "RUSTOK_REGISTRY_VALIDATION_VERIFICATION_ENDPOINT": f"https://127.0.0.1:{verify_port}",
            "RUSTOK_REGISTRY_VALIDATION_VERIFICATION_CLIENT_CERT_PEM": str(root / "allowed.pem"),
            "RUSTOK_REGISTRY_VALIDATION_VERIFICATION_CLIENT_KEY_PEM": str(root / "allowed.key"),
            "RUSTOK_REGISTRY_VALIDATION_VERIFICATION_SERVER_CA_PEM": str(root / "ca.pem"),
            "RUSTOK_REGISTRY_VALIDATION_VERIFICATION_SERVER_DOMAIN": "localhost",
            "RUSTOK_REGISTRY_VALIDATION_REGISTRY_CREDENTIAL_BROKER": "broker",
            "RUSTOK_REGISTRY_VALIDATION_REGISTRY_CREDENTIAL_BROKER_DIGEST": fixture.digest((root / "broker").read_bytes()),
            "RUSTOK_REGISTRY_VALIDATION_REGISTRY_ID": "fixture-registry",
            "RUSTOK_REGISTRY_VALIDATION_TRUST_POLICY_REVISION": "3",
            "RUSTOK_REGISTRY_VALIDATION_CAPABILITY_POLICY_REVISION": "5",
            "RUSTOK_REGISTRY_VALIDATION_BUILD_SERVICE_ISSUER_IDENTITY": "fixture-build-service",
            "RUSTOK_REGISTRY_VALIDATION_BUILD_SERVICE_POLICY_REVISION": "fixture-policy",
            "RUSTOK_REGISTRY_VALIDATION_ALLOY_PUBLICATION_REGISTRY": registry_host,
            "RUSTOK_REGISTRY_VALIDATION_ALLOY_PUBLICATION_REPOSITORY": REPOSITORY,
            "RUSTOK_REGISTRY_VALIDATION_COSIGN_PROGRAM": "cosign",
            "RUSTOK_REGISTRY_VALIDATION_COSIGN_PROGRAM_DIGEST": fixture.digest(args.cosign.read_bytes()),
            "RUSTOK_REGISTRY_VALIDATION_COSIGN_KEY_REFERENCE": f"hashivault://{KEY}",
            "RUSTOK_REGISTRY_VALIDATION_COSIGN_SIGNING_MODE": "private_key_only"}
        # The real worker obtains its separate registry lease from the broker;
        # the verifier's Docker configuration is not passed to that worker.
        test_env.pop("DOCKER_CONFIG", None)
        test_env.pop("RUSTOK_COSIGN_ENV_NAMES_JSON", None)
        test_args = [str(test_binary), "--ignored", "--nocapture"]
        pull_worker, pull_endpoint = start_pull_worker(args, root, env, registry_host)
        test_env["RUSTOK_OWNER_LIFECYCLE_PULL_ENDPOINT"] = pull_endpoint
        if args.platform_publication or args.external_publication:
            denied_port = fixture.free_port()
            denied_policy = json.loads((root / "policy.json").read_bytes())
            denied_policy["trust_policy_revision"] = 3 if args.external_publication else 2
            denied_policy["allowed_builders"] = ["https://fixture.rustok.invalid/foreign-builder"]
            denied_env = {**verify_env, "RUSTOK_VERIFICATION_LISTEN_ADDR": f"127.0.0.1:{denied_port}",
                "RUSTOK_VERIFICATION_POLICIES_JSON": json.dumps([denied_policy])}
            with (root / "denied-verifier.log").open("wb") as log:
                denied_verifier = subprocess.Popen([str(args.verification_worker)], env=denied_env, stdout=log, stderr=log)
            def denied_probe():
                with socket.create_connection(("127.0.0.1", denied_port), timeout=0.5):
                    return True
            wait_ready(denied_verifier, denied_probe)
            test_env["RUSTOK_PLATFORM_DENIED_VERIFY_ENDPOINT"] = f"https://127.0.0.1:{denied_port}"
            if args.platform_publication:
                test_env.update(platform_fixture.build_environment(
                    args, root, registry_host, REPOSITORY, KEY, fixture.free_port(), args.platform_image))
                test_args += ["--exact", "platform_built_owner_publication_recovers_worker_reply_and_requires_separate_authority"]
            else:
                test_env.update({
                    "RUSTOK_REGISTRY_VALIDATION_EXTERNAL_PULL_ENDPOINT": pull_endpoint,
                    "RUSTOK_REGISTRY_VALIDATION_EXTERNAL_PULL_CLIENT_CERT_PEM": str(root / "denied.pem"),
                    "RUSTOK_REGISTRY_VALIDATION_EXTERNAL_PULL_CLIENT_KEY_PEM": str(root / "denied.key"),
                    "RUSTOK_REGISTRY_VALIDATION_EXTERNAL_PULL_SERVER_CA_PEM": str(root / "ca.pem"),
                    "RUSTOK_REGISTRY_VALIDATION_EXTERNAL_PULL_SERVER_DOMAIN": "localhost",
                    "RUSTOK_REGISTRY_VALIDATION_ALLOY_PUBLICATION_REPOSITORY": "rustok/unused-alloy-fixture",
                    "RUSTOK_REGISTRY_VALIDATION_EXTERNAL_REGISTRY": registry_host,
                    "RUSTOK_REGISTRY_VALIDATION_EXTERNAL_REPOSITORY": REPOSITORY,
                    "RUSTOK_REGISTRY_VALIDATION_EXTERNAL_REGISTRY_ID": "fixture-external-registry",
                    "RUSTOK_REGISTRY_VALIDATION_EXTERNAL_TRUST_POLICY_REVISION": "3",
                    "RUSTOK_REGISTRY_VALIDATION_EXTERNAL_CAPABILITY_POLICY_REVISION": "5",
                })
                test_args += ["--exact", "external_prebuilt_owner_publication_requires_verified_exact_oci_identity"]
        test_env.pop("RUSTOK_OWNER_SERVER_INGRESS", None)
        if args.server_test_binary:
            test_env["RUSTOK_OWNER_SERVER_INGRESS"] = "1"
        result = subprocess.run(test_args, cwd=REPO, env=test_env)
        if result.returncode != 0:
            names = ["worker-authorized.log", "worker-denied.log", "verifier.log"]
            names += ["pull-worker.log"]
            if args.external_publication:
                names += ["denied-verifier.log", "worker-interrupted.log"]
            if args.platform_publication:
                names += ["build-denied.log", "build-authorized.log", "denied-verifier.log"]
                names += [path.name for path in root.glob("launcher-*.log")]
            for name in names:
                path = root / name
                if path.is_file():
                    print(f"{name}: {path.read_text()[-2000:]}", file=sys.stderr)
            result.check_returncode()
        pull_log = root / "pull.calls"
        pulls = pull_log.read_text().splitlines() if pull_log.exists() else []
        if args.platform_publication:
            assert len((root / "broker.calls").read_text().splitlines()) == 8, "expected two build publication leases and two independent read leases per release"
            assert pulls == ([] if args.server_test_binary else ["pull", "pull"]), "owner installation reads occur only in standalone lifecycle mode"
            launches = (root / "platform-launch.calls").read_text().splitlines()
            assert len(launches) == len(set(launches)) == 4, "recovery must not relaunch the successful build"
        elif args.external_publication:
            assert (root / "broker.calls").read_text().splitlines() == ["publish", "publish"], "only independent external publisher may obtain a publication lease"
            assert pulls == ["pull"] * (6 if args.server_test_binary else 8), "expected denial, interrupted admission, recovered admission, and standalone installation leases"
        else:
            assert len((root / "broker.calls").read_text().splitlines()) == 5, "expected two publication/read leases per successful job and one denied signing lease"
            assert pulls == ([] if args.server_test_binary else ["pull", "pull"]), "owner installation reads occur only in standalone lifecycle mode"
        if args.server_test_binary:
            # Actual server transport consumes the published catalog before
            # any tenant installation or synthetic native snapshot. No
            # publisher broker, signer env or verifier Docker config is passed.
            before = len(pulls)
            server_env = {**sandbox_fixture.without_sandbox_environment(os.environ),
                "RUSTOK_KMS_PUBLICATION_FIXTURE": str(root),
                "RUSTOK_OWNER_SERVER_POSTGRES_URL": pg_url,
                "RUSTOK_OWNER_SERVER_PULL_ENDPOINT": pull_endpoint,
                "RUSTOK_OWNER_SERVER_VERIFY_ENDPOINT": f"https://127.0.0.1:{verify_port}",
                # Match the Core server's default Tokio thread stack and
                # the existing mounted signed-admission test runner.
                "RUST_MIN_STACK": "8388608",
                "RUSTOK_MODULES_MANIFEST": str(REPO / "modules.browser-smoke.toml"),
                "RUSTOK_ARTIFACT_NODE_ID": "2766910b-4451-4f19-9b11-2f22cb24934c",
                "RUSTOK_GOVERNED_PLACEMENT_POLICY_REVISION": "1",
                "RUSTOK_GOVERNED_REQUIRED_PLACEMENT": "isolated_worker" if args.sandbox_upstream else "in_process",
                "RUSTOK_GOVERNED_ALLOW_IN_PROCESS_FALLBACK": "false",
                "RUSTOK_OWNER_SERVER_PAYLOAD_KIND": "rhai" if args.sandbox_upstream else "wasm_component"}
            server_command = [
                str(args.server_test_binary), "--ignored", "--nocapture", "--exact",
                sandbox_fixture.TEST_PREFIX + "published_artifacts_through_authenticated_http_and_graphql"]
            if args.sandbox_upstream:
                asyncio.run(sandbox_fixture.run_ingress(
                    server_command, sandbox_fixture.worker_environment(args, server_env),
                    REPO, root, args.sandbox_upstream))
            else:
                subprocess.run(server_command, cwd=REPO, env=server_env, check=True)
            assert len((root / "pull.calls").read_text().splitlines()) == before + 2, "server must fetch each exact version once, never on replay or rollback"
        return json.loads((root / "owner-published.json").read_bytes())
    finally:
        if pull_worker is not None:
            stop(pull_worker)
        if denied_verifier is not None:
            stop(denied_verifier)
        if verifier is not None:
            stop(verifier)
        if (pg_data / "postmaster.pid").exists():
            subprocess.run([str(args.pg_bindir / "pg_ctl"), "-D", str(pg_data), "-m", "immediate", "-w", "stop"], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("registry", "cosign", "vault"):
        parser.add_argument(name, type=lambda x: Path(x).resolve(strict=True))
    parser.add_argument("--publication-test-binary", type=lambda x: Path(x).resolve(strict=True))
    parser.add_argument("--verification-test-binary", type=lambda x: Path(x).resolve(strict=True))
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--owner-publication", action="store_true")
    mode.add_argument("--platform-publication", action="store_true")
    mode.add_argument("--external-publication", action="store_true")
    for name in ("build-worker", "pull-worker", "cargo", "rustc", "wasm-tools", "cargo-audit", "advisory-db", "sdk-package"):
        parser.add_argument("--" + name, type=lambda x: Path(x).resolve(strict=True))
    for name in ("owner-test-binary", "owner-worker", "verification-worker", "migrate", "pg-bindir", "pg-sharedir", "server-test-binary"):
        parser.add_argument("--" + name, type=lambda x: Path(x).resolve(strict=True))
    sandbox_fixture.add_options(parser)
    args = parser.parse_args()
    args.sandbox_upstream = sandbox_fixture.validate_options(parser, args)
    if args.platform_publication and not all((args.build_worker, args.cargo, args.rustc,
            args.wasm_tools, args.cargo_audit, args.advisory_db, args.sdk_package)):
        parser.error("platform publication needs --build-worker, --cargo, --rustc, --wasm-tools, --cargo-audit, --advisory-db and --sdk-package")
    if args.external_publication and not all((args.pull_worker, args.cargo, args.rustc, args.wasm_tools,
            args.cargo_audit, args.advisory_db, args.sdk_package)):
        parser.error("external publication needs --pull-worker, --cargo, --rustc, --wasm-tools, --cargo-audit, --advisory-db and --sdk-package")
    if args.server_test_binary and not (args.owner_publication or args.platform_publication or args.external_publication):
        parser.error("server ingress requires an owner publication origin")
    args.owner_publication = args.owner_publication or args.platform_publication or args.external_publication
    if args.owner_publication and not args.pull_worker:
        parser.error("owner lifecycle publication needs --pull-worker for independent installation")
    if args.owner_publication and not all((args.owner_worker, args.verification_worker, args.migrate, args.pg_bindir, args.pg_sharedir)):
        parser.error("owner publication needs --owner-worker, --verification-worker, --migrate, --pg-bindir and --pg-sharedir")
    if args.server_test_binary:
        sandbox_fixture.require_exact_test(
            args.server_test_binary,
            sandbox_fixture.TEST_PREFIX + "published_artifacts_through_authenticated_http_and_graphql",
            sandbox_fixture.without_sandbox_environment(os.environ), REPO)
    if args.sandbox_upstream:
        sandbox_fixture.preflight(args, os.environ, REPO)
    # Compile before starting credential leases or services (or use exact
    # caller-supplied binaries previously built for this fixture).
    if args.owner_publication:
        owner_test_binary = args.owner_test_binary or build_test_binary("rustok-registry-validation-worker",
            "platform_publication_live" if args.platform_publication or args.external_publication else "owner_publication_live",
            "platform-publication-fixture" if args.platform_publication or args.external_publication else None)
    else:
        test_binaries = [args.publication_test_binary or build_test_binary("rustok-build-publication"),
                         args.verification_test_binary or build_test_binary("rustok-verification-worker")]
    with tempfile.TemporaryDirectory(prefix="rustok-kms-publication-") as directory:
        root = Path(directory)
        if args.platform_publication or args.external_publication:
            args.platform_image = platform_fixture.prepare(args, root, owner_test_binary, REPO)
        fixture.generate_tls(root)
        username, password = "kms-fixture", secrets.token_hex(24)
        credential = f"{username}:{password}"
        fixture.make_htpasswd(root / "htpasswd", username, password)
        verification_credential = credential
        if args.owner_publication:
            verifier_password = secrets.token_hex(24)
            fixture.make_htpasswd(root / "verify.htpasswd", "fixture-verifier", verifier_password)
            with (root / "htpasswd").open("ab") as file:
                file.write((root / "verify.htpasswd").read_bytes())
            verification_credential = "fixture-verifier:" + verifier_password
        if args.owner_publication:
            pull_password = secrets.token_hex(24)
            fixture.make_htpasswd(root / "pull.htpasswd", "fixture-pull", pull_password)
            with (root / "htpasswd").open("ab") as file:
                file.write((root / "pull.htpasswd").read_bytes())
        registry_port, vault_port = fixture.free_port(), fixture.free_port()
        registry_host = f"127.0.0.1:{registry_port}"
        registry_config = {
            "version": "0.1", "log": {"level": "error"},
            "storage": {"filesystem": {"rootdirectory": str(root / "registry-data")}},
            "http": {"addr": registry_host, "relativeurls": True,
                     "tls": {"certificate": str(root / "registry.pem"), "key": str(root / "registry.key")}},
            "auth": {"htpasswd": {"realm": "kms-fixture", "path": str(root / "htpasswd")}},
        }
        write_json(root / "registry.json", registry_config)
        vault_tls = root / "vault-tls"
        vault_tls.mkdir(mode=0o700)
        root_token = secrets.token_hex(32)
        address = f"https://127.0.0.1:{vault_port}"
        with (root / "registry.log").open("wb") as registry_log, (root / "vault.log").open("wb") as vault_log:
            registry = subprocess.Popen([str(args.registry), "serve", str(root / "registry.json")], stdout=registry_log, stderr=registry_log)
            try:
                vault = subprocess.Popen([str(args.vault), "server", "-dev", "-dev-tls", "-dev-no-store-token",
                    f"-dev-listen-address=127.0.0.1:{vault_port}", f"-dev-tls-cert-dir={vault_tls}"],
                    env={"HOME": str(root), "VAULT_DEV_ROOT_TOKEN_ID": root_token}, stdout=vault_log, stderr=vault_log)
                try:
                    wait_ready(registry, lambda: fixture.request(root, registry_port, "GET", "/v2/", credential)[0] == 200)
                    vault_ca = vault_tls / "vault-ca.pem"
                    wait_ready(vault, lambda: vault_ca.is_file() and vault_request(address, vault_ca, root_token, "GET", "sys/health")["sealed"] is False)
                    def administer(method, path, body=None):
                        return vault_request(address, vault_ca, root_token, method, path, body)
                    administer("POST", "sys/audit/fixture", {"type": "file", "options": {"file_path": str(root / "vault-audit.jsonl")}})
                    administer("POST", "sys/mounts/transit", {"type": "transit"})
                    administer("POST", f"transit/keys/{KEY}", {"type": "ecdsa-p256", "exportable": False})
                    public_key = administer("GET", f"transit/keys/{KEY}")["data"]
                    assert public_key["exportable"] is False
                    (root / "transit.pub").write_text(public_key["keys"]["1"]["public_key"])
                    policy = f'path "transit/keys/{KEY}" {{ capabilities = ["read"] }}\npath "transit/sign/{KEY}" {{ capabilities = ["update"] }}\npath "transit/sign/{KEY}/*" {{ capabilities = ["update"] }}'
                    administer("PUT", "sys/policies/acl/fixture-signing", {"policy": policy})
                    token = administer("POST", "auth/token/create", {"policies": ["fixture-signing"], "no_default_policy": True, "ttl": "20m"})["auth"]["client_token"]
                    denied_policies = ["default"]
                    if args.owner_publication:
                        # Allow public-key retrieval, but neither signing nor export.
                        # The rejected job must reach the actual remote sign denial.
                        administer("PUT", "sys/policies/acl/fixture-read-key", {"policy": f'path "transit/keys/{KEY}" {{ capabilities = ["read"] }}'})
                        denied_policies = ["fixture-read-key"]
                    denied_token = administer("POST", "auth/token/create", {"policies": denied_policies, "no_default_policy": args.owner_publication, "ttl": "20m"})["auth"]["client_token"]
                    def signer_mount(name, value):
                        write_json(root / name, [{"name": key, "value": val} for key, val in {
                            "VAULT_ADDR": address, "VAULT_CACERT": str(vault_ca), "VAULT_TOKEN": value,
                            "SSL_CERT_FILE": str(root / "ca.pem")}.items()])
                    signer_mount("signer-env.json", token)
                    signer_mount("denied-env.json", denied_token)
                    broker = root / "broker"
                    broker.write_text(f'''#!{sys.executable}
import json, sys, time
request = json.load(sys.stdin)
assert request["contract"] == "rustok.registry_credential.request"
assert request["registry"] == {registry_host!r} and request["repository"] == {REPOSITORY!r}
assert 0 < request["minimum_ttl_seconds"] <= {900 if args.owner_publication else 600}
with open({str(root / "broker.calls")!r}, "a") as calls:
    calls.write("publish\\n")
json.dump({{"contract":"rustok.registry_credential.response", "registry":{registry_host!r}, "repository":{REPOSITORY!r}, "username":{username!r}, "password":{password!r}, "expires_at_unix_seconds":int(time.time())+{900 if args.owner_publication else 600}}}, sys.stdout)
''')
                    broker.chmod(0o700)
                    if args.owner_publication:
                        pull_broker = root / "pull-broker"
                        pull_broker.write_text(f'''#!{sys.executable}
import json, sys, time
request = json.load(sys.stdin)
assert request == {{"contract":"rustok.registry_credential.pull.request","registry":{registry_host!r},"repository":{REPOSITORY!r},"minimum_ttl_seconds":360}}
with open({str(root / "pull.calls")!r}, "a") as calls:
    calls.write("pull\\n")
json.dump({{"contract":"rustok.registry_credential.pull.response","registry":{registry_host!r},"repository":{REPOSITORY!r},"username":"fixture-pull","password":{pull_password!r},"expires_at_unix_seconds":int(time.time())+600}}, sys.stdout)
''')
                        pull_broker.chmod(0o700)
                    target = {"registry": registry_host, "repository": REPOSITORY}
                    write_json(root / "publication.json", {"target": target, "cosign": str(args.cosign),
                        "cosign_digest": fixture.digest(args.cosign.read_bytes()), "broker": str(broker),
                        "broker_digest": fixture.digest(broker.read_bytes()), "key_reference": f"hashivault://{KEY}"})
                    write_json(root / "policy.json", {"repositories": [target], "trust_policy_revision": 3, "capability_policy_revision": 5,
                        "trust_root": {"active": {"kind": "private_kms_key", "key_reference": str(root / "transit.pub"), "signer_identity": "fixture-transit"}},
                        "allowed_builders": [platform_fixture.EXTERNAL_BUILDER] if args.external_publication else [platform_fixture.BUILDER] if args.platform_publication else (["https://rustok.dev/registry-validation-worker"] if args.owner_publication else ["https://fixture.rustok.invalid/builder"]),
                        "allowed_source_repositories": [platform_fixture.EXTERNAL_SOURCE] if args.external_publication else [platform_fixture.SOURCE] if args.platform_publication else (["https://rustok.dev/alloy/reviewed-workspace"] if args.owner_publication else ["https://fixture.rustok.invalid/source"]),
                        "allowed_source_refs": [platform_fixture.EXTERNAL_REF] if args.external_publication else [platform_fixture.SOURCE_REF] if args.platform_publication else (["owner-receipted"] if args.owner_publication else ["refs/heads/main"]),
                        "allowed_build_types": [platform_fixture.EXTERNAL_BUILD_TYPE] if args.external_publication else [platform_fixture.BUILD_TYPE] if args.platform_publication else (["https://rustok.dev/build/rhai-workspace/v1"] if args.owner_publication else ["https://rustok.dev/build/wasm/v1"]),
                        "allowed_licenses": platform_fixture.LICENCES if args.platform_publication or args.external_publication else ["MIT"], "allowed_cyclonedx_spec_versions": ["1.6"], "maximum_vulnerability_severity": "medium"})
                    docker = root / "verification-docker"
                    docker.mkdir(mode=0o700)
                    write_json(docker / "config.json", {"auths": {registry_host: {"auth": base64.b64encode(verification_credential.encode()).decode()}}})
                    env = sandbox_fixture.without_sandbox_environment(os.environ)
                    # Only the publisher's own TLS stack sees the registry CA;
                    # the separate child mounts the same CA and scoped Vault token.
                    env.update({"RUSTOK_KMS_PUBLICATION_FIXTURE": str(root), "SSL_CERT_FILE": str(root / "ca.pem"),
                        "DOCKER_CONFIG": str(docker), "RUSTOK_COSIGN_ENV_NAMES_JSON": json.dumps(["DOCKER_CONFIG", "SSL_CERT_FILE"])})
                    if args.owner_publication:
                        identities = run_owner_publication(args, root, env, registry_host, owner_test_binary)
                    else:
                        for binary in test_binaries:
                            subprocess.run([str(binary), "--ignored", "--nocapture"], cwd=REPO, env=env, check=True)
                        published = json.loads((root / "published.json").read_bytes())
                        identities = (published["reference"], published["signature_manifest"])
                    for identity in identities:
                        path = f'/v2/{REPOSITORY}/manifests/{identity["digest"]}'
                        assert fixture.request(root, registry_port, "GET", path)[0] == 401
                        connection = http.client.HTTPSConnection("127.0.0.1", registry_port,
                            context=ssl.create_default_context(cafile=str(root / "ca.pem")), timeout=10)
                        try:
                            connection.request("GET", path, headers={"Authorization": "Basic " + base64.b64encode(credential.encode()).decode(),
                                "Accept": "application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json"})
                            response = connection.getresponse()
                            assert response.status == 200 and fixture.digest(response.read()) == identity["digest"]
                        finally:
                            connection.close()
                    # KMS signing must be observable at the independent remote
                    # key owner, not just a successful CLI or fixture stub.
                    with (root / "vault-audit.jsonl").open() as audit:
                        events = [json.loads(line) for line in audit]
                    signed = [event for event in events if event.get("type") == "response"
                        and event.get("request", {}).get("path", "").startswith(f"transit/sign/{KEY}")
                        and not event.get("error")]
                    assert len(signed) >= (6 if args.owner_publication else 3), "expected real Transit signing for each signature and both attestations"
                    if args.owner_publication:
                        denied = [event for event in events if event.get("type") == "response"
                            and event.get("request", {}).get("path", "").startswith(f"transit/sign/{KEY}")
                            and event.get("error")]
                        if not args.external_publication:
                            assert denied, "expected a real remote Transit sign denial"
                        if args.external_publication:
                            assert len(signed) == 6, "validation and rollback must never sign the external artifacts"
                            print("Live external-prebuilt publication: two real PostgreSQL catalog releases, four exact OCI manifests, six independent external KMS signing responses; policy denial, interruption and owner recovery, tenant admission, governed activation and exact rollback proved.", flush=True)
                        elif args.platform_publication:
                            assert len(signed) == 6, "recovery and rollback must not sign a second time"
                            print("Live platform-built publication: two real PostgreSQL catalog releases, four exact OCI manifests, six remote KMS signing responses; denied build, lost-response recovery and policy denial/retry, tenant admission, governed activation and exact rollback proved.", flush=True)
                        else:
                            assert len(signed) == 6, "installation and rollback must not re-sign"
                            print(f"Live owner lifecycle: {len(identities)} real published releases, {len(signed)} remote KMS signing responses, two independent pull leases, governed activation and exact rollback proved.", flush=True)
                    else:
                        print(f"Live HTTPS OCI + Vault Transit publication: {len(signed)} successful remote signing responses; independent verifier admitted only private policy.", flush=True)
                finally:
                    stop(vault)
            finally:
                stop(registry)


if __name__ == "__main__":
    main()
