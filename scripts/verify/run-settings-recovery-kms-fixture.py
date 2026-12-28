#!/usr/bin/env python3
"""Exercise the real Modules settings cipher and owner against disposable TLS Vault.

The Rust test binary must already be compiled. No production Vault address,
token, certificate, or key is accepted. Only the fixture provisions/rotates keys.
"""
import argparse
import json
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

CIPHER_TEST = (
    "artifact_settings_recovery::vault::tests::live_vault_cipher_exact_context_rotation_and_denials"
)
OWNER_TEST = "artifact_settings_recovery::tests::live_vault_owner_recovery_purge_and_restore"


def private_file(root, name, contents):
    path = root / name
    path.write_text(contents)
    path.chmod(0o600)


def validate_binary(binary):
    for test in (CIPHER_TEST, OWNER_TEST):
        listing = subprocess.check_output([str(binary), "--list", "--exact", test], text=True)
        if f"{test}: test" not in listing.splitlines():
            raise RuntimeError("test binary does not contain the exact live fixture")


def verify_audit(audit):
    responses = [
        record for line in audit.read_text().splitlines()
        if (record := json.loads(line)).get("type") == "response"
    ]
    for key in ("cipher", "owner"):
        for operation in ("encrypt", "decrypt", "rewrap"):
            if not any(
                record.get("request", {}).get("path") == f"transit/{operation}/{key}"
                and not record.get("error")
                and not record.get("response", {}).get("data", {}).get("error")
                for record in responses
            ):
                raise RuntimeError(f"missing successful Vault operation: {operation}/{key}")
    if any(
        record.get("request", {}).get("path") == "transit/encrypt/nonderived"
        for record in responses
    ):
        raise RuntimeError("invalid key reached encryption")


def run(vault, binary):
    validate_binary(binary)
    with tempfile.TemporaryDirectory(prefix="rustok-settings-kms-") as directory:
        root = Path(directory)
        mount = root / "test-mount"
        mount.mkdir(mode=0o700)
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            port = listener.getsockname()[1]
        endpoint = f"https://127.0.0.1:{port}"
        ca = root / "vault-ca.pem"
        root_token = secrets.token_hex(32)
        with (root / "vault.log").open("wb") as log:
            process = subprocess.Popen(
                [str(vault), "server", "-dev", "-dev-tls", "-dev-no-store-token",
                 f"-dev-listen-address=127.0.0.1:{port}", f"-dev-tls-cert-dir={root}"],
                stdout=log, stderr=log,
                env={"HOME": str(root), "VAULT_DEV_ROOT_TOKEN_ID": root_token},
            )
            try:
                def administer(method, path, body=None):
                    request = urllib.request.Request(
                        endpoint + "/v1/" + path, method=method,
                        headers={"X-Vault-Token": root_token, "Content-Type": "application/json"},
                        data=json.dumps(body).encode() if body is not None else None,
                    )
                    opener = urllib.request.build_opener(
                        urllib.request.ProxyHandler({}),
                        urllib.request.HTTPSHandler(context=ssl.create_default_context(cafile=str(ca))),
                    )
                    with opener.open(request, timeout=10) as response:
                        data = response.read()
                        return json.loads(data) if data else None

                deadline = time.monotonic() + 20
                while time.monotonic() < deadline:
                    if process.poll() is not None:
                        raise RuntimeError("Vault fixture exited before TLS readiness")
                    if ca.is_file():
                        try:
                            if not administer("GET", "sys/health")["sealed"]:
                                break
                        except (OSError, urllib.error.URLError):
                            pass
                    time.sleep(0.05)
                else:
                    raise RuntimeError("Vault fixture readiness deadline exceeded")

                audit = root / "vault-audit.jsonl"
                administer("POST", "sys/audit/fixture",
                           {"type": "file", "options": {"file_path": str(audit)}})
                administer("POST", "sys/mounts/transit", {"type": "transit"})

                def token(policy, rules):
                    administer("PUT", f"sys/policies/acl/{policy}", {"policy": "\n".join(rules)})
                    value = administer("POST", "auth/token/create", {
                        "policies": [policy], "no_default_policy": True, "ttl": "10m",
                    })["auth"]["client_token"]
                    private_file(mount, f"{policy}-token", value)

                for key in ("cipher", "owner", "nonderived"):
                    administer("POST", f"transit/keys/{key}", {
                        "type": "aes256-gcm96", "derived": key != "nonderived", "exportable": False,
                    })
                    token(key, [f'path "transit/keys/{key}" {{ capabilities = ["read"] }}'] + [
                        f'path "transit/{operation}/{key}" {{ capabilities = ["update"] }}'
                        for operation in ("encrypt", "decrypt", "rewrap")
                    ])
                token("rotate", [
                    f'path "transit/keys/{key}/rotate" {{ capabilities = ["update"] }}'
                    for key in ("cipher", "owner")
                ])
                token("denied", ['path "transit/keys/cipher" { capabilities = ["read"] }'])
                private_file(mount, "endpoint", endpoint)
                (mount / "ca.pem").write_bytes(ca.read_bytes())
                # No Vault root token, root administration, or ambient connector
                # credentials are provided in the subprocess environment.
                for test in (CIPHER_TEST, OWNER_TEST):
                    subprocess.run(
                        [str(binary), "--ignored", "--exact", test],
                        check=True, timeout=180,
                        env={"RUSTOK_SETTINGS_KMS_FIXTURE": str(mount), "RUST_BACKTRACE": "0"},
                    )
                verify_audit(audit)
                for key in ("cipher", "owner"):
                    if administer("GET", f"transit/keys/{key}")["data"]["latest_version"] != 2:
                        raise RuntimeError("fixture did not rotate the exact key")
                print("Verified TLS Vault encryption, decryption, rewrap and owner recovery.")
            finally:
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("vault", type=Path)
    parser.add_argument("test_binary", type=Path)
    args = parser.parse_args()
    run(args.vault.resolve(strict=True), args.test_binary.resolve(strict=True))


if __name__ == "__main__":
    main()
