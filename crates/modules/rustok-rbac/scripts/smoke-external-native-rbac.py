#!/usr/bin/env python3
"""Run the native RBAC contract against a disposable ordinary RusToK server."""
import argparse
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import subprocess
import tempfile
import time
import tomllib
from urllib.error import HTTPError, URLError
from urllib.request import ProxyHandler, Request, build_opener
import uuid

REPO = Path(__file__).resolve().parents[4]
FIXTURE = REPO / "crates/modules/rustok-rbac/tests/fixtures/external_native_rbac/module.rs"
SLUG = "external_classifieds"
PACKAGE = "external-classifieds-native"
MATERIALIZATION = ".rustok/static-sources/000"
COMPOSITION = ".rbac-smoke-modules.toml"
EMAIL = "rbac-admin@example.test"
QUERY = "{ rbacFixtureApprovalAllowed }"
MUTATION = """
mutation NativeGrant($input: SetNativeRolePermissionInput!) {
  setNativeRolePermission(input: $input) { changed replayed }
}
"""
HTTP = build_opener(ProxyHandler({}))


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def command(*args, env=None, cwd=None, stdin=None):
    return subprocess.run(
        args, input=stdin, env=env, cwd=cwd, check=True, capture_output=True, timeout=120
    ).stdout


def insert_once(path, before, content):
    text = path.read_text()
    require(text.count(before) == 1, f"unexpected fixture insertion point in {path.name}")
    path.write_text(text.replace(before, before + content, 1))


def prepare(checkout):
    require(not checkout.exists(), "prepare needs a new path for its detached worktree")
    command("git", "worktree", "add", "--detach", checkout, "HEAD", cwd=REPO)
    source = checkout / MATERIALIZATION
    (source / "src").mkdir(parents=True)
    shutil.copyfile(FIXTURE, source / "src/lib.rs")
    (source / "Cargo.toml").write_text(f'''[package]
name = "{PACKAGE}"
version = "0.1.0"
edition = "2024"
publish = false

[dependencies]
async-graphql.workspace = true
rustok-core = {{ path = "../../../crates/libs/rustok-core" }}
rustok-api = {{ path = "../../../crates/libs/rustok-api", features = ["server"] }}
rustok-rbac-ports = {{ path = "../../../crates/modules/rustok-rbac/ports", features = ["embedded"] }}
sea-orm-migration.workspace = true
''')
    (source / "rustok-module.toml").write_text(f'''[module]
slug = "{SLUG}"
name = "Independent native RBAC fixture"
version = "0.1.0"
description = "Disposable external native RBAC contract fixture"
ownership = "third_party"
trust_level = "private"
ui_classification = "capability_only"

[crate]
entry_type = "NativeClassifieds"

[provides.graphql]
query = "NativeRbacHttpQuery"
''')
    # Mirror one static native promotion only in the disposable checkout.
    # The ordinary build script still generates the fixture's GraphQL wiring
    # from the manifest; this test does not exercise the promotion worker.
    server = checkout / "apps/server/Cargo.toml"
    insert_once(server, "[features]\n", f'mod-{SLUG} = ["dep:{PACKAGE}"]\n')
    insert_once(server, "[dependencies]\n",
                f'{PACKAGE} = {{ path = "../../{MATERIALIZATION}", optional = true }}\n')
    distribution = checkout / "crates/modules/rustok-distribution"
    insert_once(distribution / "Cargo.toml", "[dependencies]\n",
                f'rustok_static_promotion_000 = {{ package = "{PACKAGE}", path = "../../../{MATERIALIZATION}" }}\n')
    (distribution / "src/generated_promotions.rs").write_text('''// Disposable native RBAC fixture.
use rustok_core::ModuleRegistry;

pub(crate) fn register_promoted_modules(registry: ModuleRegistry) -> ModuleRegistry {
    registry.register(rustok_static_promotion_000::NativeClassifieds)
}
''')
    manifest = (checkout / "modules.toml").read_text()
    required = {key for key, value in tomllib.loads(manifest)["modules"].items() if value.get("required")}
    header, entries = manifest.split("[modules]\n", 1)
    header = re.sub(r"(embed_admin|embed_storefront)\s*=\s*true", r"\1 = false", header)
    selected = [line for line in entries.splitlines() if line.partition(" = ")[0] in required]
    require(len(selected) == len(required), "expected one manifest row per required module")
    selected.append(f'{SLUG} = {{ crate = "{PACKAGE}", source = "path", path = "{MATERIALIZATION}" }}')
    (checkout / COMPOSITION).write_text(
        header + "[modules]\n" + "\n".join(selected) + f'\n\n[settings]\ndefault_enabled = ["{SLUG}"]\n'
    )
    print(f"Prepared native RBAC fixture in {checkout}")


