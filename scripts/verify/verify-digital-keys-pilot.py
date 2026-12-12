#!/usr/bin/env python3
"""One disposable PostgreSQL acceptance run for Core, Digital Keys and DigiSeller."""

import argparse
import base64
import contextlib
from hashlib import sha256
import json
import os
from pathlib import Path
import secrets
import shlex
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import tomllib
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
MANIFESTS = {
    "core": "modules.browser-smoke.toml",
    "keys": "modules.digital-keys.toml",
    "seller": "modules.digital-keys-digiseller.toml",
}
CORE_FEATURES = {"redis-cache", "mod-translation"}
EMAIL = "digital-pilot@example.invalid"
TENANT = "default"
POOL = "pilot"


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, message, headers, url):
        return None


OPENER = build_opener(ProxyHandler({}), NoRedirect())


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def run(*args, env=None, output=False, cwd=ROOT):
    return subprocess.run(args, check=True, cwd=cwd, env=env, text=True,
                          stdout=subprocess.PIPE if output else None).stdout


# Most native owners expose package metadata. These additional packages
# have a runtime but are not selectable native modules in every profile.
EXTRA_SCHEMA_ONLY_CRATES = {
    "rustok-mcp", "rustok-content", "rustok-pricing", "rustok-product",
    "rustok-marketplace-listing", "rustok-marketplace-seller",
}


def optional_graph_violations(features, env):
    edges = run("cargo", "tree", "--locked", "-p", "rustok-server",
                "--no-default-features", "--features", features,
                "-e", "normal", "--prefix", "none", "--format", "{p}|{f}",
                env=env, output=True)
    manifest = ROOT / env["RUSTOK_MODULES_MANIFEST"]
    selected = {spec["crate"] for spec in tomllib.loads(manifest.read_text())["modules"].values()}
    violations = set()
    for line in edges.splitlines():
        package, _, active = line.partition("|")
        crate = package.split(" ", 1)[0]
        active = active.removesuffix(" (*)")
        active_features = set(filter(None, active.split(",")))
        _, _, path = package.partition(" (")
        is_native_owner = bool(path) and (Path(path.removesuffix(")")) / "rustok-module.toml").is_file()
        if crate not in selected and (is_native_owner or crate in EXTRA_SCHEMA_ONLY_CRATES):
            allowed = {"migrations"}
            if crate == "flex":
                # Shared donor fields are available without standalone Flex.
                allowed = {"attached", "migrations"}
            elif crate == "rustok-digital-key":
                # Its migrations are the entire no-default-feature library.
                allowed = set()
            if active_features != allowed:
                violations.add(f"{crate}: unexpected features {active or '(none)'}; "
                               f"allowed {','.join(sorted(allowed)) or '(none)'}")
        if crate == "rustok-content-orchestration" and "rustok-content" not in selected:
            violations.add(f"{crate} linked without Content")
    return sorted(violations)


