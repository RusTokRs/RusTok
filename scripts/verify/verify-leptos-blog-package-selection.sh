#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

for surface in admin storefront; do
  host="rustok-$surface"
  ui="rustok-blog-$surface"
  without=$(cargo tree --locked -p "$host" --no-default-features --features ssr --edges normal --prefix none)
  with=$(cargo tree --locked -p "$host" --no-default-features --features ssr,ui-blog --edges normal --prefix none)
  default=$(cargo tree --locked -p "$host" --edges normal --prefix none)
  if grep -q "^$ui v" <<< "$without"; then
    echo "$ui is still a dependency without ui-blog" >&2
    exit 1
  fi
  grep -q "^$ui v" <<< "$with"
  grep -q "^$ui v" <<< "$default"
  grep -q '^rustok-auth-ui v' <<< "$without"
  echo "$host: Blog UI omitted without ui-blog and present on explicit restore/default"
done

embedded=embed-admin,embed-storefront
without=$(cargo tree --locked -p rustok-server --no-default-features --features "$embedded" --edges normal --prefix none)
with=$(cargo tree --locked -p rustok-server --no-default-features --features "$embedded,mod-blog" --edges normal --prefix none)
for ui in rustok-blog-admin rustok-blog-storefront; do
  if grep -q "^$ui v" <<< "$without"; then
    echo "Embedded $ui is still a dependency without mod-blog" >&2
    exit 1
  fi
  grep -q "^$ui v" <<< "$with"
done
echo 'Embedded Leptos: mod-blog selects both Blog UI packages'
