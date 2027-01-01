#!/usr/bin/env python3
"""Build Core and Digital Case, optionally running the disposable PostgreSQL acceptance pilot; also verifies stock Content installation."""

import argparse
import base64
import contextlib
from hashlib import file_digest, sha256
import json
import os
import re
from pathlib import Path
import secrets
import shutil
import socket
import socketserver
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode, urlsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
MANIFESTS = {
    "core": "modules.browser-smoke.toml",
    "digital_case": "modules.digital-case.toml",
}
STOCK_MANIFESTS = {**MANIFESTS, "content": "modules.content.toml"}
CORE_FEATURES = {"redis-cache", "mod-translation"}
BACKUP_CONTROL_ENV = (
    "RUSTOK_BACKUP_CONTROL_DATABASE_URL", "RUSTOK_BACKUP_CONTROL_DATABASE",
    "RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER", "RUSTOK_BACKUP_CONTROL_DATABASE_OID",
)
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
    return subprocess.run(args, check=True, cwd=cwd, env=env, encoding="utf-8",
                          stdout=subprocess.PIPE if output else None).stdout


# Most native owners expose package metadata. These additional packages
# have a runtime but are not selectable native modules in every profile.
EXTRA_SCHEMA_ONLY_CRATES = {
    "rustok-mcp", "rustok-content", "rustok-pricing", "rustok-product",
    "rustok-marketplace-listing", "rustok-marketplace-seller",
}


PILOT_EXCLUDED_CRATES = {
    "alloy", "rustok-taxonomy", "rhai", "rustok-ai", "rustok-ai-alloy", "aws-sdk-secretsmanager", "aws-sdk-sso", "aws-sdk-ssooidc",
    "azure_security_keyvault_secrets", "google-cloud-secretmanager-v1",
    "leptos", "leptos_axum", "rustok-index-admin", "rustok-admin", "rustok-storefront",
    "rustok-cart", "rustok-commerce", "rustok-fulfillment", "rustok-inventory", "rustok-order", "rustok-payment",
    "rustok-blog", "rustok-comments", "rustok-content", "rustok-forms", "rustok-forum", "rustok-marketplace-allocation", "rustok-marketplace-balance", "rustok-marketplace-commission",
    "rustok-marketplace-listing", "rustok-marketplace-payout", "rustok-marketplace-seller",
    "rustok-customer", "rustok-region", "rustok-profiles", "rustok-social-graph", "rustok-pricing", "rustok-product", "rustok-product-bundles",
    "rustok-mcp", "rustok-moderation", "rustok-navigation", "rustok-pages", "rustok-product-relations", "rustok-seo", "rustok-workflow",
}


def server_graph(features, env, target=None, *, with_depth=False):
    args = ["cargo", "tree", "--locked", "-p", "rustok-server",
            "--no-default-features", "--features", features,
            "-e", "normal,build", "--prefix", "depth" if with_depth else "none", "--format", "{p}|{f}"]
    if target:
        args.extend(("--target", target))
    return run(*args, env=env, output=True).splitlines()


def selected_crates(manifest):
    return {spec["crate"] for spec in tomllib.loads(manifest.read_text())["modules"].values()}


def optional_graph_violations(edges, env):
    manifest = ROOT / env["RUSTOK_MODULES_MANIFEST"]
    selected = selected_crates(manifest)
    violations = set()
    for line in edges:
        package, _, active = line.partition("|")
        crate = package.split(" ", 1)[0]
        if crate in PILOT_EXCLUDED_CRATES or (
                crate in {"rustok-media", "rustok-accounting", "rustok-digital-key"} and crate not in selected):
            violations.add(f"{crate}: outside the two pilot server compositions")
        active = active.removesuffix(" (*)")
        active_features = set(filter(None, active.split(",")))
        _, _, path = package.partition(" (")
        is_native_owner = bool(path) and (Path(path.removesuffix(")")) / "rustok-module.toml").is_file()
        if crate not in selected and (is_native_owner or crate in EXTRA_SCHEMA_ONLY_CRATES):
            allowed = {"migrations"}
            if crate == "flex":
                # Shared donor fields are available without standalone Flex.
                allowed = {"attached", "migrations"}
            if active_features != allowed:
                violations.add(f"{crate}: unexpected features {active or '(none)'}; "
                               f"allowed {','.join(sorted(allowed)) or '(none)'}")
        if crate == "rustok-content-orchestration" and "rustok-content" not in selected:
            violations.add(f"{crate} linked without Content")
    return sorted(violations)


def linked_server(features, env):
    messages = run("cargo", "build", "--locked", "-p", "rustok-server", "--bin", "rustok-server",
                   "--no-default-features", "--features", features,
                   "--message-format=json-render-diagnostics", env=env, output=True)
    executables = set()
    for line in messages.splitlines():
        event = json.loads(line)
        target = event.get("target", {})
        if (event.get("reason") == "compiler-artifact" and event.get("executable")
                and target.get("name") == "rustok-server" and "bin" in target.get("kind", [])):
            executables.add(Path(event["executable"]))
    require(len(executables) == 1, "Cargo did not report exactly one linked rustok-server binary")
    return executables.pop().resolve(strict=True)


def binary_name(profile):
    return profile + (".exe" if os.name == "nt" else "")


def pilot_selections(env):
    selections = []
    for name, manifest in MANIFESTS.items():
        env = dict(env, RUSTOK_MODULES_MANIFEST=str(ROOT / manifest))
        features = run("cargo", "run", "--locked", "--quiet", "-p", "rustok-manifest",
                       "--bin", "rustok-release-composition", "--", "server", manifest,
                       "apps/server/Cargo.toml", env=env, output=True).strip()
        expected = CORE_FEATURES
        if name == "digital_case":
            expected = expected | {"mod-accounting", "mod-digital_key", "mod-flex", "mod-media", "mod-digiseller_connector"}
        require(set(features.split(",")) == expected, f"{name}: unexpected pilot feature set: {features}")
        selections.append((name, features, env))
    return selections


def graph_paths(lines):
    """Keep direct callers even when Cargo abbreviates a repeated subtree."""
    edges = []
    parents = {}
    stack = []
    for line in lines:
        match = re.fullmatch(r"(\d+)(.+)", line)
        if match is None:
            continue
        depth = int(match[1])
        edge = match[2]
        crate = edge.split(" ", 1)[0]
        del stack[depth:]
        require(len(stack) == depth, f"unexpected Cargo graph depth: {line}")
        if stack:
            parents.setdefault(crate, set()).add(stack[-1])
        stack.append(crate)
        edges.append(edge)
    require(bool(edges), "Cargo dependency graph is empty")
    return edges, parents


def graph_package_id(edge):
    # Retain version, but not machine-specific path or active features.
    return edge.partition("|")[0].partition(" (")[0]


def pilot_package_comparison(core, digital_case):
    core, digital_case = set(core), set(digital_case)
    core_only = sorted(core - digital_case)
    digital_case_only = sorted(digital_case - core)
    violations = []
    if not core < digital_case:
        violations.append("Core must be a strict subset of Digital Case in the Cargo graph")
    return {"core_only": core_only, "digital_case_only": digital_case_only, "violations": violations}


