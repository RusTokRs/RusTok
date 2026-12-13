#!/usr/bin/env bash
# One local run for M8 commerce evidence. Never use an application database.
set -euo pipefail
umask 077

if [[ ${1:-} == --help && $# == 1 ]]; then
  printf '%s\n' 'Usage: bash scripts/verify/run-index-m8-evidence.sh [--price | --inventory | --scale | --commerce-load | --acceptance]' \
    'Uses a temporary PostgreSQL cluster (initdb, pg_ctl, psql), or the explicitly' \
    'supplied RUSTOK_INDEX_TEST_DATABASE_URL for a disposable PostgreSQL database.' \
    'Without an option, runs commerce and independent-store checks on disposable PostgreSQL.' \
    'Runs the Inventory source-history checks with Node.js unless using --price.' \
    'For an explicit test URL, full runs also require CREATE DATABASE on that stand.' \
    '--commerce-load adds parallel Product/Pricing/Inventory/Marketplace cursor journeys.' \
    '--acceptance runs the full commerce suite, cursor load and 100k-row benchmark together.' \
    '--scale also runs the 100k-row Index storage benchmark on temporary PostgreSQL.' \
    'Logs: target/verification/index-m8-*/ (override RUSTOK_INDEX_M8_OUTPUT_DIR).'
  exit 0
fi
if (( $# > 1 )); then
  echo 'Unexpected arguments; use --help.' >&2
  exit 2
fi
bench=false
commerce_load=false
unset RUSTOK_INDEX_M8_COMMERCE_LOAD
case "${1:-}" in
  "") scope=commerce ;;
  --price) scope=price ;;
  --inventory) scope=inventory ;;
  --scale) scope=commerce; bench=true ;;
  --commerce-load) scope=commerce; commerce_load=true ;;
  --acceptance) scope=commerce; commerce_load=true; bench=true ;;
  *) echo 'Unexpected argument; use --help.' >&2; exit 2 ;;
esac

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
output_root="${RUSTOK_INDEX_M8_OUTPUT_DIR:-target/verification/index-m8-$scope}"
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
    printf 'PASS: M8 %s evidence\n' "$scope"
  else
    printf 'FAIL: %s (exit %s)\n' "$phase" "$status" >&2
  fi
  printf 'Evidence: %s\n' "$output"
  exit "$status"
}
trap cleanup EXIT

if [[ $scope != price ]]; then
  phase='Inventory source-history checks'
  printf '\n=== %s ===\n' "$phase" | tee "$log"
  {
    node scripts/verify/verify-inventory-source-history.mjs
    node --test scripts/verify/verify-inventory-source-history.test.mjs
  } 2>&1 | tee "$output/inventory-source-history.log" | tee -a "$log"
fi

phase='PostgreSQL setup'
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
unset DATABASE_URL RUSTOK_INVENTORY_INDEX_DATABASE_URL
if [[ ${RUSTOK_INDEX_TEST_DATABASE_URL+x} ]]; then
  if [[ $bench == true ]]; then
    echo '--scale and --acceptance require the runner to create its own disposable PostgreSQL cluster.' >&2
    exit 2
  fi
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
printf 'PostgreSQL version number and collation: %s\n' "$profile" | tee -a "$log"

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

