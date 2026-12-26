#!/usr/bin/env python3
"""Exercise mounted client routes of a freshly generated, built module.

The workspace and server binary are prepared by the scaffold/reduced-build
procedure in xtask/README.md. This launcher owns its database, keyring and
processes; it never uses an ambient DATABASE_URL or an existing server.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import tomllib
from urllib.request import ProxyHandler, build_opener
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
SLUG = "scaffold_matrix_localized"
OWNER = "rustok-scaffold-matrix-localized"
FIXTURES = ROOT / "xtask/src/scaffold/matrix"


def run(*args, cwd=None, env=None, capture=False):
    return subprocess.run(
        [str(arg) for arg in args], cwd=cwd, env=env, check=True, text=True,
        stdout=subprocess.PIPE if capture else None,
    ).stdout


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


PLAYWRIGHT_PACKAGES = ("@playwright/test", "playwright", "playwright-core")
EMBEDDED_ADMIN_PROFILES = ("embedded-admin", "hydrated-admin", "hydrated-fba-admin")
FBA_BROWSER_PROFILES = ("standalone-form", "next-fba-admin", "hydrated-fba-admin")
BROWSER_ONLY_PROFILES = ("standalone-form", "hydrated-fba-admin")


def install_standalone_playwright(app, dependencies):
    """Copy only the lockfile's three mandatory browser-runner packages."""
    lock = json.loads((app / "package-lock.json").read_text())["packages"]
    modules = app / "node_modules"
    if modules.is_symlink():
        raise ValueError("Browser fixture node_modules must be disposable")
    sources = []
    for name in PLAYWRIGHT_PACKAGES:
        entry = lock[f"node_modules/{name}"]
        source = dependencies / name
        actual = json.loads((source / "package.json").read_text())
        if actual["name"] != name or actual["version"] != entry["version"] or not entry.get("integrity"):
            raise ValueError(f"Browser runner {name} does not match lockfile")
        sources.append((name, source))
    for name, source in sources:
        destination = modules / name
        if destination.exists():
            installed = json.loads((destination / "package.json").read_text())
            if installed["version"] != lock[f"node_modules/{name}"]["version"]:
                raise ValueError(f"Browser fixture contains an unrelated {name}")
        else:
            shutil.copytree(source, destination)
    return modules


def install_fixture(app, dependencies, profile):
    modules = app / "node_modules"
    if profile in BROWSER_ONLY_PROFILES:
        install_standalone_playwright(app, dependencies)
    elif not modules.exists():
        run("node", "-e",
            "require('node:fs').cpSync(process.argv[1], 'node_modules', "
            "{recursive:true, verbatimSymlinks:true})", dependencies, cwd=app)
    if modules.is_symlink() or not (modules / "@playwright/test/cli.js").is_file():
        raise ValueError("Install the lockfile's Next dependencies inside the disposable app")
    tests = app / "tests/scaffold-matrix"
    tests.mkdir(parents=True, exist_ok=True)
    embedded = profile in EMBEDDED_ADMIN_PROFILES
    fixture = profile.replace("-", "_")
    config = f"playwright.scaffold-{profile}.config.ts" if embedded else "playwright.scaffold-live.config.ts"
    spec = f"live-{profile}.spec.ts" if embedded else "live.spec.ts"
    for source, destination in (
        (f"live_{fixture}.spec.ts.in", tests / spec),
        (f"live_{fixture}.config.ts.in", app / config),
    ):
        data = (FIXTURES / source).read_bytes()
        if destination.exists() and destination.read_bytes() != data:
            raise ValueError(f"Refusing to overwrite an unrelated fixture: {destination}")
        destination.write_bytes(data)
    return config


def tail(path):
    if path.exists():
        print("\n".join(path.read_text(errors="replace").splitlines()[-80:]), file=sys.stderr)


def wait_ready(server, base, path="/health/ready"):
    opener = build_opener(ProxyHandler({}))
    deadline = time.monotonic() + 180
    while time.monotonic() < deadline:
        if server.poll() is not None:
            raise RuntimeError("The newly built host exited before readiness")
        try:
            with opener.open(base + path, timeout=2) as response:
                if response.status == 200:
                    return
        except OSError:
            pass
        time.sleep(0.5)
    raise RuntimeError("Host readiness timed out")


