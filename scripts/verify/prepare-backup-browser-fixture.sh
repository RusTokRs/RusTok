#!/usr/bin/env bash
# Prepare only the disposable two-cluster CI fixture. Never run against a
# serving installation. The application host has not started yet.
set -euo pipefail
umask 077
[[ "${GITHUB_ACTIONS:-}" == true && "${RUSTOK_BACKUP_BROWSER_DISPOSABLE:-}" == 1 ]]
[[ "${RUSTOK_BROWSER_DATABASE:-}" == rustok_browser_smoke && "${RUSTOK_BROWSER_DATABASE_ROLE:-}" == rustok_browser ]]
[[ "${CARGO_TARGET_DIR:-}" == "$GITHUB_WORKSPACE/target/browser-server" ]]
[[ "$RUSTOK_MODULES_MANIFEST" == "$RUNNER_TEMP/rustok-core-admin.toml" ]]

if [[ ! -x /usr/lib/postgresql/16/bin/pg_dump ]]; then
  sudo apt-get update -qq
  sudo apt-get install -y --no-install-recommends postgresql-client-16
fi
export PATH="/usr/lib/postgresql/16/bin:$PATH"
pg_dump --version

control() {
  PGPASSWORD=backup-browser-fixture-only psql -X -v ON_ERROR_STOP=1 \
    -h 127.0.0.1 -p 5434 -U postgres "$@"
}
source_cluster=$(PGPASSWORD=postgres psql -XAtq -v ON_ERROR_STOP=1 \
  -h 127.0.0.1 -p 5432 -U postgres -d postgres -c 'SELECT system_identifier FROM pg_control_system()')
control_cluster=$(control -Atq -d postgres -c 'SELECT system_identifier FROM pg_control_system()')
[[ "$source_cluster" =~ ^[0-9]+$ && "$control_cluster" =~ ^[0-9]+$ && "$source_cluster" != "$control_cluster" ]]
control -d postgres -c "CREATE ROLE backup_browser_operator LOGIN NOSUPERUSER PASSWORD 'backup-browser-fixture-only'"
control -d postgres -c 'CREATE DATABASE rustok_backup_control_browser OWNER backup_browser_operator TEMPLATE template0'
control -d postgres -c 'REVOKE CONNECT ON DATABASE rustok_backup_control_browser FROM PUBLIC'
control -d rustok_backup_control_browser -c 'GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system() TO backup_browser_operator'
export RUSTOK_BACKUP_CONTROL_DATABASE_URL=postgresql://backup_browser_operator:backup-browser-fixture-only@127.0.0.1:5434/rustok_backup_control_browser
export RUSTOK_BACKUP_CONTROL_DATABASE=rustok_backup_control_browser
export RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER="$control_cluster"
export RUSTOK_BACKUP_CONTROL_DATABASE_OID="$(control -Atq -d postgres -c "SELECT oid FROM pg_database WHERE datname='rustok_backup_control_browser'")"
[[ "$RUSTOK_BACKUP_CONTROL_DATABASE_OID" =~ ^[0-9]+$ ]]
echo "::add-mask::$RUSTOK_BACKUP_CONTROL_DATABASE_URL"
for key in RUSTOK_BACKUP_CONTROL_DATABASE_URL RUSTOK_BACKUP_CONTROL_DATABASE RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER RUSTOK_BACKUP_CONTROL_DATABASE_OID; do
  printf '%s=%s\n' "$key" "${!key}" >> "$GITHUB_ENV"
done

cargo build --locked -p rustok-backup -p rustok-backup-archive \
  --features rustok-backup-archive/catalog-control \
  --bin rustok-backup-control --bin rustok-backup-archive
control_bin="$CARGO_TARGET_DIR/debug/rustok-backup-control"
archive_bin="$CARGO_TARGET_DIR/debug/rustok-backup-archive"
"$control_bin" init --confirm
for phase in init-catalog init-vaults init-retention init-schedule init-capture-publication init-writer-drain init-writer-reconciliation init-manual-requests init-manual-claims; do
  "$control_bin" "$phase" --confirm
done

# All snapshots contain the actual migrated, quiesced Core database dump and
# exact journal. Vary one actual synthetic Storage object to produce distinct
# archive bytes for the pagination test. These are not deployment restore points.
root="$RUNNER_TEMP/backup-browser-fixture"
mkdir -m 0700 "$root"
mkdir -m 0700 "$root/staging" "$root/staging/objects" "$root/archives"
# Two distinct private enrolled directories, not archive copies. No schedule
# or physical worker is running before browser tests; schedule UI chooses the vault, manual admission is explicitly configured for vault 1.
for index in 1 2; do
  mkdir -m 0700 "$root/vault-$index"
  RUSTOK_BACKUP_VAULT_ROOT="$root/vault-$index" \
    RUSTOK_BACKUP_VAULT_ID="00000000-0000-0000-0000-00000000000$index" \
    "$archive_bin" vault-enroll --confirm > /dev/null
done
printf 'RUSTOK_BACKUP_MANUAL_VAULT_ID=00000000-0000-0000-0000-000000000001\n' >> "$GITHUB_ENV"
"$control_bin" schedule-status > "$root/schedule-before.json"
python3 - "$root/schedule-before.json" <<'PY_INIT'
import json, pathlib, sys
status = json.loads(pathlib.Path(sys.argv[1]).read_text())
assert status["schedule"] is None and status["outstanding"] is None
assert status["due_epoch"] is None and status["capture_authorized"] is False
PY_INIT

export PGHOST=127.0.0.1 PGPORT=5432 PGUSER="$RUSTOK_BROWSER_DATABASE_ROLE" PGDATABASE="$RUSTOK_BROWSER_DATABASE" PGPASSWORD="$RUSTOK_BROWSER_DATABASE_PASSWORD"
pg_dump --no-password --format=custom --no-owner --no-privileges --file="$root/staging/postgres.dump"
"$archive_bin" observe-migration-journal > "$root/staging/migration-journal.json"
cp "$RUSTOK_MODULES_MANIFEST" "$root/staging/modules.toml"
printf '%s\n' '{"postgres_major":16,"objects":[{"store":"media","key":"fixture/backup-browser","source_version":null}]}' > "$root/staging/capture.json"

for index in $(seq 1 26); do
  printf 'Disposable catalog object %s\n' "$index" > "$root/staging/objects/00000000"
  archive="$root/archives/fixture-$index.tar"
  "$archive_bin" pack "$root/staging" "$archive" > /dev/null
  digest="$(sha256sum "$archive" | cut -d ' ' -f 1)"
  "$archive_bin" catalog-register --archive-sha256 "$digest" "$archive" > /dev/null
  printf '%s %s\n' "$digest" "$(stat -c %s "$archive")" >> "$root/physical-archives.txt"
done
unset PGHOST PGPORT PGUSER PGDATABASE PGPASSWORD
"$control_bin" archives > "$root/catalog-before.json"
python3 - "$root" <<'PY'
import json, pathlib, sys
root = pathlib.Path(sys.argv[1])
physical = {digest: int(size) for digest, size in (line.split() for line in (root / "physical-archives.txt").read_text().splitlines())}
catalog = json.loads((root / "catalog-before.json").read_text())
records = catalog["records"]
assert len(physical) == len(records) == 26 and catalog["next_after"] is None
assert [row["facts"]["archive_sha256"] for row in records] == sorted(physical)
for row in records:
    facts = row["facts"]
    assert facts["archive_bytes"] == physical[facts["archive_sha256"]]
    assert facts["module_count"] == 14 and facts["object_count"] == 1 and facts["postgres_major"] == 16
PY
