#!/usr/bin/env bash
# Keep the original entry point for the base-price-only run.
set -euo pipefail
if [[ ${1:-} == --help && $# == 1 ]]; then
  printf '%s\n' 'Usage: bash scripts/verify/run-index-m8-price-evidence.sh' \
    'Base-price-only entry point for scripts/verify/run-index-m8-evidence.sh.'
  exit 0
fi
if [[ $# != 0 ]]; then
  echo 'Unexpected arguments; use --help.' >&2
  exit 2
fi
exec bash "$(dirname "${BASH_SOURCE[0]}")/run-index-m8-evidence.sh" --price
