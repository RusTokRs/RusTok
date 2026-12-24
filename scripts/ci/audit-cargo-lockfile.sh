#!/usr/bin/env bash
# Run the installed cargo-audit from a lockfile root, preserving tool evidence.
set -euo pipefail
tool_dir=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/cargo-audit.XXXXXXXX")
trap 'rm -rf "$tool_dir"' EXIT

git rev-parse HEAD
sha256sum Cargo.lock
cargo audit --version
status=0
cargo audit --color never --file Cargo.lock --db "$tool_dir/advisory-db" 2>&1 | tee "$tool_dir/audit.log" || status=$?
printf 'cargo-audit exit status: %s\n' "$status"
if git -C "$tool_dir/advisory-db" rev-parse HEAD; then
  echo "RustSec database revision recorded"
else
  echo "RustSec database revision unavailable" >&2
  if (( status == 0 )); then
    exit 1
  fi
fi
if (( status != 0 )); then
  exit "$status"
fi
# cargo-audit 0.22.2 may report these errors without failing the advisory
# result. Never claim the yanked-crate check completed in that case.
if grep -F -e "couldn't update crates.io index:" -e "couldn't open crates.io index:" -e "couldn't check if the package is yanked:" "$tool_dir/audit.log"; then
  echo "Incomplete yanked-crate verification" >&2
  exit 1
elif (( $? != 1 )); then
  echo "Could not verify cargo-audit output" >&2
  exit 1
fi
