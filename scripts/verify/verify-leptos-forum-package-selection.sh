#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
repo_root=$PWD
source "$repo_root/scripts/build/release-composition-input.sh"
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT

# Keep the rest of the real deployment manifest, including Taxonomy and Blog.
# Fail if the fixture no longer identifies exactly one Forum entry.
awk '/^forum = / { removed++; next } { print } END { if (removed != 1) exit 1 }' \
  modules.toml > "$scratch/without-forum.toml"

graph() {
  cargo tree --locked -p "$1" --no-default-features --features "$2" \
    --edges normal,build --prefix none "${@:3}"
}

check_forum() {
  local scenario=$1 crate=$2 filename=$3
  if grep -q "^$crate v" "$filename"; then
    [[ "$scenario" == restored ]] || { echo "$crate still present after removing Forum" >&2; return 1; }
  else
    [[ "$scenario" == removed ]] || { echo "$crate missing after restoring Forum" >&2; return 1; }
  fi
}

for scenario in removed restored; do
  export RUSTOK_MODULES_MANIFEST="$scratch/without-forum.toml"
  if [[ "$scenario" == restored ]]; then
    export RUSTOK_MODULES_MANIFEST="$repo_root/modules.toml"
  fi
  resolve_release_composition_input
  browser=$(release_composition_features admin)
  server=$(release_composition_features server "$repo_root/apps/server/Cargo.toml")
  case ",$browser," in
    *,ui-forum,*) ui=',ui-forum' ;;
    *) ui='' ;;
  esac
  graph rustok-admin "$browser,pages-inline-edit-launch" --target wasm32-unknown-unknown > "$scratch/browser"
  graph rustok-admin "csr,ui-blog$ui" --target wasm32-unknown-unknown > "$scratch/admin-csr"
  graph rustok-storefront "ssr,ui-blog$ui" > "$scratch/storefront"
  graph rustok-server "$server,pages-inline-edit-assets" > "$scratch/server"
  check_forum "$scenario" rustok-forum-admin "$scratch/browser"
  check_forum "$scenario" rustok-forum-admin "$scratch/admin-csr"
  check_forum "$scenario" rustok-forum-storefront "$scratch/storefront"
  for crate in rustok-forum-admin rustok-forum-storefront; do
    check_forum "$scenario" "$crate" "$scratch/server"
  done
  # Schema history must survive uninstall, but cannot pull back the runtime.
  grep -q '^rustok-forum v' "$scratch/server"
  cargo tree --locked -p rustok-server --no-default-features \
    --features "$server,pages-inline-edit-assets" --edges normal,features \
    -i rustok-forum > "$scratch/owner-features"
  grep -Fq 'rustok-forum feature "migrations"' "$scratch/owner-features"
  if grep -Fq 'rustok-forum feature "server"' "$scratch/owner-features"; then
    [[ "$scenario" == restored ]]
  else
    [[ "$scenario" == removed ]]
  fi
  # Check the registry independently of the dependency graph.
  cargo tree --locked -p rustok-server --no-default-features \
    --features "$server,pages-inline-edit-assets" --edges normal,features \
    -i rustok-distribution > "$scratch/registry"
  if grep -Fq 'rustok-distribution feature "mod-forum"' "$scratch/registry"; then
    [[ "$scenario" == restored ]]
  else
    [[ "$scenario" == removed ]]
  fi
  for dependency in content events media taxonomy; do
    grep -q "^rustok-$dependency v" "$scratch/server"
  done
  grep -q '^rustok-blog-admin v' "$scratch/browser"
  grep -q '^rustok-blog-storefront v' "$scratch/server"
  echo "Forum $scenario: Leptos and server Cargo graphs agree; Blog and Taxonomy remain"
done
