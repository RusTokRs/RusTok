#!/usr/bin/env bash
set -euo pipefail

app_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$app_dir"

export RUSTOK_API_URL="${RUSTOK_STOREFRONT_PROBE_API:?Missing mounted storefront API URL}"
export NEXT_PUBLIC_API_URL="$RUSTOK_API_URL"
export NEXT_PUBLIC_TENANT_SLUG="${RUSTOK_STOREFRONT_PROBE_TENANT:?Missing mounted storefront tenant}"
unset RUSTOK_NEXT_FRONTEND_E2E_URL
export RUSTOK_NEXT_FRONTEND_E2E_PORT
RUSTOK_NEXT_FRONTEND_E2E_PORT=$(node -e 'const server = require("node:net").createServer(); server.listen(0, "127.0.0.1", () => { console.log(server.address().port); server.close(); });')
export RUSTOK_NEXT_FRONTEND_E2E_SMOKE_PATH=/en/products

probe_output=$(mktemp -d "${TMPDIR:-/tmp}/rustok-product-storefront-probe.XXXXXX")
export CI=true
exec npm run test:e2e -- \
  --grep 'both storefronts render the live remote Product catalog' \
  --reporter list --retries 0 --output "$probe_output"
