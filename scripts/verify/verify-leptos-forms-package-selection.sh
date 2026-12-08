#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
repo_root=$PWD
source "$repo_root/scripts/build/release-composition-input.sh"
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT

# Forms is default-enabled, but the removal candidate must also omit its
# tenant default. Leave Email, Page Builder and other modules untouched.
python3 - "$scratch/without-forms.toml" <<'PY'
import re
import sys
import tomllib
from pathlib import Path

source = Path("modules.toml").read_text()
manifest = tomllib.loads(source)
removed, rows = re.subn(r"^forms = .+\n", "", source, flags=re.MULTILINE)
assert rows == 1
manifest["modules"].pop("forms")
manifest["settings"]["default_enabled"].remove("forms")
removed, defaults = re.subn(
    r"^default_enabled\s*=.*$",
    "default_enabled = " + repr(manifest["settings"]["default_enabled"]),
    removed,
    flags=re.MULTILINE,
)
assert defaults == 1
assert tomllib.loads(removed) == manifest
Path(sys.argv[1]).write_text(removed)
PY

graph() {
  cargo tree --locked -p "$1" --no-default-features --features "$2" \
    --edges normal,build --prefix none "${@:3}"
}

for scenario in removed restored; do
  export RUSTOK_MODULES_MANIFEST="$scratch/without-forms.toml"
  if [[ "$scenario" == restored ]]; then
    export RUSTOK_MODULES_MANIFEST="$repo_root/modules.toml"
  fi
  resolve_release_composition_input
  browser=$(release_composition_features admin)
  server=$(release_composition_features server "$repo_root/apps/server/Cargo.toml")
  graph rustok-admin "$browser,pages-inline-edit-launch" --target wasm32-unknown-unknown > "$scratch/admin"
  graph rustok-server "$server,pages-inline-edit-assets" > "$scratch/server"
  cargo tree --locked -p rustok-server --no-default-features \
    --features "$server,pages-inline-edit-assets" --edges normal,features \
    -i rustok-page-builder > "$scratch/provider"
  cargo tree --locked -p rustok-admin --target wasm32-unknown-unknown \
    --no-default-features --features "$browser,pages-inline-edit-launch" --edges normal,features \
    -i rustok-page-builder > "$scratch/admin-provider"
  if [[ "$scenario" == restored ]]; then
    grep -Fq 'rustok-page-builder feature "forms-intake"' "$scratch/admin-provider"
    grep -q '^rustok-forms-admin v' "$scratch/server"
    grep -q '^rustok-forms-admin v' "$scratch/admin"
    grep -Fq 'rustok-page-builder feature "forms-intake"' "$scratch/provider"
  else
    if grep -q '^rustok-forms-admin v' "$scratch/server" ||
      grep -q '^rustok-forms-admin v' "$scratch/admin" ||
      grep -Fq 'rustok-page-builder feature "forms-intake"' "$scratch/provider" ||
      grep -Fq 'rustok-page-builder feature "forms-intake"' "$scratch/admin-provider"; then
      echo "Forms runtime, admin, or provider is still selected after removal" >&2
      exit 1
    fi
  fi
  cargo tree --locked -p rustok-server --no-default-features \
    --features "$server,pages-inline-edit-assets" --edges normal,features \
    -i rustok-forms > "$scratch/owner-features"
  grep -Fq 'rustok-forms feature "migrations"' "$scratch/owner-features"
  if grep -Fq 'rustok-forms feature "server"' "$scratch/owner-features"; then
    [[ "$scenario" == restored ]]
  else
    [[ "$scenario" == removed ]]
  fi
  for crate in rustok-forms rustok-email rustok-page-builder rustok-pages rustok-blog rustok-forum; do
    grep -q "^$crate v" "$scratch/server"
  done
  echo "Forms $scenario: runtime, Leptos admin, and Fly intake agree; schema and shared packages remain"
done