def dependency_audit(target):
    profiles = {}
    for name, features, env in pilot_selections(os.environ):
        edges, parents = graph_paths(server_graph(features, env, target, with_depth=True))
        packages = {}
        for edge in edges:
            active = edge.partition("|")[2]
            # Keep each resolved host or target feature set.
            package = graph_package_id(edge)
            packages.setdefault(package, set()).add(active.removesuffix(" (*)"))
        selected = selected_crates(ROOT / env["RUSTOK_MODULES_MANIFEST"])
        historical_schema_packages = sorted(
            package for package, variants in packages.items()
            if (crate := package.split(" ", 1)[0]) not in selected
            and (crate.endswith("-migrations") or variants == {"migrations"})
        )
        profiles[name] = {
            "package_count": len(packages),
            "manifest_module_count": len(selected),
            "packages": {package: sorted(variants) for package, variants in packages.items()},
            "historical_schema_packages": historical_schema_packages,
            "historical_schema_required_by": {
                package: sorted(parents.get(package.split(" ", 1)[0], ()))
                for package in historical_schema_packages
            },
            "violations": optional_graph_violations(edges, env),
        }
    adapter_profiles = (
        ("rustok-events-module", "profile-read,outbox-worker", False),
        ("rustok-events-module", "profile-control", True),
        ("rustok-iggy-connector", "migrations", False),
        ("rustok-iggy-connector", "iggy,migrations", True),
    )
    adapters = []
    for package, features, expects_sdk in adapter_profiles:
        graph = run("cargo", "tree", "--locked", "--target", target, "-p", package,
                    "--no-default-features", "--features", features,
                    "-e", "normal,build", "--prefix", "none", "--format", "{p}", output=True)
        packages = {line.partition(" (")[0] for line in graph.splitlines() if " v" in line}
        has_sdk = any(item.startswith("iggy v") for item in packages)
        adapters.append({
            "package": package, "features": features, "package_count": len(packages),
            "iggy_sdk": has_sdk,
            "violations": [] if has_sdk == expects_sdk else [
                "expected the Iggy SDK" if expects_sdk else "unexpected Iggy SDK"
            ],
        })
    comparison = pilot_package_comparison(profiles["core"]["packages"],
                                          profiles["digital_case"]["packages"])
    print(json.dumps({"target": target, "profiles": profiles, "comparison": comparison,
                      "events_adapters": adapters}, indent=2, sort_keys=True))
    return int(any(entry["violations"] for entry in [*profiles.values(), comparison, *adapters]))


