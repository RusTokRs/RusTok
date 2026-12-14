#!/usr/bin/env python3
"""Verify a promoted Classifieds fixture through the normal Search HTTP API."""

import argparse
import datetime
import json
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import sys
import tempfile
import time
from urllib.error import HTTPError, URLError
from urllib.request import ProxyHandler, Request, build_opener
import uuid

REPO = Path(__file__).resolve().parents[4]
TENANT = str(uuid.UUID(int=1))
PEER = str(uuid.UUID(int=2))
OUTBOX_TYPE = "index.reindex_requested"
SEARCH_QUERY = """
query ExternalSearchSmoke($input: SearchPreviewInput!) {
  storefrontSearch(input: $input) { items { id sourceModule entityType title } }
}
"""
HTTP = build_opener(ProxyHandler({}))


def new_id():
    return str(uuid.uuid4())


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def wait_for(predicate, message, timeout=25):
    deadline = time.monotonic() + timeout
    while True:
        if predicate():
            return
        if time.monotonic() >= deadline:
            raise RuntimeError(message)
        time.sleep(0.25)


def ports():
    with socket.socket() as postgres, socket.socket() as server:
        postgres.bind(("127.0.0.1", 0))
        server.bind(("127.0.0.1", 0))
        return postgres.getsockname()[1], server.getsockname()[1]


def command(argv, env, input_bytes=None):
    result = subprocess.run(
        argv, env=env, input=input_bytes, capture_output=True, timeout=90, check=False
    )
    if result.returncode:
        raise RuntimeError(
            f"{Path(argv[0]).name} failed ({result.returncode}): "
            f"{result.stderr.decode(errors='replace').strip()}"
        )
    return result.stdout


def write_test_keyring(path, env):
    keys = {"generation": 1}
    for purpose in ("access", "password_reset", "email_verification", "invite"):
        private = command(
            ["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048"],
            env,
        )
        public = command(["openssl", "pkey", "-pubout"], env, private)
        keys[purpose] = {
            "keyring": {"active_kid": purpose.replace("_", "-")},
            "rsa_private_key_pem": private.decode(),
            "rsa_public_key_pem": public.decode(),
        }
    with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as file:
        json.dump(keys, file)


