#!/usr/bin/env python3
"""Opt-in disposable HTTPS Distribution + actual mTLS pull-worker rehearsal.

Usage: python3 <script> /path/to/docker-registry
Requires OpenSSL and htpasswd (or Python's Linux crypt/Blowfish support).
All identities, credentials, registry contents and worker files are disposable
and isolated on loopback. No production registry or secrets are consulted.
"""
import argparse
import base64
import hashlib
import http.client
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit, urlencode


def run(*args):
    subprocess.run(args, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def compact(value):
    return json.dumps(value, separators=(",", ":")).encode()


def generate_tls(root):
    ca, key = root / "ca.pem", root / "ca.key"
    run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
        "-subj", "/CN=Disposable RusTok OCI fixture CA", "-keyout", str(key), "-out", str(ca),
        "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    for name in ("registry", "worker", "allowed", "denied"):
        csr = root / f"{name}.csr"
        run("openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", f"/CN={name}",
            "-keyout", str(root / f"{name}.key"), "-out", str(csr))
        ext = root / f"{name}.ext"
        server = name in ("registry", "worker")
        ext.write_text(
            "basicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\n"
            + ("extendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n"
               if server else "extendedKeyUsage=clientAuth\n"))
        run("openssl", "x509", "-req", "-in", str(csr), "-CA", str(ca), "-CAkey", str(key),
            "-CAcreateserial", "-days", "2", "-extfile", str(ext), "-out", str(root / f"{name}.pem"))
    der = subprocess.check_output(
        ["openssl", "x509", "-in", str(root / "allowed.pem"), "-outform", "DER"])
    (root / "allowed.fingerprint").write_text(digest(der))


def make_htpasswd(path, username, password):
    if shutil.which("htpasswd"):
        # The generated password is fixture-only; use stdin rather than argv.
        subprocess.run(["htpasswd", "-i", "-B", "-c", str(path), username],
                       input=(password + "\n").encode(), check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    else:
        import crypt  # Linux test fallback for environments without apache2-utils
        path.write_text(username + ":" + crypt.crypt(password, crypt.mksalt(crypt.METHOD_BLOWFISH)) + "\n")
    path.chmod(0o600)


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def request(root, port, method, path, credential=None, body=None, content_type=None):
    context = ssl.create_default_context(cafile=str(root / "ca.pem"))
    connection = http.client.HTTPSConnection("127.0.0.1", port, context=context, timeout=10)
    headers = {}
    if credential is not None:
        headers["Authorization"] = "Basic " + base64.b64encode(credential.encode()).decode()
    if content_type is not None:
        headers["Content-Type"] = content_type
    try:
        connection.request(method, path, body=body, headers=headers)
        response = connection.getresponse()
        return response.status, dict((k.lower(), v) for k, v in response.getheaders()), response.read()
    finally:
        connection.close()


def checked_upload_location(location, port):
    url = urlsplit(location)
    if (url.scheme or url.netloc) and (url.scheme != "https" or url.hostname not in ("127.0.0.1", "localhost") or url.port != port):
        raise RuntimeError("Fixture registry returned a different upload origin")
    if not url.path.startswith("/v2/") or url.fragment:
        raise RuntimeError("Fixture registry returned an invalid upload path")
    return url.path + ("?" + url.query if url.query else "")


def publish(root, port, credential):
    repository = "rustok/private"
    # A Wasm component header followed by a bounded, harmless custom section.
    def leb128(value):
        result = bytearray()
        while value >= 128:
            result.append((value & 127) | 128)
            value >>= 7
        result.append(value)
        return bytes(result)

    custom = b"\x07fixture" + bytes(150_000)
    payload = b"\x00asm\x0d\x00\x01\x00\x00" + leb128(len(custom)) + custom
    descriptor = compact({
        "schema_version": 4, "slug": "private_module", "version": "1.0.0",
        "payload_kind": "wasm_component", "module_kind": "optional",
        "runtime_abi": "rustok:module/runtime@1", "platform_compatibility": "*",
        "entrypoint": "module.wasm", "artifact_digest": digest(payload),
    })
    for data in (descriptor, payload):
        status, headers, _ = request(root, port, "POST", f"/v2/{repository}/blobs/uploads/", credential, b"")
        assert status == 202, f"fixture POST returned {status}"
        location = checked_upload_location(headers["location"], port)
        location += ("&" if "?" in location else "?") + urlencode({"digest": digest(data)})
        status, _, _ = request(root, port, "PUT", location, credential, data, "application/octet-stream")
        assert status == 201, f"fixture PUT blob returned {status}"

    manifest = compact({
        "schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": {"mediaType": "application/vnd.rustok.module.descriptor.v1+json", "size": len(descriptor), "digest": digest(descriptor)},
        "layers": [{"mediaType": "application/vnd.rustok.wasm.component.v1+wasm", "size": len(payload), "digest": digest(payload)}],
    })
    manifest_digest = digest(manifest)
    status, headers, _ = request(root, port, "PUT", f"/v2/{repository}/manifests/fixture", credential, manifest, "application/vnd.oci.image.manifest.v1+json")
    assert status == 201 and headers.get("docker-content-digest") == manifest_digest, "fixture manifest publication mismatch"
    status, _, _ = request(root, port, "GET", f"/v2/{repository}/manifests/{manifest_digest}")
    assert status == 401, "registry must deny unauthenticated digest reads"
    (root / "payload.bin").write_bytes(payload)
    reference = {"registry": f"127.0.0.1:{port}", "repository": repository, "digest": manifest_digest}
    (root / "reference.json").write_bytes(compact(reference))
    return reference


def brokers(root, reference, username, password):
    for name in ("valid", "expired", "wrong-scope", "publication", "bad-auth"):
        line = f"""#!{sys.executable}
import json, sys, time
request = json.load(sys.stdin)
assert request == {{"contract": "rustok.registry_credential.pull.request", "registry": {reference["registry"]!r}, "repository": {reference["repository"]!r}, "minimum_ttl_seconds": 360}}
with open({str(root / (name + ".calls"))!r}, "a") as calls:
    calls.write("pull\\n")
response = {{"contract": {("rustok.registry_credential.response" if name == "publication" else "rustok.registry_credential.pull.response")!r},
    "registry": {reference["registry"]!r}, "repository": {("rustok/other" if name == "wrong-scope" else reference["repository"])!r},
    "username": {username!r}, "password": {(secrets.token_hex(24) if name == "bad-auth" else password)!r},
    "expires_at_unix_seconds": int(time.time()) + {(-1 if name == "expired" else 600)}}}
json.dump(response, sys.stdout)
"""
        path = root / (name + "-broker")
        path.write_text(line)
        path.chmod(0o700)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("registry_binary", type=Path)
    args = parser.parse_args()
    repository_root = Path(__file__).resolve().parents[5]
    binary = args.registry_binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="rustok-private-oci-") as directory:
        root = Path(directory)
        (root / "stage").mkdir(mode=0o700)
        generate_tls(root)
        username, password = "disposable-fixture", secrets.token_hex(24)
        make_htpasswd(root / "htpasswd", username, password)
        port = free_port()
        config = {
            "version": "0.1", "log": {"level": "error"},
            "storage": {"filesystem": {"rootdirectory": str(root / "registry-data")}},
            "http": {"addr": f"127.0.0.1:{port}", "relativeurls": True,
                     "tls": {"certificate": str(root / "registry.pem"), "key": str(root / "registry.key")}},
            "auth": {"htpasswd": {"realm": "disposable-fixture", "path": str(root / "htpasswd")}},
        }
        config_path = root / "registry.json"
        config_path.write_bytes(compact(config))
        with (root / "registry.log").open("wb") as log:
            registry = subprocess.Popen([str(binary), "serve", str(config_path)], stdout=log, stderr=log)
            try:
                deadline = time.monotonic() + 15
                credential = f"{username}:{password}"
                while True:
                    assert registry.poll() is None, "fixture registry exited"
                    try:
                        status, _, _ = request(root, port, "GET", "/v2/", credential)
                        if status == 200:
                            break
                    except (OSError, http.client.HTTPException):
                        pass
                    if time.monotonic() >= deadline:
                        raise RuntimeError("fixture registry startup deadline exceeded")
                    time.sleep(0.05)
                reference = publish(root, port, credential)
                brokers(root, reference, username, password)
                env = dict(os.environ, RUSTOK_TEST_PRIVATE_REGISTRY_FIXTURE=str(root))
                subprocess.run(
                    ["cargo", "test", "-p", "rustok-registry-validation-worker", "--test", "private_registry_pull_live", "--", "--ignored", "--nocapture"],
                    cwd=repository_root, env=env, check=True)
            finally:
                registry.terminate()
                try:
                    registry.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    registry.kill()
                    registry.wait()


if __name__ == "__main__":
    main()