def send(url, path, payload, tenant, token=None):
    headers = {"Content-Type": "application/json", "X-Tenant-ID": tenant}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    request = Request(url + path, headers=headers, data=json.dumps(payload).encode())
    try:
        with HTTP.open(request, timeout=15) as response:
            return response.status, json.load(response)
    except HTTPError as error:
        try:
            return error.code, json.load(error)
        except (ValueError, UnicodeError):
            return error.code, {}


def exercise(psql, database, url, password, env):
    def sql(statement):
        return command(psql, database, "-XqAt", "-v", "ON_ERROR_STOP=1", "-c", statement, env=env).decode().strip()

    tenant = str(uuid.UUID(sql("SELECT id FROM tenants WHERE slug = 'rbac-smoke'")))
    roles = sql(f"""
        SELECT r.id::text FROM users u
        JOIN user_roles ur ON ur.user_id = u.id
        JOIN roles r ON r.id = ur.role_id AND r.tenant_id = u.tenant_id
        WHERE u.tenant_id = '{tenant}' AND u.email = '{EMAIL}' ORDER BY r.id
    """).splitlines()
    require(len(roles) == 1, "bootstrap did not assign exactly one tenant role")
    role = str(uuid.UUID(roles[0]))
    status, session = send(url, "/api/auth/login", {"email": EMAIL, "password": password}, tenant)
    require(status == 200, f"ordinary direct-session login failed ({status})")
    token = session.get("access_token") or session.get("accessToken")
    require(token, "login did not return an access token")

    def graphql(query, stage, variables=None):
        status, result = send(url, "/api/graphql", {"query": query, "variables": variables or {}}, tenant, token)
        errors = [error.get("message", "GraphQL error") for error in result.get("errors", [])]
        require(status == 200 and not errors, f"{stage} failed ({status}): {errors}")
        return result["data"]

    def decision(stage):
        return graphql(QUERY, stage)["rbacFixtureApprovalAllowed"]

    def cursor():
        return sql(f"""SELECT coalesce(current_revision, '<none>') || ':' || current_sequence
                      FROM module_policy_revision_cursors
                      WHERE tenant_id = '{tenant}' AND consumer_key = 'module.lifecycle'""")

    def set_right(request_id, granted):
        return graphql(MUTATION, "native grant/revoke", {"input": {
            "requestId": str(request_id), "roleId": role,
            "permissionKey": f"native:{SLUG}:approve", "granted": granted,
        }})["setNativeRolePermission"]

    require(graphql("{ rbacReadAllowed }", "ordinary RBAC read")["rbacReadAllowed"] is True,
            "preexisting RBAC root did not admit the bootstrap user")
    status, denied = send(url, "/api/graphql", {"query": QUERY}, tenant)
    require(status in (401, 403) or bool(denied.get("errors")), "anonymous request was not denied")
    require(not cursor(), "cold tenant already has a lifecycle cursor")
    # Intentionally no retry: the first authenticated permission read must
    # return an ordinary denial, not invalidate its own admitted snapshot.
    require(decision("first authenticated native read") is False, "undelegated native key was granted")
    require(not cursor(), "permission read published an initial lifecycle cursor")
    print("PASS: first authenticated native read denied without publishing a lifecycle cursor")

    grant_id = uuid.uuid4()
    require(set_right(grant_id, True) == {"changed": True, "replayed": False}, "grant receipt differs")
    issued_cursor = cursor()
    require(issued_cursor, "writer did not take the lifecycle fence")
    require(decision("granted request") is True, "module could not exercise its exact grant")
    require(cursor() == issued_cursor, "native read changed the issued lifecycle cursor")
    require(set_right(uuid.uuid4(), False) == {"changed": True, "replayed": False}, "revoke receipt differs")
    require(decision("revoked request") is False, "module still has the revoked grant")
    require(set_right(grant_id, True) == {"changed": True, "replayed": True}, "old receipt was not replayed")
    require(decision("replayed request") is False, "old grant request reinstated revoked access")
    print("PASS: grant, revoke and replay through the native decision port")