class SearchScenario:
    def __init__(self, psql, database, port, slug, env):
        self.psql = psql
        self.database = database
        self.url = f"http://127.0.0.1:{port}/api/graphql"
        self.slug = slug
        self.env = env
        self.ad, self.peer_ad, self.web, self.disabled, self.peer_web = (new_id() for _ in range(5))

    def sql(self, text):
        return command(
            [self.psql, self.database, "-XqAt", "-v", "ON_ERROR_STOP=1", "-c", text],
            self.env,
        ).decode().strip()

    def seed(self):
        self.sql(f"""
        INSERT INTO tenants (id,name,slug,default_locale,is_active,settings,created_at,updated_at)
        VALUES ('{TENANT}','Search test tenant','search-test-a','en',true,'{{}}',now(),now()),
               ('{PEER}','Second search test tenant','search-test-b','en',true,'{{}}',now(),now())
        ON CONFLICT (id) DO NOTHING;
        INSERT INTO tenant_locales (id,tenant_id,locale,name,native_name,is_default,is_enabled)
        VALUES (gen_random_uuid(),'{TENANT}','en','English','English',true,true),
               (gen_random_uuid(),'{PEER}','en','English','English',true,true)
        ON CONFLICT (tenant_id,locale) DO NOTHING;
        INSERT INTO tenant_modules (id,tenant_id,module_slug,enabled,settings,created_at,updated_at)
        VALUES (gen_random_uuid(),'{TENANT}','{self.slug}',true,'{{}}',now(),now()),
               (gen_random_uuid(),'{PEER}','{self.slug}',true,'{{}}',now(),now())
        ON CONFLICT (tenant_id,module_slug) DO UPDATE SET enabled=true;
        INSERT INTO channels (id,tenant_id,slug,is_active,is_default,settings,created_at,updated_at)
        VALUES ('{self.web}','{TENANT}','search-fixture-web',true,false,'{{}}',now(),now()),
               ('{self.disabled}','{TENANT}','search-fixture-private',true,false,'{{}}',now(),now()),
               ('{self.peer_web}','{PEER}','search-fixture-peer',true,false,'{{}}',now(),now());
        INSERT INTO channel_translations (tenant_id,channel_id,locale,name)
        VALUES ('{TENANT}','{self.web}','en','Fixture web'),
               ('{TENANT}','{self.disabled}','en','Fixture private'),
               ('{PEER}','{self.peer_web}','en','Fixture peer');
        INSERT INTO channel_module_bindings
            (id,channel_id,module_slug,is_enabled,settings,created_at,updated_at)
        VALUES (gen_random_uuid(),'{self.disabled}','{self.slug}',false,'{{}}',now(),now());
        CREATE TABLE fixture_classified_ads(
            tenant_id uuid NOT NULL, id uuid NOT NULL, title text NOT NULL, public boolean NOT NULL,
            PRIMARY KEY (tenant_id,id)
        );
        INSERT INTO fixture_classified_ads VALUES
          ('{TENANT}','{self.ad}','Juniper telescope',false),
          ('{PEER}','{self.peer_ad}','Juniper binoculars',true);
        """)

    def reindex(self, tenant, advert):
        event_id = new_id()
        envelope = json.dumps({
            "id": event_id, "event_type": OUTBOX_TYPE, "schema_version": 1,
            "correlation_id": event_id, "causation_id": None, "tenant_id": tenant,
            "trace_id": None, "timestamp": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "actor_id": None, "retry_count": 0,
            "event": {"type": "ReindexRequested", "data": {
                "target_type": f"source:{self.slug}", "target_id": advert,
            }},
        })
        # Seed the canonical durable envelope. The application relay and Search listener
        # consume it; the smoke neither calls the listener directly nor writes its index.
        self.sql(f"""
        INSERT INTO sys_events (id,tenant_id,event_type,schema_version,payload,status,retry_count,created_at)
        VALUES ('{event_id}','{tenant}','{OUTBOX_TYPE}',1,'{envelope}','pending',0,now());
        """)

        def dispatched():
            state = self.sql(
                "SELECT status || ':' || coalesce(last_error,'') FROM sys_events "
                f"WHERE id = '{event_id}';"
            )
            require(not state.startswith("failed:"), f"Outbox {event_id}: {state}")
            return state.startswith("dispatched:")

        wait_for(dispatched, f"Outbox event {event_id} was not dispatched")

    def search(self, tenant, channel):
        body = json.dumps({
            "query": SEARCH_QUERY, "variables": {"input": {"query": "juniper", "locale": "en"}},
        }).encode()
        req = Request(self.url, data=body, headers={
            "Content-Type": "application/json", "X-Tenant-ID": tenant,
            "X-Channel-ID": channel, "Accept-Language": "en",
        })
        with HTTP.open(req, timeout=5) as response:
            result = json.load(response)
        require(not result.get("errors"), f"Search returned GraphQL errors: {result.get('errors')}")
        return [
            (item["id"], item["title"], item["entityType"])
            for item in result["data"]["storefrontSearch"]["items"]
            if item["sourceModule"] == self.slug
        ]

    def count(self):
        return self.sql(
            f"SELECT COUNT(*) FROM search_documents WHERE tenant_id='{TENANT}' "
            f"AND source_module='{self.slug}' AND document_id='{self.ad}';"
        )

    def publish(self, value):
        state = "true" if value else "false"
        self.sql(
            f"UPDATE fixture_classified_ads SET public={state} "
            f"WHERE tenant_id='{TENANT}' AND id='{self.ad}';"
        )

    def run(self):
        expected = [(self.ad, "Juniper telescope", "classified_ad")]
        peer_expected = [(self.peer_ad, "Juniper binoculars", "classified_ad")]
        self.seed()
        self.reindex(TENANT, self.ad)
        require(not self.search(TENANT, self.web) and self.count() == "0", "Draft became visible")

        self.publish(True)
        self.reindex(TENANT, self.ad)
        wait_for(
            lambda: self.count() == "1" and self.search(TENANT, self.web)
            == expected,
            "Published advert did not appear exactly once",
        )
        self.reindex(TENANT, self.ad)
        self.reindex(PEER, self.peer_ad)
        wait_for(
            lambda: self.search(PEER, self.peer_web) == peer_expected,
            "Second tenant's advert did not appear in its own scope",
        )
        require(self.count() == "1", "Repeated reindex created a duplicate projection")
        require(
            self.search(TENANT, self.web) == expected,
            "First tenant saw the wrong public results after repeated reindex",
        )
        require(not self.search(TENANT, self.disabled), "Disabled channel returned a result")

        self.publish(False)
        require(self.count() == "1", "Expected a stale projection before requesting reindex")
        require(not self.search(TENANT, self.web), "Unpublished advert remained visible")
        self.reindex(TENANT, self.ad)
        wait_for(lambda: self.count() == "0", "Reindex did not remove the unpublished projection")
        print("PASS: external Search HTTP: draft, publish, repeat, tenant/channel isolation, unpublish")