def wait_projections(pg, env, pg_port):
    # The browser proves live reads after withdrawal; additionally wait for
    # both localized Index deletion receipts and removal of Search documents.
    statement = """
        SELECT (SELECT count(*) FROM index_inbox
                WHERE module_name = 'rustok-scaffold-matrix-localized'
                  AND state = 'applied' AND mutation_kind = 'delete'
                  AND locale_key IN ('en', 'ru')),
               (SELECT count(*) FROM index_entities
                WHERE module_name = 'rustok-scaffold-matrix-localized'
                  AND is_deleted AND locale_key IN ('en', 'ru')),
               (SELECT count(*) FROM search_documents
                WHERE source_module = 'scaffold_matrix_localized')
    """
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        result = run(pg / "psql", "-XAt", "-h", "127.0.0.1", "-p", pg_port,
                     "-U", "scaffold", "-d", "scaffold_live", "-c", statement,
                     env=env, capture=True).strip()
        deletes, tombstones, documents = map(int, result.split("|"))
        if deletes >= 2 and tombstones == 2 and documents == 0:
            print(f"PASS: {deletes} applied localized Index deletes, two tombstones; no remaining Search documents")
            return
        time.sleep(0.5)
    raise RuntimeError("Index/Search withdrawal did not settle: " + result)


def verify_hydrated_fba_effects(pg, env, pg_port):
    # Query only this disposable generated owner. Core/bootstrap and
    # Modules toggles can legitimately create other receipts/outbox rows.
    statement = """
        SELECT json_build_object(
          'receipts', (SELECT count(*) FROM owner_operation_receipts
                        WHERE owner_slug = 'scaffold_matrix_localized'),
          'completed', (SELECT count(*) FROM owner_operation_receipts
                        WHERE owner_slug = 'scaffold_matrix_localized'
                          AND status = 'completed' AND response_json IS NOT NULL),
          'operations', (SELECT json_agg(operation ORDER BY operation)
                        FROM owner_operation_receipts
                        WHERE owner_slug = 'scaffold_matrix_localized'),
          'keys', (SELECT count(DISTINCT idempotency_key) FROM owner_operation_receipts
                        WHERE owner_slug = 'scaffold_matrix_localized'),
          'facts', (SELECT json_agg((payload->'event'->'event'->>'source_version')::bigint
                         ORDER BY (payload->'event'->'event'->>'source_version')::bigint)
                        FROM sys_events
                        WHERE event_type = 'index.localized_record.refresh_requested'
                          AND payload->'event'->'event'->>'module_slug' = 'scaffold_matrix_localized'),
          'subjects', (SELECT count(DISTINCT payload->'event'->'event'->>'record_id')
                        FROM sys_events
                        WHERE event_type = 'index.localized_record.refresh_requested'
                          AND payload->'event'->'event'->>'module_slug' = 'scaffold_matrix_localized')
        )
    """
    observed = json.loads(run(pg / "psql", "-XAt", "-v", "ON_ERROR_STOP=1",
                             "-h", "127.0.0.1", "-p", pg_port, "-U", "scaffold",
                             "-d", "postgres", "-c", statement, env=env, capture=True))
    expected = {"receipts": 4, "completed": 4, "keys": 4,
                "operations": ["create", "save_title", "set_publication", "set_publication"],
                "facts": [3, 4], "subjects": 1}
    if observed != expected:
        raise RuntimeError("Hydrated FBA durable effects mismatch: " + json.dumps(observed))
    print("PASS: four completed owner receipts and two localized refresh facts at revisions 3 and 4")