def run(args, root):
    env = {key: os.environ[key] for key in ("PATH", "LANG", "LD_LIBRARY_PATH") if key in os.environ}
    env.update(HOME=str(root), PGCONNECT_TIMEOUT="5")
    with socket.socket() as pg, socket.socket() as http:
        pg.bind(("127.0.0.1", 0))
        http.bind(("127.0.0.1", 0))
        pg_port, http_port = pg.getsockname()[1], http.getsockname()[1]
    database = f"postgresql://postgres@127.0.0.1:{pg_port}/postgres"
    url = f"http://127.0.0.1:{http_port}"
    pg_bin = args.pg_bin.resolve()
    cluster, pg_log, host_log = root / "db", root / "postgres.log", root / "server.log"
    pg_ctl = pg_bin / "pg_ctl"
    password = "Rbac-Smoke-" + secrets.token_urlsafe(24) + "a1!"
    keyring = {"generation": 1}
    for purpose in ("access", "password_reset", "email_verification", "invite"):
        private = command("openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", env=env)
        public = command("openssl", "pkey", "-pubout", env=env, stdin=private)
        keyring[purpose] = {
            "keyring": {"active_kid": purpose.replace("_", "-")},
            "rsa_private_key_pem": private.decode(),
            "rsa_public_key_pem": public.decode(),
        }
    keyring_path = root / "keyring.json"
    with os.fdopen(os.open(keyring_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as file:
        json.dump(keyring, file)
    config = (REPO / "apps/server/config/development.yaml").read_text()
    (root / "development.yaml").write_text(config.replace("enable_logging: true", "enable_logging: false"))
    host_env = dict(
        env, DATABASE_URL=database, DATABASE_AUTO_MIGRATE="true", RUSTOK_ENV="development",
        RUSTOK_CONFIG_DIR=str(root), RUSTOK_JWT_KEYRING_FILE=str(keyring_path),
        RUSTOK_MODULES_MANIFEST=str(args.modules_manifest.resolve()), RUSTOK_BINDING="127.0.0.1",
        RUSTOK_PORT=str(http_port), RUSTOK_RUNTIME_HOST_MODE="full", RUST_LOG="warn,rustok_server=info",
        SUPERADMIN_EMAIL=EMAIL, SUPERADMIN_PASSWORD=password, SUPERADMIN_TENANT_SLUG="rbac-smoke",
        SUPERADMIN_TENANT_NAME="RBAC smoke tenant",
    )
    initdb = [pg_bin / "initdb", "-D", cluster, "-A", "trust", "-U", "postgres", "--no-locale", "--encoding=UTF8"]
    if args.pg_share:
        initdb += ["-L", args.pg_share.resolve()]
    command(*initdb, env=env)
    try:
        command(pg_ctl, "-D", cluster, "-l", pg_log, "-w", "start", "-o",
                f"-h 127.0.0.1 -p {pg_port} -c unix_socket_directories=''", env=env)
        with host_log.open("wb") as log:
            host = subprocess.Popen([args.server.resolve()], env=host_env, cwd=root, stdout=log, stderr=log)
            try:
                deadline = time.monotonic() + 95
                while True:
                    require(host.poll() is None, f"server exited ({host.returncode})")
                    try:
                        with HTTP.open(url + "/health/live", timeout=2) as response:
                            if response.status == 200:
                                break
                    except (URLError, TimeoutError):
                        pass
                    require(time.monotonic() < deadline, "server listener did not start")
                    time.sleep(0.25)
                exercise(pg_bin / "psql", database, url, password, env)
            finally:
                if host.poll() is None:
                    host.terminate()
                    try:
                        host.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        host.kill()
                        host.wait(timeout=5)
    except (RuntimeError, ValueError, OSError, subprocess.SubprocessError):
        for log in (pg_log, host_log):
            if log.exists():
                print("\n".join(log.read_text(errors="replace").splitlines()[-25:]).replace(password, "[redacted]"))
        raise
    finally:
        if (cluster / "postmaster.pid").exists():
            command(pg_ctl, "-D", cluster, "-m", "fast", "-w", "stop", env=env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="command", required=True)
    staging = subcommands.add_parser("prepare")
    staging.add_argument("checkout", type=Path)
    smoke = subcommands.add_parser("run")
    smoke.add_argument("--server", type=Path, required=True)
    smoke.add_argument("--modules-manifest", type=Path, required=True)
    smoke.add_argument("--pg-bin", type=Path)
    smoke.add_argument("--pg-share", type=Path)
    args = parser.parse_args()
    if args.command == "prepare":
        prepare(args.checkout.resolve())
        return
    if args.pg_bin is None:
        args.pg_bin = Path(command("pg_config", "--bindir").decode().strip())
    require(args.server.is_file() and os.access(args.server, os.X_OK), "build the fixture server first")
    require(args.modules_manifest.is_file(), "missing fixture composition manifest")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    with tempfile.TemporaryDirectory(prefix="rustok-native-rbac-http-") as directory:
        run(args, Path(directory))


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        raise SystemExit(130)
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"FAIL: {Path(error.cmd[0]).name} exited with {error.returncode}: "
                         f"{error.stderr.decode(errors='replace').strip()}") from None
    except (KeyError, RuntimeError, ValueError, OSError, subprocess.TimeoutExpired) as error:
        raise SystemExit(f"FAIL: {error}") from None