def build_servers(destination):
    env = os.environ.copy()
    # Use the same target directory for all profiles; copy each linked binary.
    target = Path(env.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    env.update(CARGO_TARGET_DIR=str(target))
    env.setdefault("CARGO_BUILD_JOBS", "2")
    revision = run("git", "rev-parse", "HEAD", output=True).strip()
    selections = []
    violations = []
    for name, manifest in MANIFESTS.items():
        require(run("git", "rev-parse", "HEAD", output=True).strip() == revision,
                "checkout changed while building the pilot profiles")
        env["RUSTOK_MODULES_MANIFEST"] = str(ROOT / manifest)
        features = run("cargo", "run", "--locked", "--quiet", "-p", "rustok-manifest",
                       "--bin", "rustok-release-composition", "--", "server", manifest,
                       "apps/server/Cargo.toml", env=env, output=True).strip()
        expected = CORE_FEATURES if name == "core" else CORE_FEATURES | {"mod-accounting", "mod-digital_key", "mod-media"}
        if name == "seller":
            expected |= {"mod-digiseller_connector"}
        require(set(features.split(",")) == expected, f"{name}: unexpected pilot feature set: {features}")
        violations.extend(f"[{name}] {edge}" for edge in optional_graph_violations(features, env))
        selections.append((name, features, env.copy()))

    require(not violations, "Unexpected optional dependencies before build:\n" + "\n".join(violations))
    for name, features, build_env in selections:
        require(run("git", "rev-parse", "HEAD", output=True).strip() == revision,
                "checkout changed while building the pilot profiles")
        print(f"[{name}] building {features}", flush=True)
        run("cargo", "build", "--locked", "-p", "rustok-server", "--bin", "rustok-server",
            "--no-default-features", "--features", features, env=build_env)
        shutil.copy2(target / "debug/rustok-server", destination / name)
    require(run("git", "rev-parse", "HEAD", output=True).strip() == revision,
            "checkout changed while building the pilot profiles")


@contextlib.contextmanager
def postgres(pg_bin, pg_share, work):
    # libpq must not inherit ambient PGHOSTADDR / PGSERVICE settings.
    pg_env = {k: os.environ[k] for k in ("PATH", "HOME", "LANG", "LD_LIBRARY_PATH") if k in os.environ}
    port = free_port()
    data = work / "pgdata"
    secret = secrets.token_hex(24)
    pwfile = work / "pg-password"
    pwfile.write_text(secret + "\n")
    args = ["-L", pg_share] if pg_share else []
    run(str(pg_bin / "initdb"), *args, "-D", data, "--username=pilot",
        "--auth-host=scram-sha-256", "--auth-local=trust", f"--pwfile={pwfile}",
        "--no-locale", "--encoding=UTF8", env=pg_env, output=True)
    pwfile.unlink()
    try:
        run(str(pg_bin / "pg_ctl"), "-D", data, "-l", work / "postgres.log",
            "-o", f"-h 127.0.0.1 -p {port} -k {shlex.quote(str(work))}",
            "-w", "start", env=pg_env, output=True)
        for name in MANIFESTS:
            run(str(pg_bin / "createdb"), "-h", work, "-p", str(port),
                "-U", "pilot", "-w", name, env=pg_env)
        yield f"postgres://pilot:{secret}@127.0.0.1:{port}"
    finally:
        if (data / "postmaster.pid").exists():
            run(str(pg_bin / "pg_ctl"), "-D", data, "-m", "fast", "-w", "stop", env=pg_env, output=True)


def http(base, path, *, payload=None, token=None, raw=None, headers=None, status=200):
    opts = {"x-tenant-slug": TENANT}
    if token:
        opts["Authorization"] = f"Bearer {token}"
    if headers:
        opts.update(headers)
    if payload is not None:
        opts["Content-Type"] = "application/json"
        raw = json.dumps(payload).encode()
    request = Request(base + path, headers=opts, data=raw)
    try:
        reply = OPENER.open(request, timeout=8)
    except HTTPError as error:
        reply = error
    with reply:
        require(reply.code == status, f"{request.get_method()} {path}: HTTP {reply.code}, expected {status}")
        body = reply.read()
        if status == 200 and reply.headers.get_content_type() == "application/json":
            return json.loads(body)
        return None


@contextlib.contextmanager
def host(binary, env, work, name):
    port = free_port()
    base = f"http://127.0.0.1:{port}"
    log = work / f"{name}.log"
    with log.open("w") as stream:
        process = subprocess.Popen([binary], cwd=work, env={**env, "RUSTOK_PORT": str(port)},
                                   stdout=stream, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 180
            while time.monotonic() < deadline:
                require(process.poll() is None, f"{name}: server exited before readiness")
                try:
                    http(base, "/health/ready")
                except (URLError, RuntimeError, TimeoutError):
                    time.sleep(0.5)
                else:
                    yield base
                    return
            raise RuntimeError(f"{name}: server readiness timed out")
        except Exception:
            print(f"[{name}] last server log lines:", file=sys.stderr)
            print("\n".join(log.read_text().splitlines()[-30:]), file=sys.stderr)
            raise
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=30)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def graphql(base, token, query, variables=None):
    result = http(base, "/api/graphql", token=token,
                  payload={"query": query, "variables": variables or {}})
    require(not result.get("errors"), f"GraphQL rejected operation: {query.split('{', 1)[0].strip()}")
    return result["data"]


def login(base, password):
    return http(base, "/api/auth/login",
                payload={"email": EMAIL, "password": password})["access_token"]


def registry(base, token, expected):
    rows = graphql(base, token, "{ moduleRegistry(limit: 100) { moduleSlug enabled } }")["moduleRegistry"]
    actual = {row["moduleSlug"] for row in rows}
    require(len(rows) == len(expected) and actual == expected,
            f"registry mismatch: missing {sorted(expected - actual)}, extra {sorted(actual - expected)}")
    require(all(row["enabled"] for row in rows), "selected module is not active for the pilot tenant")
    http(base, "/admin/", status=404)


def toggle_supplier(base, token, enabled):
    modules = graphql(
        base, token, "{ moduleRegistry(limit: 100) { moduleSlug lifecycleRevision } }",
    )["moduleRegistry"]
    revision = next(row["lifecycleRevision"] for row in modules
                    if row["moduleSlug"] == "digiseller_connector")
    result = graphql(
        base, token,
        "mutation PilotToggle($enabled: Boolean!, $revision: Int!, $key: UUID!) {"
        " toggleModule(moduleSlug: \"digiseller_connector\", enabled: $enabled,"
        " expectedRevision: $revision, idempotencyKey: $key) { enabled } }",
        {"enabled": enabled, "revision": revision, "key": str(uuid4())},
    )["toggleModule"]
    require(result["enabled"] == enabled, "connector module change did not take effect")


def create_bridge(base, token):
    permissions = ["digital_keys:create", "digital_keys:read", "digital_keys:resolve"]
    return graphql(
        base, token,
        "mutation PilotBridge($input: CreateOAuthAppInput!) {"
        " createOAuthApp(input: $input) { app { clientId } clientSecret } }",
        {"input": {"name": "Pilot bridge", "slug": "pilot-bridge", "appType": "SERVICE",
                   "scopes": permissions, "grantTypes": ["client_credentials"],
                   "grantedPermissions": permissions}},
    )["createOAuthApp"]


def exercise_keys(base, token, bridge, supplier_check=None):
    for code, account_type in [("pilot-stock", "asset"), ("pilot-expense", "expense")]:
        http(base, "/api/accounting/accounts", token=token,
             headers={"Idempotency-Key": code},
             payload={"code": code, "name": code, "account_type": account_type})
    http(base, "/api/accounting/posting-rules", token=token,
         headers={"Idempotency-Key": "pilot-issue-rule"},
         payload={"document_type": "digital_key", "operation_type": "issue",
                  "debit_account_code": "pilot-expense", "credit_account_code": "pilot-stock"})
    batch_id = str(uuid4())
    query = urlencode({"id": batch_id, "format": "csv", "source": "pilot", "pool": POOL,
                       "location": "pilot", "currency": "USD", "unit_cost": "2.50"})
    imported = http(base, f"/api/digital-keys/imports?{query}", token=token,
                    headers={"Content-Type": "text/csv"},
                    raw=f"product_key\nPILOT-{uuid4()}\n".encode())
    require(imported["id"] == batch_id, "import receipt does not match the batch")
    if supplier_check:
        supplier_check()
    service = http(base, "/api/oauth/token", headers={"Content-Type": "application/x-www-form-urlencoded"},
                   raw=urlencode({"grant_type": "client_credentials",
                                  "client_id": bridge["app"]["clientId"],
                                  "client_secret": bridge["clientSecret"],
                                  "scope": "digital_keys:create"}).encode())["access_token"]
    receipt = http(base, "/api/digital-keys/invoices", token=service,
                   payload={"invoice_id": "pilot", "invoice_number": "pilot", "order_id": "pilot",
                            "store_id": "pilot", "paid_at": int(time.time() * 1000),
                            "lines": [{"line_id": "1", "pool": POOL, "quantity": 1}]})["id"]
    http(base, f"/api/digital-keys/invoices/{receipt}/approve", token=token, raw=b"")
    invoice = http(base, f"/api/digital-keys/invoices/{receipt}", token=token)
    require(sum(row["quantity"] for row in invoice["allocations"]) == 1, "expected one issued key")
    path = f"/api/digital-keys/accounting/issue/{receipt}"
    journal = http(base, path, token=token, raw=b"")["id"]
    require(http(base, path, token=token, raw=b"")["id"] == journal, "posting replay changed journal ID")
    rows = http(base, "/api/accounting/journal?" + urlencode({"document_id": receipt}),
                token=token)["entries"]
    require([row["id"] for row in rows] == [journal], "invoice did not yield exactly one journal entry")
    entry = http(base, f"/api/accounting/journal/{journal}", token=token)
    lines = {(p["account_code"], p["direction"], p["amount_minor"], p["currency_code"])
             for p in entry["postings"]}
    require(len(entry["postings"]) == 2 and lines == {
        ("pilot-expense", "debit", 250, "USD"), ("pilot-stock", "credit", 250, "USD"),
    }, "journal does not match the issued key cost")


def pilot(bins, work, db, config, jwt):
    password = "Pilot-Aa1!" + secrets.token_hex(16)
    config.mkdir()
    source = (ROOT / "apps/server/config/browser-smoke.yaml").read_text()
    require(source.count("oauth_enabled: false") == 1, "smoke OAuth configuration changed")
    require(source.count("      delivery_profile: outbox") == 1, "smoke Events configuration changed")
    # A deliberately absent, absolute broker path proves that this Core
    # configuration can reach readiness and restart without a broker on PATH.
    events = ("      delivery_profile: outbox\n"
              "      iggy:\n"
              "        mode: bundled\n"
              "        bundled:\n"
              f"          executable: {json.dumps(str(work / 'missing-iggy-server'))}\n"
              f"          data_dir: {json.dumps(str(work / 'unused-iggy-data'))}\n"
              "          tcp_port: 8090\n"
              "          http_port: 3000")
    (config / "browser-smoke.yaml").write_text(
        source.replace("oauth_enabled: false", "oauth_enabled: true")
        .replace("      delivery_profile: outbox", events)
    )
    env = {k: os.environ[k] for k in ("PATH", "HOME", "LANG", "LD_LIBRARY_PATH") if k in os.environ}
    env.update(RUSTOK_ENV="browser-smoke", RUSTOK_CONFIG_DIR=str(config),
               RUSTOK_JWT_KEYRING_FILE=str(jwt), JWT_ISSUER="https://pilot.example.invalid",
               RUSTOK_BINDING="127.0.0.1",
               SUPERADMIN_EMAIL=EMAIL, SUPERADMIN_PASSWORD=password,
               SUPERADMIN_TENANT_SLUG=TENANT, SUPERADMIN_TENANT_NAME="Pilot",
               RUSTOK_ARTIFACT_NODE_ID=str(uuid4()), DATABASE_AUTO_MIGRATE="true")
    for name, filename in MANIFESTS.items():
        profile_env = env.copy()
        manifest = ROOT / filename
        modules = tomllib.loads(manifest.read_text())["modules"]
        expected = set(modules)
        required = {"modules", "auth", "rbac", "tenant", "cache", "channel", "email",
                    "index", "search", "outbox", "events", "iggy_connector", "translation"}
        selected = required if name == "core" else required | {"digital_key", "accounting", "media"}
        if name == "seller":
            selected |= {"digiseller_connector"}
        require(expected == selected, f"{name}: unexpected pilot manifest membership")
        require({slug for slug, spec in modules.items() if spec.get("required")} == required,
                f"{name}: unexpected required membership")
        profile_env.update(DATABASE_URL=f"{db}/{name}", RUSTOK_MODULES_MANIFEST=str(manifest))
        if name != "core":
            profile_env["RUSTOK_DIGITAL_KEY_KEYRING"] = json.dumps({
                "active": "pilot",
                "encryption": {"pilot": {"resolver": "env", "key": "PILOT_ENCRYPTION"}},
                "fingerprint": {"resolver": "env", "key": "PILOT_FINGERPRINT"},
            })
            profile_env.update(PILOT_ENCRYPTION=secrets.token_hex(32), PILOT_FINGERPRINT=secrets.token_hex(32))
        print(f"[{name}] migration, startup, login and registry", flush=True)
        with host(bins / name, profile_env, work, name) as base:
            token = login(base, password)
            registry(base, token, expected)
            http(base, "/supplier/stock", payload={}, status=404)
            if name != "core":
                bridge = create_bridge(base, token)
                # Read the disposable host's own login token only to configure its fixture.
                segment = token.split(".")[1]
                tenant_id = json.loads(base64.urlsafe_b64decode(segment + "=" * (-len(segment) % 4)))["tenant_id"]
        if name != "core":
            profile_env["RUSTOK_DIGITAL_KEY_STORES"] = json.dumps({
                bridge["app"]["clientId"]: {"store_id": "pilot", "pools": [POOL],
                                             "issue_on_delivery": False},
            })
        supplier_secret = secrets.token_hex(24)
        if name == "seller":
            profile_env.update(
                DIGISELLER_TENANT_ID=tenant_id, RUSTOK_CLIENT_ID=bridge["app"]["clientId"],
                RUSTOK_CLIENT_SECRET=bridge["clientSecret"], RUSTOK_STORE_ID="pilot",
                DIGISELLER_SELLER_ID="1", DIGISELLER_SELLER_API_KEY=secrets.token_hex(24),
                DIGISELLER_SUPPLIER_KEY=supplier_secret,
                DIGISELLER_PRODUCTS=json.dumps({"pilot": {"product_id": 1, "pool": POOL}}),
            )
        print(f"[{name}] restart and registry", flush=True)
        with host(bins / name, profile_env, work, f"{name}-restart") as base:
            token = login(base, password)
            registry(base, token, expected)
            if name != "seller":
                http(base, "/supplier/stock", payload={}, status=404)

            def supplier_check():
                signed = sha256(f"pilot:1:{supplier_secret}".encode()).hexdigest()
                request = {"product_id": "pilot", "count": 1, "sign": signed}
                http(base, "/supplier/stock", payload={**request, "sign": "0" * 64}, status=403)
                reply = http(base, "/supplier/stock", payload=request)
                require(reply == {"product_id": "pilot", "count": 1},
                        "native DigiSeller stock did not use the bound Digital Keys pool")
                toggle_supplier(base, token, False)
                http(base, "/supplier/stock", payload=request, status=404)
                toggle_supplier(base, token, True)
                require(http(base, "/supplier/stock", payload=request) == reply,
                        "native supplier did not recover after re-enabling it")

            if name != "core":
                print(f"[{name}] import, issue and replay Accounting posting", flush=True)
                exercise_keys(base, token, bridge, supplier_check if name == "seller" else None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pg-bin", type=Path, default=None)
    parser.add_argument("--pg-share", type=Path, help="PostgreSQL share directory for relocated binaries")
    binaries = parser.add_mutually_exclusive_group()
    binaries.add_argument("--binaries", type=Path, help="reuse previously built 'core', 'keys' and 'seller' binaries")
    binaries.add_argument("--save-binaries", type=Path, help="save built binaries to a new directory for a repeat run")
    args = parser.parse_args()
    initdb = shutil.which("initdb")
    require(args.pg_bin or initdb, "set --pg-bin to the directory containing PostgreSQL initdb and pg_ctl")
    pg_bin = (args.pg_bin or Path(initdb).parent).resolve()
    # Cargo may intentionally use a TMPDIR inside the standard target. The
    # disposable database and its private keyring must stay outside the checkout.
    private_tmp = Path(tempfile.gettempdir()).resolve()
    if private_tmp.is_relative_to(ROOT):
        private_tmp = Path("/tmp").resolve()
    require(not private_tmp.is_relative_to(ROOT), "pilot runtime data must stay outside the repository")
    with tempfile.TemporaryDirectory(dir=private_tmp, prefix="rustok-digital-pilot-") as directory:
        work = Path(directory)
        jwt = work / "jwt.json"
        run("python3", ROOT / "scripts/dev/provision-jwt-keyring.py", "--output", jwt)
        bins = (args.binaries or args.save_binaries or work).resolve()
        if args.save_binaries:
            bins.mkdir(mode=0o700)
        if not args.binaries:
            build_servers(bins)
        for name in MANIFESTS:
            require((bins / name).is_file(), f"missing server binary: {name}")
        with postgres(pg_bin, args.pg_share, work) as db:
            pilot(bins, work, db, work / "config", jwt)
    print("PASS: Core (13), Digital Keys (16), DigiSeller (17), restart, connector toggle and exactly-one posting")


if __name__ == "__main__":
    main()