def validate_composition(workspace, manifest, profile, leptos_admin):
    composition = tomllib.loads(manifest.read_text())
    selected = composition["modules"]
    extra = {SLUG, "content"} if profile in EMBEDDED_ADMIN_PROFILES else {SLUG}
    if {slug for slug, spec in selected.items() if not spec.get("required")} != extra:
        raise ValueError("The test composition must select Core and the profile-specific owners")
    if profile in EMBEDDED_ADMIN_PROFILES and not composition["build"]["server"]["embed_admin"]:
        raise ValueError("Embedded Admin verification requires the selected server mount")
    fba_browser = profile in FBA_BROWSER_PROFILES
    if fba_browser:
        build = composition["build"]["server"]
        if build.get("embed_storefront") or bool(build.get("embed_admin")) != (profile == "hydrated-fba-admin"):
            raise ValueError("FBA browser verification requires exactly the selected Admin mount and no embedded storefront")
        if (profile == "standalone-form") != (leptos_admin is not None):
            raise ValueError("Select only the requested real Admin host")
        owner = workspace / "crates/modules" / OWNER
        form = owner / "admin/src/transport/form.rs"
        if not (owner / "ports/Cargo.toml").is_file() or not form.is_file() or "idempotency_key: Uuid" not in form.read_text():
            raise ValueError("FBA browser verification needs a freshly generated wired FBA admin owner")


