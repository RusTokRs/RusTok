#!/usr/bin/env bash
# Runs only the isolated M7 evidence. Never pass an application database URL.
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"
: "${RUSTOK_MIGRATION_SMOKE_ADMIN_URL:?set an explicit loopback disposable PostgreSQL admin URL}"
# Reject fallback credentials, connection options that can override the address,
# multi-host URLs, and accidental references to an application database.
if [[ ! "$RUSTOK_MIGRATION_SMOKE_ADMIN_URL" =~ ^postgres(ql)?://[^/?#[:space:]@]+@127\.0\.0\.1:[0-9]+/postgres$ ]]; then
  echo "M7 evidence requires an explicit disposable 127.0.0.1 PostgreSQL URL ending in /postgres" >&2
  exit 2
fi
unset DATABASE_URL RUSTOK_PRODUCT_TEST_STOREFRONT_PROBE

if (( $# != 1 && $# != 4 )); then
  echo "usage: $0 EVIDENCE_DIR [HOST_TEST_BIN PRODUCT_TEST_BIN TAXONOMY_BIN]" >&2
  exit 2
fi
evidence_dir=$(mkdir -p -- "$1" && cd -- "$1" && pwd)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT

build_executable() {
  local name=$1 kind=$2
  shift 2
  "$@" --message-format=json-render-diagnostics > "$scratch/$name.jsonl"
  python3 - "$name" "$kind" "$scratch/$name.jsonl" <<'PY'
import json
import sys

name, kind, log = sys.argv[1:]
with open(log, encoding="utf-8") as lines:
    matches = {
        event["executable"]
        for line in lines
        if (event := json.loads(line)).get("reason") == "compiler-artifact"
        and event["target"]["name"] == name
        and kind in event["target"]["kind"]
        and event.get("executable")
    }
if len(matches) != 1:
    sys.exit(f"expected exactly one {kind} executable for {name}, got {len(matches)}")
print(matches.pop())
PY
}


# The build-mode stand also retains the internal M9.1 query-port baseline.
# Prebuilt mode only runs its three declared binaries.
if (( $# == 1 )); then
  materialized_log="$evidence_dir/materialized-read-baseline.log"
  RUSTOK_INDEX_TEST_DATABASE_URL="$RUSTOK_MIGRATION_SMOKE_ADMIN_URL" \
    cargo test --locked -j 1 -p rustok-index --no-default-features --lib \
      postgres_m91_ordinary_and_localized_read_baseline \
      -- --ignored --nocapture --test-threads=1 2>&1 | tee "$materialized_log"
  python3 - "$materialized_log" "$evidence_dir/materialized-read-baseline.json" <<'PY'
import itertools
import json
import pathlib
import sys

log, output = map(pathlib.Path, sys.argv[1:])
prefix = "M91_MATERIALIZED_READ_BASELINE "
packets = [line[len(prefix):] for line in log.read_text().splitlines() if line.startswith(prefix)]
if len(packets) != 1:
    sys.exit(f"expected one materialized read baseline packet, got {len(packets)}")
packet = json.loads(packets[0])
if (packet["profile"], packet["units"], packet["roots"], packet["page_size"],
        packet["pool_connections_max"], packet["requested_locale"], packet["fallback_locale"],
        packet["p99"]) != ("index_query_port_postgres_reads", "microseconds", 64, 12, 4, "fr", "en-US", None):
    sys.exit("unexpected materialized read fixture")
expected = set(itertools.product(("ordinary", "localized_fallback"), (1, 8), (1, 2, 3)))
for profile in packet["profiles"]:
    key = (profile["query"], profile["clients"], profile["repetition"])
    if key not in expected:
        sys.exit(f"unexpected or duplicate profile: {key}")
    expected.remove(key)
    samples = profile["observations"]
    if (profile["warmups"] != profile["clients"] or profile["sample_count"] != 40
            or len(samples) != 40 or any(type(us) is not int or us < 0 for us in samples)):
        sys.exit(f"invalid observations: {key}")
    ordered = sorted(samples)
    if (profile["p50"], profile["p95"]) != (ordered[19], ordered[37]):
        sys.exit(f"invalid percentiles: {key}")
if expected:
    sys.exit(f"missing profiles: {sorted(expected)}")
output.write_text(json.dumps(packet, indent=2) + "\n")
PY
fi

if (( $# == 4 )); then
  host=$2
  product=$3
  taxonomy=$4
else
  host=$(build_executable product_remote_storefront_http test cargo \
    --config 'profile.test.package.rustok-server.incremental=false' \
    --config 'profile.test.package.rustok-server.codegen-units=256' \
    test --locked -j 1 -p rustok-server --no-default-features \
    --features mod-commerce,embed-storefront --test product_remote_storefront_http --no-run)
  product=$(build_executable flex_schema_projection test cargo test --locked -j 1 \
    -p rustok-product --features service --test flex_schema_projection --no-run)
  taxonomy=$(build_executable rustok-taxonomy-service bin cargo build --locked -j 1 \
    -p rustok-taxonomy --features service --bin rustok-taxonomy-service)
fi

for binary in "$host" "$product" "$taxonomy"; do
  test -x "$binary"
done
RUSTOK_PRODUCT_TEST_COMMERCE_HOST_BIN=$(realpath -- "$host")
RUSTOK_TAXONOMY_TEST_SERVICE_BIN=$(realpath -- "$taxonomy")
export RUSTOK_PRODUCT_TEST_COMMERCE_HOST_BIN RUSTOK_TAXONOMY_TEST_SERVICE_BIN

require_line() {
  if ! grep -Fxq -- "$1" "$2"; then
    printf 'M7 evidence missing from %s: %s\n' "$2" "$1" >&2
    exit 1
  fi
}

"$host" mounted_native_and_graphql_catalog_use_ --test-threads=1 \
  2>&1 | tee "$evidence_dir/mounted-bindings.log"
require_line 'test query_graph_direct_http::mounted_native_and_graphql_catalog_use_one_direct_product_read_per_request ... ok' "$evidence_dir/mounted-bindings.log"
require_line 'test query_graph_direct_http::mounted_native_and_graphql_catalog_use_the_embedded_direct_product_binding ... ok' "$evidence_dir/mounted-bindings.log"

# The fixture exposes its live mounted router through the existing optional probe hook.
export RUSTOK_PRODUCT_TEST_STOREFRONT_PROBE="$root/scripts/ci/probe-m7-direct-baseline.py"
export M7_DIRECT_BASELINE_OUTPUT="$scratch/bounded-first-page.json"
"$product" postgres_imports_versioned_flex_schemas_across_databases \
  --ignored --exact --nocapture --test-threads=1 2>&1 | tee "$evidence_dir/separate-owners.log"
require_line 'PRODUCT_STOREFRONT_DIRECT_TYPED_REFERENCE_OK' "$evidence_dir/separate-owners.log"
require_line 'PRODUCT_STOREFRONT_LIST_SQL_CANCELLATION_OK' "$evidence_dir/separate-owners.log"
require_line 'PRODUCT_STOREFRONT_FACET_SQL_CANCELLATION_OK' "$evidence_dir/separate-owners.log"
require_line 'PRODUCT_STOREFRONT_FACET_TAXONOMY_OUTAGE_OK' "$evidence_dir/separate-owners.log"
require_line 'Mounted Commerce storefront verified with Taxonomy available=true' "$evidence_dir/separate-owners.log"
require_line 'Mounted Commerce storefront verified with Taxonomy available=false' "$evidence_dir/separate-owners.log"
require_line 'Mounted storefront list filters verified with Taxonomy available=true' "$evidence_dir/separate-owners.log"
require_line 'Mounted storefront list filters verified with Taxonomy available=false' "$evidence_dir/separate-owners.log"
require_line 'Mounted storefront facets verified with Taxonomy available=true' "$evidence_dir/separate-owners.log"
require_line 'Mounted storefront facets verified with Taxonomy available=false' "$evidence_dir/separate-owners.log"
test -s "$M7_DIRECT_BASELINE_OUTPUT"
mv -- "$M7_DIRECT_BASELINE_OUTPUT" "$evidence_dir/bounded-first-page.json"
echo "M7 Direct reference profile: all required checks observed"