if [[ $scope != inventory ]]; then
  run_phase 'Index owner contract checks' index-ports \
    cargo test --locked -p rustok-index-ports --lib -- --test-threads=1
  run_phase 'Index native source boundary on the host' native-source-contract \
    cargo test --locked -p rustok-index --test native_source_contract -- --test-threads=1
  run_phase 'Index core checks' index-core \
    cargo test --locked -p rustok-index --lib -- --test-threads=1
  run_phase 'Index versus reference on PostgreSQL' postgres-reference \
    cargo test --locked -p rustok-index --lib postgres_reference_equivalence_tests -- --ignored --test-threads=1
  price_features=mod-pricing,mod-region
  if [[ $scope == commerce ]]; then
    price_features+=,mod-inventory,mod-marketplace_listing,mod-commerce
  fi
  price_args=(--skip postgres_full_commerce_query_under_bounded_load)
  if [[ $commerce_load == true ]]; then
    export RUSTOK_INDEX_M8_COMMERCE_LOAD=1
    price_args=(--show-output)
  fi
  run_phase 'Product/Pricing owners, saved Price links, channel stock and seller match' price-chain \
    cargo test --locked -p rustok-distribution --features "$price_features" \
      --test product_linked_target_availability_equivalence_postgres -- --include-ignored --test-threads=1 "${price_args[@]}"
  grep -Fx 'test current_price_order::current_price_orders_products_by_the_matching_variant_minimum ... ok' \
    "$output/price-chain.log" >/dev/null
fi

if [[ $scope != price ]]; then
  export RUSTOK_INVENTORY_INDEX_DATABASE_URL="$RUSTOK_INDEX_TEST_DATABASE_URL"
  run_phase 'Inventory owner checks' inventory-owner \
    cargo test --locked -p rustok-inventory --lib -- --test-threads=1
  run_phase 'Inventory → Index on PostgreSQL' inventory-index \
    cargo test --locked -p rustok-distribution --features mod-inventory --lib inventory_index::tests \
      -- --include-ignored --test-threads=1 --show-output
  grep -Fx 'test inventory_index::tests::owner_lifecycle::postgres_inventory_owner_baseline_replays_then_updates_and_deletes_stock ... ok' \
    "$output/inventory-index.log" >/dev/null
  grep -Fx 'test inventory_index::tests::owner_lifecycle::warehouse_fanout::postgres_large_warehouse_edit_commits_all_pages_and_events_or_none ... ok' \
    "$output/inventory-index.log" >/dev/null
fi

if [[ $scope == commerce ]]; then
  grep -Fx 'test current_price_order::federated_commerce::standalone_index_compares_scoped_price_and_stock_before_pagination ... ok' \
    "$output/price-chain.log" >/dev/null
  run_phase 'Product tag hydration with independent Product and Index databases' federation \
    cargo test --locked -p rustok-distribution --features mod-inventory --lib \
      postgres_federates_display_tags_over_separate_databases -- --ignored --test-threads=1
  run_phase 'Marketplace buyer seller match' marketplace-buyer \
    cargo test --locked -p rustok-marketplace-listing --lib -- --include-ignored --test-threads=1
  grep -Fx 'test buyer_seller_match_tests::postgres_buyer_match_keeps_seller_scope_and_current_terms_separate_from_admin_reads ... ok' \
    "$output/marketplace-buyer.log" >/dev/null
fi

if [[ $commerce_load == true ]]; then
  phase='M8 full commerce load results'
  grep -E '^M8_COMMERCE_LOAD wave=(baseline|after_changes) ' "$output/price-chain.log" >"$output/commerce-load.txt"
  [[ $(grep -c '^M8_COMMERCE_LOAD wave=baseline ' "$output/commerce-load.txt") == 1 ]]
  [[ $(grep -c '^M8_COMMERCE_LOAD wave=after_changes ' "$output/commerce-load.txt") == 1 ]]
fi

if [[ $bench == true ]]; then
  phase='100k-row Index storage benchmark'
  printf '\n=== %s ===\n' "$phase" | tee -a "$log"
  DATABASE_URL="$RUSTOK_INDEX_TEST_DATABASE_URL" INDEX_BENCH_SCALE=100k \
    INDEX_BENCH_LOCALES=en-US,ru-RU INDEX_BENCH_REPETITIONS=3 \
    INDEX_BENCH_OUTPUT="$output/storage-100k.json" CARGO_TERM_COLOR=never \
    cargo run --locked -p rustok-benchmarks --bin index-storage-benchmark \
    2>&1 | tee "$output/storage-100k.log" | tee -a "$log"
  test -s "$output/storage-100k.json"
fi

printf '\nTest results:\n'
grep '^test result:' "$log"
