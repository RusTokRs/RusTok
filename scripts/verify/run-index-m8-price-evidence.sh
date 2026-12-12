#!/usr/bin/env bash
# One local run for the M8 base-price chain. Never use an application database.
set -euo pipefail
umask 077

if [[ ${1:-} == --help && $# == 1 ]]; then
  printf '%s\n' 'Usage: bash scripts/verify/run-index-m8-price-evidence.sh' \
    'Uses a temporary PostgreSQL cluster (initdb, pg_ctl, psql), or the explicitly' \
    'supplied RUSTOK_INDEX_TEST_DATABASE_URL for a disposable PostgreSQL database.' \
    'Logs: target/verification/index-m8-price/ (override RUSTOK_INDEX_M8_OUTPUT_DIR).'
  exit 0
fi
if [[ $# != 0 ]]; then
  echo 'Unexpected arguments; use --help.' >&2
  exit 2
fi

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
output_root="${RUSTOK_INDEX_M8_OUTPUT_DIR:-target/verification/index-m8-price}"
mkdir -p "$output_root"
output_root="$(cd "$output_root" && pwd)"
output="$(mktemp -d "$output_root/run.XXXXXX")"
log="$output/run.log"
stand=""
phase="PostgreSQL setup"
cleanup() {
  local status=$?
  if [[ -n "$stand" ]]; then
    if [[ -f "$stand/data/postmaster.pid" ]] &&
      ! pg_ctl -D "$stand/data" -m fast -w stop >>"$output/postgres.log" 2>&1; then
      printf 'Could not stop the temporary PostgreSQL cluster: %s\n' "$stand" >&2
      status=1
    else
      rm -rf -- "$stand"
    fi
  fi
  if [[ $status == 0 ]]; then
    printf 'PASS: M8 base-price evidence\n'
  else
    printf 'FAIL: %s (exit %s)\n' "$phase" "$status" >&2
  fi
  printf 'Evidence: %s\n' "$output"
  exit "$status"
}
trap cleanup EXIT

if command -v pg_config >/dev/null 2>&1; then
  export PATH="$(pg_config --bindir):$PATH"
fi
for command in cargo psql; do
  if ! command -v "$command" >/dev/null 2>&1; then
    printf 'Missing executable: %s\n' "$command" >&2
    exit 2
  fi
done

# Deliberately ignore DATABASE_URL, which may point to an application database.
unset DATABASE_URL
if [[ ${RUSTOK_INDEX_TEST_DATABASE_URL+x} ]]; then
  case "$RUSTOK_INDEX_TEST_DATABASE_URL" in
    postgres://*|postgresql://*) ;;
    *) echo 'RUSTOK_INDEX_TEST_DATABASE_URL must name a disposable PostgreSQL database.' >&2; exit 2 ;;
  esac
else
  for command in initdb pg_ctl; do
    if ! command -v "$command" >/dev/null 2>&1; then
      printf 'Missing executable: %s. Install PostgreSQL or supply an explicit disposable test URL.\n' "$command" >&2
      exit 2
    fi
  done
  stand="$(mktemp -d /tmp/rustok-index-m8.XXXXXX)"
  password="$(od -An -N24 -tx1 /dev/urandom | tr -d '[:space:]')"
  printf '%s\n' "$password" >"$stand/password"
  initdb -D "$stand/data" -A scram-sha-256 -U postgres --pwfile="$stand/password" \
    --encoding=UTF8 --locale=C.UTF-8 >"$output/postgres.log" 2>&1
  rm -f -- "$stand/password"
  # Start only on loopback with an ephemeral password. Retry an occupied port.
  started=false
  for _ in 1 2 3; do
    port=$((20000 + RANDOM))
    if pg_ctl -D "$stand/data" -l "$output/postgres.log" \
      -o "-h 127.0.0.1 -p $port -c unix_socket_directories=''" -w start; then
      started=true
      break
    fi
    [[ ! -f "$stand/data/postmaster.pid" ]] || break
  done
  if [[ $started != true ]]; then
    echo 'Could not start temporary PostgreSQL; inspect postgres.log.' >&2
    exit 1
  fi
  export RUSTOK_INDEX_TEST_DATABASE_URL="postgresql://postgres:$password@127.0.0.1:$port/postgres"
  unset password
fi

profile="$(psql "$RUSTOK_INDEX_TEST_DATABASE_URL" -X -At -v ON_ERROR_STOP=1 \
  -c "SELECT current_setting('server_version_num'), datcollate FROM pg_database WHERE datname = current_database()")"
if [[ ! $profile =~ ^[0-9]+\|.+$ ]] || (( ${profile%%|*} < 160000 )); then
  echo 'The price evidence runner requires PostgreSQL 16 or newer.' >&2
  exit 2
fi
printf 'PostgreSQL version number and collation: %s\n' "$profile" | tee "$log"

run_phase() {
  phase="$1"
  local phase_log="$output/$2.log"
  shift 2
  printf '\n=== %s ===\n' "$phase" | tee -a "$log"
  CARGO_TERM_COLOR=never "$@" 2>&1 | tee "$phase_log" | tee -a "$log"
  if ! grep -Eq '^test result: ok\. [1-9][0-9]* passed;' "$phase_log"; then
    echo 'No passing tests were reported by this phase.' >&2
    return 1
  fi
}

run_phase 'Index core checks' index-core \
  cargo test --locked -p rustok-index --lib -- --test-threads=1
run_phase 'Index versus reference on PostgreSQL' postgres-reference \
  cargo test --locked -p rustok-index --lib postgres_reference_equivalence_tests -- --ignored --test-threads=1
run_phase 'Product/Pricing owners, Price refresh and saved Index links' price-chain \
  cargo test --locked -p rustok-distribution --features mod-pricing,mod-region \
    --test product_linked_target_availability_equivalence_postgres -- --include-ignored --test-threads=1
grep -Fx 'test current_price_order::current_price_orders_products_by_the_matching_variant_minimum ... ok' \
  "$output/price-chain.log" >/dev/null

printf '\nTest results:\n'
grep '^test result:' "$log"