def verify(workspace, binary, pg, dependencies, manifest, chromium, log_dir, profile="storefront", leptos_admin=None, replica=False, release_assets=False):
    if (replica or release_assets) and profile != "hydrated-admin":
        raise ValueError("Replica/release verification requires the hydrated Admin profile")
    if workspace == ROOT or not (workspace / "crates/modules" / OWNER / "rustok-module.toml").is_file():
        raise ValueError("Use a disposable workspace with the freshly scaffolded module")
    validate_composition(workspace, manifest, profile, leptos_admin)
    fba_browser = profile in FBA_BROWSER_PROFILES
    if profile == "hydrated-fba-admin" and not (pg / "psql").is_file():
        raise ValueError("Hydrated FBA browser verification requires psql for durable effect inspection")
    app = workspace / ("apps/next-frontend" if profile == "storefront" else "apps/next-admin")
    browser_config = install_fixture(app, dependencies, profile)
    log_dir.mkdir(parents=True, exist_ok=True)
    server_log = log_dir / "server.log"
    # Private material and the database live outside the source snapshot.
    with tempfile.TemporaryDirectory(prefix="rustok-scaffold-live-") as directory:
        work = Path(directory)
        pg_env = {key: os.environ[key] for key in ("HOME", "PATH", "LANG", "LD_LIBRARY_PATH") if key in os.environ}
        pg_port, backend_port = port(), port()
        while backend_port == pg_port:
            backend_port = port()
        base = f"http://127.0.0.1:{backend_port}"
        db_password = secrets.token_hex(24)
        # initdb itself creates a fresh postgres database in this private
        # cluster. FBA browser cases do not need createdb;
        # the hydrated case separately inspects durable effects with psql.
        db_name = "postgres" if fba_browser else "scaffold_live"
        db_url = f"postgresql://scaffold:{db_password}@127.0.0.1:{pg_port}/{db_name}"
        password_file = work / "pg-password"
        password_file.write_text(db_password + "\n")
        password_file.chmod(0o600)
        try:
            run(pg / "initdb", "-D", work / "pgdata", "--username=scaffold",
                "--auth-host=scram-sha-256", "--auth-local=trust",
                f"--pwfile={password_file}", "--no-locale", "-E", "UTF8", env=pg_env)
        finally:
            password_file.unlink(missing_ok=True)
        started = False
        server = None
        admin = None
        replica_server = None
        try:
            # The FBA browser cases use only authenticated TCP.
            # It also runs in sandboxes where Unix socket creation is denied.
            socket_option = "-c unix_socket_directories=''" if fba_browser else f"-k {work}"
            run(pg / "pg_ctl", "-D", work / "pgdata", "-l", log_dir / "postgres.log",
                "-o", f"-h 127.0.0.1 {socket_option} -p {pg_port}", "-w", "start", env=pg_env)
            started = True
            sql_env = {**pg_env, "PGPASSWORD": db_password}
            if not fba_browser:
                run(pg / "createdb", "-h", "127.0.0.1", "-p", pg_port, "-U", "scaffold",
                    "-w", db_name, env=sql_env)
            config = work / "config"
            config.mkdir()
            jwt = work / "jwt.json"
            run(sys.executable, workspace / "scripts/dev/provision-jwt-keyring.py", "--output", jwt)
            source = (workspace / "apps/server/config/browser-smoke.yaml").read_text()
            replacements = {
                "auto_migrate: false": "auto_migrate: true",
                "    search:\n      enabled: false\n      driver: memory": "    search:\n      enabled: true\n      driver: postgres",
                "search_indexing: false": "search_indexing: true",
            }
            if fba_browser:
                replacements = {"auto_migrate: false": "auto_migrate: true"}
            for previous, current in replacements.items():
                if source.count(previous) != 1:
                    raise ValueError("The canonical browser-smoke config changed: " + previous)
                source = source.replace(previous, current)
            (config / "browser-smoke.yaml").write_text(source)
            tenant = "scaffold-live-" + secrets.token_hex(4)
            email = profile + "@example.invalid"
            password = "Fixture-Aa1!" + secrets.token_hex(18)
            host_env = {**pg_env,
                "RUSTOK_ENV": "browser-smoke", "RUSTOK_CONFIG_DIR": str(config),
                "RUSTOK_JWT_KEYRING_FILE": str(jwt), "JWT_ISSUER": "https://scaffold.example.invalid",
                "RUSTOK_BINDING": "127.0.0.1", "RUSTOK_PORT": str(backend_port),
                "DATABASE_URL": db_url, "DATABASE_AUTO_MIGRATE": "true",
                "RUSTOK_MODULES_MANIFEST": str(manifest), "RUSTOK_ARTIFACT_NODE_ID": str(uuid4()),
                "SUPERADMIN_EMAIL": email, "SUPERADMIN_PASSWORD": password,
                "SUPERADMIN_TENANT_SLUG": tenant, "SUPERADMIN_TENANT_NAME": "Scaffold fixture",
            }
            if fba_browser:
                host_env["SCAFFOLD_MATRIX_LOCALIZED_INDEX_PROVIDER"] = "embedded"
            if profile in ("hydrated-admin", "hydrated-fba-admin"):
                # Native Auth BFF calls the selected real backend, not an ambient instance.
                host_env["RUSTOK_API_URL"] = base
                host_env["RUSTOK_GRAPHQL_URL"] = base + "/api/graphql"
            with server_log.open("w") as log:
                server = subprocess.Popen([binary], cwd=work, env=host_env, stdout=log, stderr=subprocess.STDOUT)
                wait_ready(server, base)
                browser_env = {**pg_env,
                    "RUSTOK_SCAFFOLD_LIVE_BACKEND_URL": base,
                    "RUSTOK_SCAFFOLD_LIVE_TENANT": tenant,
                    "RUSTOK_SCAFFOLD_LIVE_EMAIL": email,
                    "RUSTOK_SCAFFOLD_LIVE_PASSWORD": password,
                }
                if release_assets:
                    browser_env["RUSTOK_SCAFFOLD_EXPECT_RELEASE_ASSETS"] = "true"
                if replica:
                    replica_port = port()
                    while replica_port in (backend_port, pg_port):
                        replica_port = port()
                    replica_base = f"http://127.0.0.1:{replica_port}"
                    # The second process uses the same persisted composition,
                    # keyring and database, but its own HTTP listener and node ID.
                    # It neither migrates nor reseeds the shared fixture.
                    replica_env = {
                        key: value for key, value in host_env.items()
                        if not key.startswith("SUPERADMIN_")
                    }
                    replica_env.update(
                        RUSTOK_PORT=str(replica_port),
                        DATABASE_AUTO_MIGRATE="false",
                        RUSTOK_ARTIFACT_NODE_ID=str(uuid4()),
                        RUSTOK_API_URL=replica_base,
                        RUSTOK_GRAPHQL_URL=replica_base + "/api/graphql",
                    )
                    with (log_dir / "replica.log").open("w") as replica_log:
                        replica_server = subprocess.Popen(
                            [binary], cwd=work, env=replica_env,
                            stdout=replica_log, stderr=subprocess.STDOUT)
                    wait_ready(replica_server, replica_base)
                    browser_env["RUSTOK_SCAFFOLD_LIVE_REPLICA_URL"] = replica_base
                if leptos_admin:
                    admin_port = port()
                    admin_env = {**pg_env, "RUSTOK_API_URL": base, "RUSTOK_GRAPHQL_URL": base + "/api/graphql",
                                 "LEPTOS_SITE_ADDR": f"127.0.0.1:{admin_port}", "LEPTOS_OUTPUT_NAME": "rustok-admin",
                                 "RUSTOK_ENV": "browser-smoke"}
                    with (log_dir / "leptos-admin.log").open("w") as admin_log:
                        admin = subprocess.Popen([leptos_admin], cwd=work, env=admin_env, stdout=admin_log, stderr=subprocess.STDOUT)
                    admin_origin = f"http://127.0.0.1:{admin_port}"
                    wait_ready(admin, admin_origin, "/health")
                    browser_env["RUSTOK_SCAFFOLD_LIVE_LEPTOS_ADMIN_URL"] = admin_origin
                if chromium:
                    browser_env["PLAYWRIGHT_CHROMIUM_EXECUTABLE"] = str(chromium)
                run("node", app / "node_modules/@playwright/test/cli.js", "test",
                    f"--config={browser_config}", cwd=app, env=browser_env)
                if profile == "storefront":
                    wait_projections(pg, sql_env, pg_port)
                elif profile == "hydrated-fba-admin":
                    verify_hydrated_fba_effects(pg, sql_env, pg_port)
        except Exception:
            tail(server_log)
            if replica:
                tail(log_dir / "replica.log")
            if leptos_admin:
                tail(log_dir / "leptos-admin.log")
            raise
        finally:
            for process in (admin, replica_server, server):
                if process is not None and process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=30)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
            if started or (work / "pgdata/postmaster.pid").exists():
                run(pg / "pg_ctl", "-D", work / "pgdata", "-m", "fast", "-w", "stop", env=pg_env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace", type=Path, required=True)
    parser.add_argument("--server", type=Path, required=True)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--pg-bin", type=Path, required=True)
    parser.add_argument("--next-dependencies", type=Path, required=True,
                        help="Installed Next dependencies, or only the lock-matched Playwright closure for standalone-form / hydrated-fba-admin")
    parser.add_argument("--chromium", type=Path)
    parser.add_argument("--log-dir", type=Path, required=True)
    parser.add_argument("--profile", choices=("storefront", "admin", "embedded-admin", "hydrated-admin", "standalone-form", "next-fba-admin", "hydrated-fba-admin"), default="storefront")
    parser.add_argument("--leptos-admin", type=Path, help="Standalone native SSR Admin binary for the selected module")
    parser.add_argument("--release-assets", action="store_true", help="Require fingerprinted release client assets and cache semantics on the isolated test host (not production deployment)")
    parser.add_argument("--replica", action="store_true", help="Run a second hydrated Admin host on the same PostgreSQL database")
    parser.add_argument("--next-admin-only", action="store_true", help="Run the narrower Next Admin live profile")
    args = parser.parse_args()
    if (args.replica or args.release_assets) and args.profile != "hydrated-admin":
        parser.error("--replica and --release-assets require --profile hydrated-admin")
    if args.profile == "standalone-form":
        if not args.leptos_admin or args.next_admin_only:
            parser.error("Standalone form profile requires --leptos-admin and no Next-only option")
    elif args.profile == "admin":
        if bool(args.leptos_admin) == args.next_admin_only:
            parser.error("Admin profile requires exactly one of --leptos-admin or --next-admin-only")
    elif args.leptos_admin or args.next_admin_only:
        parser.error("Admin options require --profile admin")
    verify(args.workspace.resolve(strict=True), args.server.resolve(strict=True),
           args.pg_bin.resolve(strict=True), args.next_dependencies.resolve(strict=True),
           args.manifest.resolve(strict=True), args.chromium, args.log_dir.resolve(), args.profile,
           args.leptos_admin.resolve(strict=True) if args.leptos_admin else None, args.replica, args.release_assets)


if __name__ == "__main__":
    main()