def build_servers(destination):
    env = os.environ.copy()
    # Use the same target directory for all profiles; copy each linked binary.
    target = Path(env.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    env.update(CARGO_TARGET_DIR=str(target))
    env.setdefault("CARGO_BUILD_JOBS", "2")
    revision = run("git", "rev-parse", "HEAD", output=True).strip()
    selections = pilot_selections(env)
    graphs = {name: server_graph(features, build_env)
              for name, features, build_env in selections}
    violations = [
        f"[{name}] {violation}"
        for name, _, build_env in selections
        for violation in optional_graph_violations(graphs[name], build_env)
    ]
    comparison = pilot_package_comparison(map(graph_package_id, graphs["core"]),
                                          map(graph_package_id, graphs["digital_case"]))
    violations.extend(comparison["violations"])

    require(not violations, "Unexpected optional dependencies before build:\n" + "\n".join(violations))
    for name, features, build_env in selections:
        require(run("git", "rev-parse", "HEAD", output=True).strip() == revision,
                "checkout changed while building the pilot profiles")
        print(f"[{name}] building {features}", flush=True)
        executable = linked_server(features, build_env)
        require(executable.is_file() and executable.suffix.lower() == Path(binary_name(name)).suffix,
                f"{name}: Cargo output does not match the native binary format")
        saved = destination / binary_name(name)
        shutil.copy2(executable, saved)
        with saved.open("rb") as stream:
            digest = file_digest(stream, "sha256").hexdigest()
        print(f"[{name}] linked {saved.name} ({saved.stat().st_size} bytes, sha256:{digest})",
              flush=True)
    require(run("git", "rev-parse", "HEAD", output=True).strip() == revision,
            "checkout changed while building the pilot profiles")


def fixture_environment():
    return {k: os.environ[k] for k in ("PATH", "HOME", "LANG", "LD_LIBRARY_PATH") if k in os.environ}


def start_postgres(pg_bin, work, port):
    # The installed Core always uses a TCP endpoint. Use that same explicit
    # endpoint for fixture administration; never depend on a trusted local
    # Unix socket (it may also be prohibited in an isolated runner).
    run(str(pg_bin / "pg_ctl"), "-D", work / "pgdata", "-l", work / "postgres.log",
        "-o", f"-h 127.0.0.1 -p {port} -c unix_socket_directories=''",
        "-w", "start", env=fixture_environment(), output=True)


def postgres_client(db):
    endpoint = urlsplit(db)
    require(endpoint.scheme == "postgres" and endpoint.hostname == "127.0.0.1"
            and endpoint.username == "pilot" and endpoint.port is not None
            and re.fullmatch(r"[0-9a-f]{48}", endpoint.password or "")
            and not (endpoint.path or endpoint.query or endpoint.fragment),
            "PostgreSQL fixture administration requires its own disposable loopback endpoint")
    args = ["-h", "127.0.0.1", "-p", str(endpoint.port), "-U", "pilot", "-w"]
    return args, {**fixture_environment(), "PGPASSWORD": endpoint.password}


def create_pilot_db(pg_bin, db, database):
    args, env = postgres_client(db)
    run(str(pg_bin / "createdb"), *args, database, env=env)


def stop_postgres(pg_bin, work):
    data = work / "pgdata"
    if (data / "postmaster.pid").exists():
        run(str(pg_bin / "pg_ctl"), "-D", data, "-m", "fast", "-w", "stop",
            env=fixture_environment(), output=True)


@contextlib.contextmanager
def postgres(pg_bin, pg_share, work, databases=MANIFESTS):
    # libpq must not inherit ambient PGHOSTADDR / PGSERVICE settings.
    pg_env = fixture_environment()
    port = free_port()
    data = work / "pgdata"
    secret = secrets.token_hex(24)
    pwfile = work / "pg-password"
    pwfile.write_text(secret + "\n")
    args = ["-L", pg_share] if pg_share else []
    run(str(pg_bin / "initdb"), *args, "-D", data, "--username=pilot",
        "--auth-host=scram-sha-256", "--auth-local=scram-sha-256", f"--pwfile={pwfile}",
        "--no-locale", "--encoding=UTF8", env=pg_env, output=True)
    pwfile.unlink()
    try:
        start_postgres(pg_bin, work, port)
        db = f"postgres://pilot:{secret}@127.0.0.1:{port}"
        for name in databases:
            create_pilot_db(pg_bin, db, name)
        yield db
    finally:
        stop_postgres(pg_bin, work)


@contextlib.contextmanager
def backup_control_fixture(pg_bin, pg_share, work, application_db, lease_test):
    # Backup is mandatory Core and its health probe deliberately refuses
    # absent or incorrect independent control configuration. Provision a
    # genuinely separate PostgreSQL cluster, not another database in the
    # application's restore domain. Only the real Backup owner initializes it.
    control_work = work / "backup-control"
    control_work.mkdir(mode=0o700)
    app_system = pilot_sql(pg_bin, application_db, "postgres",
                          "SELECT system_identifier FROM pg_control_system()")
    with postgres(pg_bin, pg_share, control_work, databases=()) as control_admin:
        system = pilot_sql(pg_bin, control_admin, "postgres",
                           "SELECT system_identifier FROM pg_control_system()")
        require(system.isdecimal() and app_system.isdecimal() and system != app_system,
                "Backup control and application clusters must have different physical identities")
        password = secrets.token_hex(24)
        database = "rustok_backup_control_native_pilot"
        owner = "backup_control_operator"
        # Static names and a generated lowercase hex password, never caller SQL.
        pilot_sql(pg_bin, control_admin, "postgres",
                  f"CREATE ROLE {owner} LOGIN NOSUPERUSER PASSWORD '{password}'")
        pilot_sql(pg_bin, control_admin, "postgres",
                  f"CREATE DATABASE {database} OWNER {owner} TEMPLATE template0")
        pilot_sql(pg_bin, control_admin, "postgres",
                  f"REVOKE CONNECT ON DATABASE {database} FROM PUBLIC")
        oid = pilot_sql(pg_bin, control_admin, "postgres",
                        f"SELECT oid FROM pg_database WHERE datname='{database}'")
        require(oid.isdecimal() and 0 < int(oid) <= 4294967295, "invalid Backup control database OID")
        binding = dict(zip(BACKUP_CONTROL_ENV, (
            f"postgres://{owner}:{password}@127.0.0.1:{urlsplit(control_admin).port}/{database}",
            database, system, oid,
        )))
        init_env = {**fixture_environment(), **binding,
                    "RUSTOK_NATIVE_PILOT_BACKUP_CONTROL_INIT": "isolated-native-pilot",
                    "RUSTOK_NATIVE_PILOT_APPLICATION_SYSTEM_IDENTIFIER": app_system}
        evidence = run(lease_test, "initialize_native_pilot_backup_control", "--ignored", "--exact",
                       "--nocapture", env=init_env, output=True)
        marker = "PASS: independent Backup control cluster initialized and healthy"
        require(marker in evidence.splitlines(), "Backup control owner initialization was not verified")
        print(marker, flush=True)
        yield binding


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
        if status in (200, 503) and reply.headers.get_content_type() == "application/json":
            return json.loads(body)
        return None


def owned_loopback_listener(process, binary, base):
    """Fail if the exact child does not own the only listener for this endpoint."""
    require(process.poll() is None, "the candidate process has exited")
    proc = Path("/proc") / str(process.pid)
    try:
        require((proc / "exe").samefile(binary), "the child is not running the verified copy")
        address = int.from_bytes(socket.inet_aton("127.0.0.1"), sys.byteorder)
        port = int(base.rsplit(":", 1)[1])
        endpoint = f"{address:08X}:{port:04X}"
        listeners = [
            row[9] for line in (proc / "net/tcp").read_text().splitlines()[1:]
            if (row := line.split())[1] == endpoint and row[3] == "0A"
        ]
        require(len(listeners) == 1, "the test endpoint has no unique listening socket")
        socket_link = f"socket:[{listeners[0]}]"
        for fd in (proc / "fd").iterdir():
            try:
                if os.readlink(fd) == socket_link:
                    return listeners[0]
            except FileNotFoundError:
                # An unrelated request FD can close during enumeration.
                continue
    except OSError as error:
        raise RuntimeError("cannot verify the candidate's listening socket") from error
    raise RuntimeError("the test endpoint is not owned by the candidate")


def exact_readiness(base, process, binary, status=200, *, headers=None):
    before = owned_loopback_listener(process, binary, base)
    body = http(base, "/health/ready", status=status, headers=headers)
    require(owned_loopback_listener(process, binary, base) == before,
            "the candidate listener changed during the readiness request")
    states = {"ok", "degraded"} if status == 200 else {"unhealthy"}
    require(isinstance(body, dict) and body.get("status") in states,
            f"readiness returned an unexpected body for HTTP {status}")
    return body


def candidate_preflight(base, process, binary, status=200):
    before = owned_loopback_listener(process, binary, base)
    value = http(base, "/health/candidate", status=status)
    require(owned_loopback_listener(process, binary, base) == before,
            "candidate listener changed during preflight")
    expected = "passed" if status == 200 else "unavailable"
    require(value == {"preflight": expected}, "invalid or expanded candidate diagnostic")


@contextlib.contextmanager
def host(binary, env, work, name, *, exact=False, candidate_status=None, managed=False):
    port = free_port()
    base = f"http://127.0.0.1:{port}"
    log = work / f"{name}.log"
    with log.open("w") as stream:
        args = [binary] if candidate_status is None else [binary, "native-candidate", str(port)]
        require(not managed or candidate_status is None, "managed serving and candidate modes are distinct")
        if managed:
            args.append("native-managed")
        process = subprocess.Popen(args, cwd=work, env={**env, "RUSTOK_PORT": str(port)},
                                   stdin=subprocess.PIPE if managed else None,
                                   stdout=stream, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 180
            while time.monotonic() < deadline:
                require(process.poll() is None, f"{name}: server exited before readiness")
                try:
                    if candidate_status is not None:
                        candidate_preflight(base, process, binary, candidate_status)
                    elif exact:
                        exact_readiness(base, process, binary)
                    else:
                        http(base, "/health/ready")
                except (URLError, RuntimeError, TimeoutError):
                    time.sleep(0.5)
                else:
                    yield base, process
                    return
            raise RuntimeError(f"{name}: server readiness timed out")
        except Exception:
            print(f"[{name}] last server log lines:", file=sys.stderr)
            print("\n".join(log.read_text().splitlines()[-30:]), file=sys.stderr)
            raise
        finally:
            if process.stdin is not None:
                process.stdin.close()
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


def module_registry(base, token):
    rows = []
    snapshot = None
    total = None
    while True:
        page = graphql(base, token,
                       "query PilotRegistry($offset: Int!, $snapshot: String) {"
                       " moduleRegistry(limit: 100, offset: $offset, snapshot: $snapshot) {"
                       " snapshot totalCount rows { moduleSlug enabled lifecycleRevision } } }",
                       {"offset": len(rows), "snapshot": snapshot})["moduleRegistry"]
        if snapshot is not None:
            require(page["snapshot"] == snapshot and page["totalCount"] == total,
                    "module registry changed during fixture pagination")
        snapshot = page["snapshot"]
        total = page["totalCount"]
        require(0 <= total < 1000 and len(page["rows"]) == min(100, total - len(rows)),
                "module registry fixture returned an incomplete page")
        rows.extend(page["rows"])
        if len(rows) == total:
            return rows


def registry(base, token, expected):
    rows = module_registry(base, token)
    actual = {row["moduleSlug"] for row in rows}
    require(len(rows) == len(expected) and actual == expected,
            f"registry mismatch: missing {sorted(expected - actual)}, extra {sorted(actual - expected)}")
    require(all(row["enabled"] for row in rows), "selected module is not active for the pilot tenant")
    http(base, "/admin/", status=404)


def toggle_module(base, token, slug, enabled):
    modules = module_registry(base, token)
    revision = next(row["lifecycleRevision"] for row in modules
                    if row["moduleSlug"] == slug)
    result = graphql(
        base, token,
        "mutation PilotToggle($slug: String!, $enabled: Boolean!, $revision: Int!, $key: UUID!) {"
        " toggleModule(moduleSlug: $slug, enabled: $enabled,"
        " expectedRevision: $revision, idempotencyKey: $key) { enabled } }",
        {"slug": slug, "enabled": enabled, "revision": revision, "key": str(uuid4())},
    )["toggleModule"]
    require(result["enabled"] == enabled, f"{slug} module change did not take effect")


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
    workspace = "/api/digital-keys/workspace"
    access = http(base, workspace, token=token)
    require(all(access.get(key) for key in ("can_read_journal", "can_post", "can_read_fields",
                                            "can_create_fields", "can_edit_fields")), "missing operator access")
    toggle_module(base, token, "accounting", False)
    masked = http(base, workspace, token=token)
    require(masked["can_receive"] and masked["can_decide"] and
            not any(masked[key] for key in ("can_read_journal", "can_post", "can_read_fields",
                                             "can_create_fields", "can_edit_fields")), "Accounting still available")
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
    http(base, path, token=token, raw=b"", status=403)
    toggle_module(base, token, "accounting", True)
    require(http(base, workspace, token=token) == access, "Accounting access did not recover")
    journal = http(base, path, token=token, raw=b"")["id"]
    toggle_module(base, token, "flex", False)
    limited = http(base, workspace, token=token)
    require(limited["can_read_journal"] and limited["can_post"] and not limited["can_read_fields"],
            "Flex toggle affected the wrong controls")
    toggle_module(base, token, "flex", True)
    require(http(base, workspace, token=token) == access, "Flex access did not recover")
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


def pilot_environment(work, config, jwt, password):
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
    env = fixture_environment()
    env.update(RUSTOK_ENV="browser-smoke", RUSTOK_CONFIG_DIR=str(config),
               RUSTOK_JWT_KEYRING_FILE=str(jwt), JWT_ISSUER="https://pilot.example.invalid",
               RUSTOK_BINDING="127.0.0.1",
               SUPERADMIN_EMAIL=EMAIL, SUPERADMIN_PASSWORD=password,
               SUPERADMIN_TENANT_SLUG=TENANT, SUPERADMIN_TENANT_NAME="Pilot",
               RUSTOK_ARTIFACT_NODE_ID=str(uuid4()), DATABASE_AUTO_MIGRATE="true")
    return env


def check_scoped_schema(pg_bin, db, profile, *, database=None):
    excluded = (
        "ai", "alloy", "blog", "comments", "content", "customer", "forms", "forum", "region",
        "cart", "commerce", "fulfillment", "inventory", "order", "payment", "marketplace_allocation", "marketplace_balance", "marketplace_commission",
        "marketplace_listing", "marketplace_payout", "marketplace_seller",
        "mcp", "moderation", "navigation", "pages", "pricing", "product", "product_bundles", "product_relations", "profiles", "seo", "social_graph", "taxonomy", "workflow",
    )
    require(profile in MANIFESTS, f"unknown schema profile {profile}")
    expectation = "NULL" if profile == "core" else "NOT NULL"
    if profile == "core":
        excluded += ("accounting", "digital_key", "media")
    digest = sha256(",".join(sorted(excluded)).encode("ascii")).hexdigest()
    binding = f"m20250101_000000_bind_standard_scope_{digest}"
    observed = pilot_sql(pg_bin, db, database or profile, f"""
        SELECT to_regclass('public.media_assets') IS {expectation}
           AND to_regclass('public.accounting_journal_transactions') IS {expectation}
           AND to_regclass('public.digital_key_batches') IS {expectation}
           AND to_regclass('public.digital_key_invoices') IS {expectation}
           AND to_regclass('public.digital_key_units') IS {expectation}
           AND to_regclass('public.carts') IS NULL
           AND to_regclass('public.checkout_operations') IS NULL
           AND to_regclass('public.customers') IS NULL
           AND to_regclass('public.regions') IS NULL
           AND to_regclass('public.region_translations') IS NULL
           AND to_regclass('public.profiles') IS NULL
           AND to_regclass('public.profile_translations') IS NULL
           AND to_regclass('public.social_graph_relations') IS NULL
           AND to_regclass('public.social_graph_index_source_completions') IS NULL
           AND to_regclass('public.fulfillments') IS NULL
           AND to_regclass('public.inventory_items') IS NULL
           AND to_regclass('public.orders') IS NULL
           AND to_regclass('public.order_field_definitions') IS NULL
           AND to_regclass('public.payment_collections') IS NULL
           AND to_regclass('public.nodes') IS NULL
           AND to_regclass('public.scripts') IS NULL
           AND to_regclass('public.script_executions') IS NULL
           AND to_regclass('public.taxonomy_terms') IS NULL
           AND to_regclass('public.node_translations') IS NULL
           AND to_regtype('public.content_status_enum') IS NULL
           AND to_regclass('public.ai_provider_profiles') IS NULL
           AND to_regclass('public.ai_chat_sessions') IS NULL
           AND to_regclass('public.ai_structured_executions') IS NULL
           AND to_regclass('public.blog_posts') IS NULL
           AND to_regclass('public.blog_post_routes') IS NULL
           AND to_regclass('public.blog_comments_tcp_delegation_schedule_state') IS NULL
           AND to_regclass('public.form_submissions') IS NULL
           AND to_regclass('public.forum_topics') IS NULL
           AND to_regclass('public.forum_replies') IS NULL
           AND to_regclass('public.topic_field_definitions') IS NULL
           AND to_regclass('public.comments') IS NULL
           AND to_regclass('public.comment_threads') IS NULL
           AND to_regclass('public.marketplace_sellers') IS NULL
           AND to_regclass('public.marketplace_listings') IS NULL
           AND to_regclass('public.marketplace_payouts') IS NULL
           AND to_regclass('public.marketplace_order_allocations') IS NULL
           AND to_regclass('public.marketplace_commission_assessments') IS NULL
           AND to_regclass('public.marketplace_ledger_entries') IS NULL
           AND to_regclass('public.mcp_clients') IS NULL
           AND to_regclass('public.pages') IS NULL
           AND to_regclass('public.page_translations') IS NULL
           AND to_regclass('public.page_templates') IS NULL
           AND to_regclass('public.seo_redirects') IS NULL
           AND to_regclass('public.seo_sitemap_jobs') IS NULL
           AND to_regclass('public.moderation_cases') IS NULL
           AND to_regclass('public.moderation_application_operations') IS NULL
           AND to_regclass('public.workflows') IS NULL
           AND to_regclass('public.products') IS NULL
           AND to_regclass('public.prices') IS NULL
           AND to_regclass('public.product_bundle_items') IS NULL
           AND to_regclass('public.product_field_definitions') IS NULL
           AND to_regclass('public.product_relations') IS NULL
           AND to_regclass('public.menus') IS NULL
           AND to_regclass('public.menu_items') IS NULL
           AND NOT EXISTS (
               SELECT 1 FROM public.seaql_migrations
               WHERE version = 'm20260722_000001_create_navigation_tables'
           )
           AND EXISTS (
               SELECT 1 FROM public.seaql_migrations
               WHERE version = '{binding}'
           );
    """)
    require(observed == "t", f"{profile}: expected the scoped journal and no tables for excluded owners")
    print(f"[{profile}] scoped journal bound; no tables for {', '.join(excluded)}", flush=True)


@contextlib.contextmanager
def smtp_readiness_fixture(work):
    """Loopback TLS handshake/NOOP only; this fixture cannot deliver mail."""
    key = work / "smtp-key.pem"
    certificate = work / "smtp-server.pem"
    ca = work / "smtp-ca.pem"
    ca_key = work / "smtp-ca-key.pem"
    csr = work / "smtp-server.csr"
    extensions = work / "smtp-server.ext"
    extensions.write_text("basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost\n"
                          "extendedKeyUsage=serverAuth\nkeyUsage=critical,digitalSignature\n"
                          "authorityKeyIdentifier=keyid:always\nsubjectKeyIdentifier=hash\n")

    def openssl(*args):
        subprocess.run(["openssl", *args], check=True, env=fixture_environment(),
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    openssl("req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            "-subj", "/CN=RusTok Disposable SMTP CA", "-addext", "basicConstraints=critical,CA:TRUE",
            "-addext", "keyUsage=critical,keyCertSign,cRLSign",
            "-addext", "subjectKeyIdentifier=hash", "-keyout", ca_key, "-out", ca)
    openssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost",
            "-keyout", key, "-out", csr)
    openssl("x509", "-req", "-days", "1", "-in", csr, "-CA", ca, "-CAkey", ca_key,
            "-set_serial", "2", "-extfile", extensions, "-out", certificate)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(certificate, key)
    enabled = threading.Event()
    enabled.set()

    class ProbeHandler(socketserver.StreamRequestHandler):
        def handle(self):
            self.request.settimeout(3)
            self.wfile.write(b"220 core-pilot.local SMTP\r\n")
            for _ in range(12):
                line = self.rfile.readline(1024)
                if not line:
                    return
                parts = line.split(maxsplit=1)
                if not parts:
                    return
                command = parts[0].upper()
                if not enabled.is_set():
                    self.wfile.write(b"421 fixture unavailable\r\n")
                    return
                if command in (b"EHLO", b"HELO", b"NOOP"):
                    self.wfile.write(b"250 core-pilot.local\r\n")
                elif command == b"QUIT":
                    self.wfile.write(b"221 closing\r\n")
                    return
                else:
                    self.wfile.write(b"502 probe-only fixture\r\n")

    class ProbeServer(socketserver.ThreadingTCPServer):
        daemon_threads = True

    with ProbeServer(("127.0.0.1", 0), ProbeHandler) as server:
        server.socket = tls.wrap_socket(server.socket, server_side=True)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_address[1], ca.read_text(), enabled
        finally:
            server.shutdown()
            thread.join(timeout=5)


def wait_exact_core_ok(base, process, snapshot, operator):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        public = exact_readiness(base, process, snapshot)
        if public["status"] == "ok":
            return public
        time.sleep(0.25)
    details = exact_readiness(base, process, snapshot, headers=operator)
    failed = sorted(f"{check['name']}={check['status']}" for check in
                    details.get("checks", []) + details.get("modules", [])
                    if check["status"] != "ok")
    raise RuntimeError(f"exact Core did not report ok ({', '.join(failed)})")


def configure_smtp_readiness(config, smtp_port, smtp_ca):
    # Exercise a real configured Email backend instead of changing the meaning
    # of a disabled or unreachable SMTP backend in readiness.
    cfg = config / "browser-smoke.yaml"
    value = cfg.read_text()
    email = "    email:\n      enabled: false\n      provider: none"
    require(value.count(email) == 1, "browser-smoke Email configuration changed")
    cfg.write_text(value.replace(email,
        "    email:\n      enabled: true\n      provider: smtp\n"
        "      from: readiness@pilot.example.invalid\n"
        "      reset_base_url: https://pilot.example.invalid/reset\n"
        "      smtp:\n        host: localhost\n"
        f"        port: {smtp_port}\n        ca_pem: {json.dumps(smtp_ca)}"))


def stock_install(profile, binary, work, db, env, pg_bin, lease_test, tls_fixture, *,
                  other_server=None, stock_cli=None, demo_mode=None):
    """Run only the signed stock CLI path, optionally verifying its explicit Content demo choice."""
    if stock_cli is None:
        stock_cli = os.environ["RUSTOK_STOCK_INSTALL_CLI_BINARY"]
    controller = os.environ["RUSTOK_PREPARED_CORE_TEST_CONTROLLER"]
    agent = os.environ["RUSTOK_NATIVE_FIRST_INSTALL_AGENT_BINARY"]
    names = ("RUSTOK_ENV", "RUSTOK_CONFIG_DIR", "RUSTOK_JWT_KEYRING_FILE",
             "JWT_ISSUER", "RUSTOK_MODULES_MANIFEST", *BACKUP_CONTROL_ENV)
    fixture = work / f"{profile}-stock-environment.json"
    fixture.write_text(json.dumps({name: env[name] for name in names}))
    fixture.chmod(0o600)
    test_env = fixture_environment()
    test_env.update(
        RUSTOK_STOCK_INSTALL_PROFILE=profile,
        RUSTOK_STOCK_INSTALL_CLI_BINARY=str(Path(stock_cli).resolve(strict=True)),
        RUSTOK_PREPARED_CORE_TEST_CONTROLLER=str(Path(controller).resolve(strict=True)),
        RUSTOK_PREPARED_CORE_TEST_ADMIN_URL=f"{db}/postgres",
        RUSTOK_PREPARED_CORE_TEST_PG_BIN=str(pg_bin),
        RUSTOK_INSTALLER_CONTROLLER_TEST_TLS_DIR=str(tls_fixture),
        RUSTOK_NATIVE_AGENT_TEST_TLS_DIR=str(tls_fixture),
        RUSTOK_NATIVE_FIRST_INSTALL_AGENT_BINARY=str(Path(agent).resolve(strict=True)),
        RUSTOK_NATIVE_STARTUP_PROBE_TEST_BINARY=str(binary),
        RUSTOK_NATIVE_SERVING_TEST_ENV_FILE=str(fixture),
    )
    if demo_mode is not None:
        require(profile == "content" and type(demo_mode) is bool,
                "demo comparison requires stock Content")
        test_env["RUSTOK_STOCK_INSTALL_DEMO_MODE"] = "on" if demo_mode else "off"
    if other_server is not None:
        test_env["RUSTOK_STOCK_INSTALL_OTHER_PROFILE_SERVER"] = str(other_server)
    try:
        result = run(lease_test, "prepared_core_submits_only_for_the_verified_postgres_target",
                     "--ignored", "--exact", "--nocapture", env=test_env, output=True)
    except subprocess.CalledProcessError as error:
        if error.stdout:
            print(error.stdout, file=sys.stderr, end="")
        raise
    require(
        "PASS: repeat stock apply refused before writes; existing Active rollout still serves" in result,
        "stock installer fixture did not report the expected installation and refusal evidence",
    )
    cache_evidence = f"PASS: {profile} stock installer populated an empty cache and the native agent materialized the exact Active image"
    require(cache_evidence in result.splitlines(), "stock installer fixture did not prove its own artifact cache handoff")
    print(cache_evidence, flush=True)
    receipt_evidence = f"PASS: {profile} deployment receipt matches the signed bundle and Active role"
    require(receipt_evidence in result, "stock installer fixture did not verify the deployment receipt")
    print(receipt_evidence, flush=True)
    if other_server is not None:
        evidence = f"PASS: {profile} rejected the other signed composition before target writes"
        require(evidence in result, "stock installer fixture did not exercise the other profile")
        print(evidence, flush=True)
    if profile == "content":
        prefix = "Content Standard journal: "
        journals = [line for line in result.splitlines() if line.startswith(prefix)]
        require(len(journals) == 1 and json.loads(journals[0][len(prefix):]),
                "stock installer fixture did not provide the Content migration journal")
        print(journals[0], flush=True)
    if demo_mode is not None:
        mode = "on" if demo_mode else "off"
        evidence = f"PASS: Content demo {mode} verified through anonymous public homepage, Blog and Forum"
        require(evidence in result.splitlines(), f"stock installer fixture did not verify Content demo {mode}")
        print(evidence, flush=True)
    print(f"PASS: {profile} stock install apply, Active, and administrator login", flush=True)


def run_stock_profile(profile, binary, work, pg_bin, pg_share, lease_test, tls_fixture, *,
                      other_server=None, stock_cli=None, demo_mode=None):
    work.mkdir(mode=0o700)
    jwt = work / "jwt.json"
    run(sys.executable, ROOT / "scripts/dev/provision-jwt-keyring.py", "--output", jwt)
    config = work / "config"
    env = pilot_environment(work, config, jwt, "Unused-Aa1!" + secrets.token_hex(16))
    env["RUSTOK_MODULES_MANIFEST"] = str(ROOT / STOCK_MANIFESTS[profile])
    with (smtp_readiness_fixture(work) as (smtp_port, smtp_ca, _),
          postgres(pg_bin, pg_share, work) as db,
          backup_control_fixture(pg_bin, pg_share, work, db, lease_test) as backup):
        env.update(backup)
        configure_smtp_readiness(config, smtp_port, smtp_ca)
        stock_install(profile, binary, work, db, env, pg_bin, lease_test, tls_fixture,
                      other_server=other_server, stock_cli=stock_cli, demo_mode=demo_mode)


def core_readiness(binary, work, db, config, jwt, pg_bin, smtp_port, smtp_ca, smtp_enabled,
                   lease_test, tls_fixture, backup, *, other_server=None):
    require(sys.platform == "linux", "exact process validation requires Linux /proc")
    password = "Pilot-Aa1!" + secrets.token_hex(16)
    env = pilot_environment(work, config, jwt, password)
    env.update(backup)
    env.update(DATABASE_URL=f"{db}/core", RUSTOK_MODULES_MANIFEST=str(ROOT / MANIFESTS["core"]))
    configure_smtp_readiness(config, smtp_port, smtp_ca)
    host_token = secrets.token_hex(32)
    observability_token = secrets.token_hex(32)
    env["RUSTOK_HOST_AUTHORITY_CREDENTIALS"] = json.dumps([{
        "actor_id": str(uuid4()), "authority": "read",
        "token_sha256": sha256(host_token.encode()).hexdigest(),
    }])
    env["RUSTOK_OBSERVABILITY_BEARER_TOKEN"] = observability_token
    operator = {"x-rustok-host-token": host_token,
                "x-rustok-observability-token": observability_token}

    def binary_digest(path):
        with path.open("rb") as stream:
            return file_digest(stream, "sha256").hexdigest()

    digest = binary_digest(binary)
    snapshot = work / "rustok-server"
    shutil.copyfile(binary, snapshot)
    snapshot.chmod(0o500)
    require(binary_digest(snapshot) == digest, "Core changed while taking a private copy")

    with host(snapshot, env, work, "core-readiness", exact=True, managed=True) as (base, process):
        check_scoped_schema(pg_bin, db, "core")
        public = wait_exact_core_ok(base, process, snapshot, operator)
        require(set(public) == {"status"}, "public readiness leaked diagnostic data")
        details = exact_readiness(base, process, snapshot, headers=operator)
        state = details["status"]
        checks = details.get("checks", []) + details.get("modules", [])
        observed = {check["name"]: check["status"] for check in checks}
        required = {"database", "database_schema", "event_transport", "outbox_pending_lag"}
        require(all(observed.get(name) == "ok" for name in required),
                "Core readiness did not confirm PostgreSQL, schema, Events and Outbox")
        degraded = sorted(name for name, status in observed.items() if status != "ok")
        print(f"[core] non-ok readiness checks: {', '.join(degraded) or 'none'}", flush=True)
        require(login(base, password), "Core login did not return an access token")
        # An unrelated listener must not count, even while Core is healthy.
        with socket.socket() as unrelated:
            unrelated.bind(("127.0.0.1", 0))
            unrelated.listen(1)
            other_base = f"http://127.0.0.1:{unrelated.getsockname()[1]}"
            try:
                owned_loopback_listener(process, snapshot, other_base)
            except RuntimeError as error:
                require(str(error) == "the test endpoint is not owned by the candidate",
                        "unrelated listener check failed for an unexpected reason")
            else:
                raise RuntimeError("an unrelated listener was accepted")
        verify_candidate(snapshot, env, work, db, pg_bin, base, password)
        process.stdin.close()
        require(process.wait(timeout=30) == 0,
                "managed Core did not exit cleanly after its parent closed stdin")
        print("[core] managed predecessor drained and exited before restart", flush=True)
    require(process.poll() is not None, "the first Core process was not reaped")
    print(f"[core] exact binary ready ({state}), login and foreign-listener rejection passed", flush=True)

    if lease_test:
        # The fixture's migrator must match the exact Core executable's journal,
        # not the wider inventory of a default-feature test build.
        journal = work / "core-migration-journal.json"
        journal.write_text(pilot_sql(
            pg_bin, db, "core",
            "SELECT json_agg(version ORDER BY version) FROM public.seaql_migrations",
        ))
        # The real owner test must install into a second clean target with
        # the installer schema ports, not reuse the warm-up Core's database.
        for database in ("managed_core", "managed_wrong"):
            create_pilot_db(pg_bin, db, database)
        fixture = work / "managed-environment.json"
        names = ("RUSTOK_ENV", "RUSTOK_CONFIG_DIR", "RUSTOK_JWT_KEYRING_FILE",
                 "JWT_ISSUER", "RUSTOK_MODULES_MANIFEST", *BACKUP_CONTROL_ENV)
        managed_env = {name: env[name] for name in names}
        managed_env["DATABASE_URL"] = f"{db}/managed_core"
        fixture.write_text(json.dumps(managed_env))
        fixture.chmod(0o600)
        test_env = fixture_environment()
        test_env.update(
            RUSTOK_CORE_PILOT_JOURNAL_FILE=str(journal),
            RUSTOK_NATIVE_AGENT_TEST_TLS_DIR=str(tls_fixture),
            RUSTOK_NATIVE_SERVING_TEST_ENV_FILE=str(fixture),
            RUSTOK_NATIVE_STARTUP_PROBE_TEST_BINARY=str(binary),
        )
        if local_agent := os.environ.get("RUSTOK_NATIVE_FIRST_INSTALL_AGENT_BINARY"):
            test_env["RUSTOK_NATIVE_FIRST_INSTALL_AGENT_BINARY"] = str(Path(local_agent).resolve(strict=True))
        run(lease_test, "postgres_owner_assignment_launches_real_managed_core",
            "--ignored", "--exact", env=test_env)
        check_scoped_schema(pg_bin, db, "core", database="managed_core")
        if os.environ.get("RUSTOK_STOCK_INSTALL_CLI_BINARY"):
            stock_install("core", binary, work, db, env, pg_bin, lease_test, tls_fixture,
                          other_server=other_server)

    # This is the already-initialized database, so restart must not require DDL.
    env["DATABASE_AUTO_MIGRATE"] = "false"
    with host(snapshot, env, work, "core-readiness-restart", exact=True) as (base, process):
        state = wait_exact_core_ok(base, process, snapshot, operator)["status"]
        print(f"[core] exact restart ready ({state}) without auto-migration", flush=True)
        stop_postgres(pg_bin, work)
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            exit_status = process.poll()
            if exit_status is not None:
                log = (work / "core-readiness-restart.log").read_text()
                require(exit_status > 0 and "JWT generation fence unavailable or inconsistent" in log,
                        "Core exited unexpectedly after database loss")
                outage = "fatal JWT generation fence failure"
                break
            try:
                exact_readiness(base, process, snapshot, 503)
            except (URLError, RuntimeError, TimeoutError):
                time.sleep(0.5)
            else:
                outage = "HTTP 503 from the exact process"
                break
        else:
            raise RuntimeError("Core did not fail closed after database loss")
    require(process.poll() is not None, "the restarted Core process was not reaped")
    print(f"[core] PostgreSQL loss rejected: {outage}", flush=True)

    start_postgres(pg_bin, work, urlsplit(db).port)
    with host(snapshot, env, work, "core-readiness-recovered", exact=True) as (base, process):
        state = wait_exact_core_ok(base, process, snapshot, operator)["status"]
        require(login(base, password), "recovered Core login did not return an access token")
        print(f"[core] exact new process ready ({state}) after PostgreSQL recovery", flush=True)
        smtp_enabled.clear()
        failed = exact_readiness(base, process, snapshot, headers=operator)
        email = next(check for check in failed["checks"] if check["name"] == "email_backend")
        require(failed["status"] == "degraded" and email["status"] == "degraded",
                "an unavailable configured SMTP backend was counted as ready")
        print("[core] failed real SMTP check stays degraded", flush=True)
    require(process.poll() is not None, "the recovered Core process was not reaped")
    require(binary_digest(snapshot) == digest, "the verified copy changed during the test")
    print(f"PASS: exact Core sha256:{digest}, restart, and fail-closed recovery")


def pilot_sql(pg_bin, db, database, statement):
    args, env = postgres_client(db)
    result = subprocess.run(
        [pg_bin / "psql", "-X", *args, "-d", database, "-At", "-v", "ON_ERROR_STOP=1"],
        input=statement, text=True, stdout=subprocess.PIPE, timeout=10,
        env=env, check=True,
    )
    return result.stdout.strip()


def verify_candidate(binary, env, work, db, pg_bin, predecessor, password):
    def sql(database, statement):
        return pilot_sql(pg_bin, db, database, statement)

    candidate = {**env, "DATABASE_AUTO_MIGRATE": "false", "RUSTOK_BINDING": "0.0.0.0"}
    rejected = subprocess.run(
        [binary, "native-candidate", str(free_port())], cwd=work,
        env={**candidate, "DATABASE_AUTO_MIGRATE": "true"},
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=10,
    )
    require(rejected.returncode != 0 and "auto-migrate to be disabled" in rejected.stdout,
            "candidate did not refuse automatic migrations")

    # digital_case is unused by --core-readiness-binary. Give this negative test
    # the database owner credentials so it could write if the candidate did DDL.
    empty = {**candidate, "DATABASE_URL": f"{db}/digital_case"}
    with host(binary, empty, work, "candidate-empty", candidate_status=503):
        require(sql("digital_case", "SELECT to_regclass('public.seaql_migrations') IS NULL;") == "t",
                "candidate created a migration journal in the blank database")

    secret = secrets.token_hex(24)
    sql("core", f"""
        CREATE ROLE candidate_reader LOGIN PASSWORD '{secret}';
        GRANT CONNECT ON DATABASE core TO candidate_reader;
        GRANT USAGE ON SCHEMA public TO candidate_reader;
        GRANT SELECT ON public.seaql_migrations, public.tenants, public.users TO candidate_reader;
    """)
    require(sql("core", """
        SELECT NOT has_table_privilege('candidate_reader', 'public.seaql_migrations', 'INSERT')
           AND NOT has_table_privilege('candidate_reader', 'public.users', 'UPDATE')
           AND NOT has_schema_privilege('candidate_reader', 'public', 'CREATE');
    """) == "t", "candidate role has write privileges")
    port = urlsplit(db).port
    candidate["DATABASE_URL"] = f"postgres://candidate_reader:{secret}@127.0.0.1:{port}/core"
    with host(binary, candidate, work, "candidate-readonly", candidate_status=200) as (base, process):
        for path in ("/health/ready", "/health/live", "/admin/", "/metrics"):
            http(base, path, status=404)
        for path in ("/api/auth/login", "/api/graphql", "/supplier/stock"):
            http(base, path, payload={}, status=404)
        candidate_preflight(base, process, binary)
        sql("core", "REVOKE SELECT ON public.seaql_migrations FROM candidate_reader;")
        candidate_preflight(base, process, binary, 503)
        sql("core", "GRANT SELECT ON public.seaql_migrations TO candidate_reader;")
        candidate_preflight(base, process, binary)
        sql("core", "INSERT INTO public.seaql_migrations (version, applied_at) "
                    "VALUES ('candidate-fixture-foreign-version', 1);")
        try:
            candidate_preflight(base, process, binary, 503)
        finally:
            sql("core", "DELETE FROM public.seaql_migrations "
                        "WHERE version = 'candidate-fixture-foreign-version';")
        candidate_preflight(base, process, binary)
        require(login(predecessor, password), "candidate affected the predecessor's serving path")
    require(process.returncode == 0, "candidate did not handle SIGTERM cleanly")
    print("[core] loopback candidate passed with SELECT-only access, no serving routes or migrations",
          flush=True)


def check_headless_index_snapshot(base, token):
    """Keep the native Index wire contract independent of embedded UI."""
    path = "/api/fn/index/bootstrap"
    snapshot = http(base, path, token=token, payload={}, headers={"Accept": "application/json"})
    require(isinstance(snapshot, dict), "headless Index bootstrap did not return JSON")
    require(snapshot.get("tenant", {}).get("slug") == TENANT, "Index snapshot returned another tenant")
    require(snapshot.get("module", {}).get("slug") == "index", "Index snapshot lost module identity")
    require(snapshot.get("storage", {}).get("backend") == "PostgreSQL",
            "Index snapshot lost the PostgreSQL storage contract")
    require(isinstance(snapshot.get("schemas"), list) and isinstance(snapshot.get("operations"), dict),
            "Index snapshot lost schemas or operations")
    # This check intentionally does not pin Leptos's error serialization or
    # exact status for denied requests. A neutral transport may improve it.
    request = Request(
        base + path,
        data=b"{}",
        headers={"x-tenant-slug": TENANT, "Content-Type": "application/json", "Accept": "application/json"},
    )
    try:
        with OPENER.open(request, timeout=8):
            raise RuntimeError("headless Index bootstrap allowed an anonymous request")
    except HTTPError as error:
        with error:
            require(400 <= error.code < 600 and error.code not in (404, 405),
                    f"headless Index did not enforce anonymous admission: HTTP {error.code}")
            require(b'"operations"' not in error.read(4096),
                    "denied Index request exposed the diagnostics snapshot")


def pilot(bins, work, db, config, jwt, pg_bin):
    password = "Pilot-Aa1!" + secrets.token_hex(16)
    env = pilot_environment(work, config, jwt, password)
    for name, filename in MANIFESTS.items():
        profile_env = env.copy()
        manifest = ROOT / filename
        modules = tomllib.loads(manifest.read_text())["modules"]
        expected = set(modules)
        required = {"modules", "auth", "rbac", "tenant", "cache", "channel", "email",
                    "index", "search", "outbox", "events", "iggy_connector", "translation", "backup"}
        selected = required if name == "core" else required | {
            "digital_key", "accounting", "flex", "media", "digiseller_connector",
        }
        require(expected == selected, f"{name}: unexpected pilot manifest membership")
        require({slug for slug, spec in modules.items() if spec.get("required")} == required,
                f"{name}: unexpected required membership")
        profile_env.update(DATABASE_URL=f"{db}/{name}", RUSTOK_MODULES_MANIFEST=str(manifest))
        if name == "digital_case":
            profile_env["RUSTOK_DIGITAL_KEY_KEYRING"] = json.dumps({
                "active": "pilot",
                "encryption": {"pilot": {"resolver": "env", "key": "PILOT_ENCRYPTION"}},
                "fingerprint": {"resolver": "env", "key": "PILOT_FINGERPRINT"},
            })
            profile_env.update(PILOT_ENCRYPTION=secrets.token_hex(32), PILOT_FINGERPRINT=secrets.token_hex(32))
        print(f"[{name}] migration, startup, login and registry", flush=True)
        with host(bins / name, profile_env, work, name) as (base, _process):
            check_scoped_schema(pg_bin, db, name)
            login_event_count = "SELECT count(*) FROM public.sys_events WHERE event_type = 'user.logged_in'"
            before = int(pilot_sql(pg_bin, db, name, login_event_count))
            token = login(base, password)
            after = int(pilot_sql(pg_bin, db, name, login_event_count))
            require(after == before + 1, f"{name}: login did not commit exactly one SQL Outbox event")
            print(f"[{name}] login committed one Outbox event without an Iggy broker", flush=True)
            registry(base, token, expected)
            check_headless_index_snapshot(base, token)
            print(f"[{name}] headless Index diagnostics preserved tenant and authentication", flush=True)
            http(base, "/supplier/stock", payload={}, status=404)
            if name == "digital_case":
                bridge = create_bridge(base, token)
                # Read the disposable host's own login token only to configure its fixture.
                segment = token.split(".")[1]
                tenant_id = json.loads(base64.urlsafe_b64decode(segment + "=" * (-len(segment) % 4)))["tenant_id"]
        if name == "digital_case":
            profile_env["RUSTOK_DIGITAL_KEY_STORES"] = json.dumps({
                bridge["app"]["clientId"]: {"store_id": "pilot", "pools": [POOL],
                                             "issue_on_delivery": False},
            })
        if name == "digital_case":
            supplier_secret = secrets.token_hex(24)
            profile_env.update(
                DIGISELLER_TENANT_ID=tenant_id, RUSTOK_CLIENT_ID=bridge["app"]["clientId"],
                RUSTOK_CLIENT_SECRET=bridge["clientSecret"], RUSTOK_STORE_ID="pilot",
                DIGISELLER_SELLER_ID="1", DIGISELLER_SELLER_API_KEY=secrets.token_hex(24),
                DIGISELLER_SUPPLIER_KEY=supplier_secret,
                DIGISELLER_PRODUCTS=json.dumps({"pilot": {"product_id": 1, "pool": POOL}}),
            )
        print(f"[{name}] restart and registry", flush=True)
        with host(bins / name, profile_env, work, f"{name}-restart") as (base, _process):
            token = login(base, password)
            registry(base, token, expected)
            if name == "core":
                http(base, "/supplier/stock", payload={}, status=404)
                continue

            def supplier_check():
                signed = sha256(f"pilot:1:{supplier_secret}".encode()).hexdigest()
                request = {"product_id": "pilot", "count": 1, "sign": signed}
                http(base, "/supplier/stock", payload={**request, "sign": "0" * 64}, status=403)
                reply = http(base, "/supplier/stock", payload=request)
                require(reply == {"product_id": "pilot", "count": 1},
                        "native DigiSeller stock did not use the bound Digital Keys pool")
                toggle_module(base, token, "digiseller_connector", False)
                http(base, "/supplier/stock", payload=request, status=404)
                toggle_module(base, token, "digiseller_connector", True)
                require(http(base, "/supplier/stock", payload=request) == reply,
                        "native supplier did not recover after re-enabling it")

            print(f"[{name}] import, issue and replay Accounting posting", flush=True)
            exercise_keys(base, token, bridge, supplier_check)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pg-bin", type=Path, default=None)
    parser.add_argument("--pg-share", type=Path, help="PostgreSQL share directory for relocated binaries")
    binaries = parser.add_mutually_exclusive_group()
    binaries.add_argument("--dependency-audit", metavar="TARGET",
                          help="report both Cargo graphs as JSON without building either server")
    binaries.add_argument("--build-only", type=Path,
                          help="link both native profiles to a new directory; do not start PostgreSQL")
    binaries.add_argument("--binaries", type=Path, help="reuse previously built 'core' and 'digital_case' binaries")
    binaries.add_argument("--save-binaries", type=Path, help="save built binaries to a new directory for a repeat run")
    binaries.add_argument("--core-readiness-binary", type=Path,
                          help="verify an existing Core binary, isolated candidate and PostgreSQL failure")
    binaries.add_argument("--core-install-binary", type=Path,
                          help="verify only stock Core installation with a built server")
    binaries.add_argument("--digital-case-install-binary", type=Path,
                          help="verify only stock Digital Case installation with a built server")
    binaries.add_argument("--content-install-binary", type=Path,
                          help="verify Content stock installation and its scoped migration journal")
    binaries.add_argument("--stock-install-pair", type=Path, nargs=3,
                          metavar=("SERVER_DIR", "CORE_CLI", "DIGITAL_CASE_CLI"),
                          help="verify both stock installs and both crossed receipts on separate databases")
    parser.add_argument("--managed-lease-test", type=Path,
                        help="run a compiled native-agent lease test after the Core fixture is drained")
    parser.add_argument("--native-tls-fixture", type=Path,
                        help="disposable certificate fixture for --managed-lease-test")
    parser.add_argument("--other-profile-server", type=Path,
                        help="also require rejection of a signed receipt for this other server build")
    parser.add_argument("--content-demo", action="store_true",
                        help="with --content-install-binary, compare two independently signed Content installs with the same modules and demo off/on")
    args = parser.parse_args()
    if args.content_demo and not args.content_install_binary:
        parser.error("--content-demo requires --content-install-binary")
    single_stock = {
        "core": args.core_install_binary,
        "digital_case": args.digital_case_install_binary,
        "content": args.content_install_binary,
    }
    profile, stock_install_binary = next(((name, path) for name, path in single_stock.items() if path),
                                         (None, None))
    stock_server = stock_install_binary or args.core_readiness_binary
    pair = args.stock_install_pair
    if args.managed_lease_test or args.native_tls_fixture or stock_install_binary or args.core_readiness_binary or pair:
        if not ((stock_server or pair) and args.managed_lease_test and args.native_tls_fixture):
            parser.error("managed install verification requires a server, test binary and TLS fixture")
    other_server = None
    if args.other_profile_server is not None:
        if pair:
            parser.error("--stock-install-pair already supplies both profile servers")
        if not (stock_server and args.managed_lease_test and args.native_tls_fixture):
            parser.error("--other-profile-server requires a stock install mode, test binary and TLS fixture")
        if not stock_server.is_file() or not args.other_profile_server.is_file():
            parser.error("both server builds must be existing regular files")
        if stock_server.samefile(args.other_profile_server):
            parser.error("--other-profile-server must not point to the primary server build")
        other_server = args.other_profile_server.resolve(strict=True)
    stock_runs = []
    if pair:
        directory, core_cli, digital_cli = pair
        core = directory / binary_name("core")
        digital = directory / binary_name("digital_case")
        for binary in (core, digital, core_cli, digital_cli):
            if not binary.is_file():
                parser.error(f"stock install pair requires an existing binary: {binary}")
        if core.samefile(digital) or core_cli.samefile(digital_cli):
            parser.error("stock install pair requires distinct server and CLI files for each profile")
        stock_runs = [
            ("core", core.resolve(), digital.resolve(), core_cli.resolve()),
            ("digital_case", digital.resolve(), core.resolve(), digital_cli.resolve()),
        ]
    elif stock_install_binary:
        if not stock_install_binary.is_file():
            parser.error("stock install requires an existing server binary")
        stock_runs = [(profile, stock_install_binary.resolve(), other_server, None)]
    if stock_runs or other_server is not None:
        needed = ["RUSTOK_PREPARED_CORE_TEST_CONTROLLER", "RUSTOK_NATIVE_FIRST_INSTALL_AGENT_BINARY"]
        if not pair:
            needed.append("RUSTOK_STOCK_INSTALL_CLI_BINARY")
        if not all(os.environ.get(key) for key in needed):
            parser.error("stock install verification requires the built CLI, controller and agent")
    if args.dependency_audit:
        if args.pg_bin or args.pg_share:
            parser.error("PostgreSQL options do not apply to --dependency-audit")
        sys.exit(dependency_audit(args.dependency_audit))
    if args.build_only:
        if args.pg_bin or args.pg_share:
            parser.error("PostgreSQL options do not apply to --build-only")
        destination = args.build_only.resolve()
        destination.mkdir(mode=0o700)
        build_servers(destination)
        print("PASS: linked both native profiles; PostgreSQL and installer were not run")
        return

    require(sys.platform == "linux", "the PostgreSQL pilot requires Linux; use --build-only for Windows")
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
        if stock_runs:
            lease_test = args.managed_lease_test.resolve(strict=True)
            tls_fixture = args.native_tls_fixture.resolve(strict=True)
            for profile, binary, opposite, cli in stock_runs:
                if args.content_demo:
                    for demo_mode in (False, True):
                        suffix = "demo-on" if demo_mode else "demo-off"
                        run_stock_profile(profile, binary, work / suffix, pg_bin, args.pg_share,
                                          lease_test, tls_fixture, other_server=opposite, stock_cli=cli,
                                          demo_mode=demo_mode)
                    print("PASS: independent Content installations with demo off and on", flush=True)
                else:
                    run_stock_profile(profile, binary, work / profile, pg_bin, args.pg_share,
                                      lease_test, tls_fixture, other_server=opposite, stock_cli=cli)
            if pair:
                print("PASS: both stock installs and crossed receipts on separate PostgreSQL targets", flush=True)
            return
        jwt = work / "jwt.json"
        run(sys.executable, ROOT / "scripts/dev/provision-jwt-keyring.py", "--output", jwt)
        if args.core_readiness_binary:
            binary = args.core_readiness_binary.resolve(strict=True)
            require(binary.is_file(), "Core binary must be a regular file")
            lease_test = args.managed_lease_test.resolve(strict=True)
            tls_fixture = args.native_tls_fixture.resolve(strict=True)
            with (smtp_readiness_fixture(work) as (smtp_port, smtp_ca, smtp_enabled),
                  postgres(pg_bin, args.pg_share, work) as db,
                  backup_control_fixture(pg_bin, args.pg_share, work, db, lease_test) as backup):
                core_readiness(binary, work, db, work / "config", jwt, pg_bin, smtp_port,
                               smtp_ca, smtp_enabled, lease_test, tls_fixture, backup,
                               other_server=other_server)
            return
        bins = (args.binaries or args.save_binaries or work).resolve()
        if args.save_binaries:
            bins.mkdir(mode=0o700)
        if not args.binaries:
            build_servers(bins)
        for name in MANIFESTS:
            require((bins / name).is_file(), f"missing server binary: {name}")
        with postgres(pg_bin, args.pg_share, work) as db:
            pilot(bins, work, db, work / "config", jwt, pg_bin)
    print("PASS: Core (14), Digital Case (19), restart, Accounting, Flex and DigiSeller toggles and exactly-one posting")


if __name__ == "__main__":
    main()