def run(args, root):
    # The server sees neither the caller's DB URL nor external service settings.
    env = {name: os.environ[name] for name in ("PATH", "LD_LIBRARY_PATH", "LANG") if name in os.environ}
    env.update(HOME=str(root), PGCONNECT_TIMEOUT="5")
    pg_port, http_port = ports()
    database = f"postgresql://postgres@127.0.0.1:{pg_port}/postgres"
    cluster, pg_log, host_log = root / "db", root / "postgres.log", root / "server.log"
    pg_ctl = args.pg_bin / "pg_ctl"
    seed_key = root / "keyring.json"
    write_test_keyring(seed_key, env)
    config = (REPO / "apps/server/config/development.yaml").read_text()
    (root / "development.yaml").write_text(config.replace("enable_logging: true", "enable_logging: false"))

    initdb = [args.pg_bin / "initdb", "-D", cluster, "-A", "trust", "-U", "postgres"]
    if args.pg_share:
        initdb.extend(["-L", args.pg_share])
    command(initdb, env)
    try:
        command([
            pg_ctl, "-D", cluster, "-l", pg_log, "-w", "start", "-o",
            f"-h 127.0.0.1 -p {pg_port} -c unix_socket_directories=''",
        ], env)
        host_env = dict(
            env, DATABASE_URL=database, DATABASE_AUTO_MIGRATE="true", RUSTOK_ENV="development",
            RUSTOK_CONFIG_DIR=str(root), RUSTOK_JWT_KEYRING_FILE=str(seed_key),
            RUSTOK_MODULES_MANIFEST=str(args.modules_manifest), RUSTOK_BINDING="127.0.0.1",
            RUSTOK_PORT=str(http_port), RUSTOK_RUNTIME_HOST_MODE="full", RUST_LOG="warn,rustok_server=info",
        )
        with host_log.open("wb") as log:
            server = subprocess.Popen([args.server], env=host_env, cwd=root, stdout=log, stderr=log)
            try:
                def ready():
                    require(server.poll() is None, f"rustok-server exited with status {server.returncode}")
                    try:
                        with HTTP.open(f"http://127.0.0.1:{http_port}/health/live", timeout=2) as response:
                            return response.status == 200
                    except (HTTPError, URLError, TimeoutError):
                        return False

                wait_for(ready, "The normal HTTP listener did not start", timeout=90)
                SearchScenario(args.pg_bin / "psql", database, http_port, args.module_slug, env).run()
            finally:
                server.terminate()
                try:
                    server.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait(timeout=10)
    except (RuntimeError, OSError, ValueError):
        for log in (pg_log, host_log):
            if log.exists():
                lines = log.read_text(errors="replace").splitlines()[-25:]
                print(f"Last lines of {log.name}:\n" + "\n".join(lines), file=sys.stderr)
        raise
    finally:
        if (cluster / "postmaster.pid").exists():
            command([pg_ctl, "-D", cluster, "-m", "fast", "-w", "stop"], env)


def stop_on_term(signum, frame):
    signal.default_int_handler(signum, frame)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, required=True, help="promoted debug rustok-server binary")
    parser.add_argument("--modules-manifest", type=Path, required=True, help="matching development composition")
    parser.add_argument("--pg-bin", type=Path, help="directory containing initdb, pg_ctl and psql")
    parser.add_argument("--pg-share", type=Path, help="optional PostgreSQL shared data directory for relocatable builds")
    parser.add_argument("--module-slug", default="external_classifieds", help="slug compiled into the Classifieds fixture")
    args = parser.parse_args()
    for attribute in ("server", "modules_manifest"):
        path = getattr(args, attribute).resolve()
        if not path.is_file():
            parser.error(f"missing {attribute}: {path}")
        setattr(args, attribute, path)
    if not re.fullmatch(r"(?!_)[a-z0-9_]{1,48}(?<!_)", args.module_slug):
        parser.error("--module-slug must be a RusToK module slug")
    if args.pg_bin is None:
        args.pg_bin = Path(command(["pg_config", "--bindir"], os.environ).decode().strip())
    args.pg_bin = args.pg_bin.resolve()
    if args.pg_share:
        args.pg_share = args.pg_share.resolve()
    signal.signal(signal.SIGTERM, stop_on_term)
    with tempfile.TemporaryDirectory(prefix="rustok-search-http-") as tmp:
        run(args, Path(tmp))


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        raise SystemExit(130)
    except (RuntimeError, OSError, ValueError, subprocess.TimeoutExpired) as error:
        raise SystemExit(f"FAIL: {error}") from None
