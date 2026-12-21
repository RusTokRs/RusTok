#!/usr/bin/env bash
# Build the supplier outside the platform workspace using a frozen checkout.
set -euo pipefail

here=$(cd -- "$(dirname -- "$0")" && pwd)
root=$(git -C "$here" rev-parse --show-toplevel)
pin=160f382c7e72d8fdc39fd8e363c808facfe89679
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/platform" "$scratch/supplier"
git -C "$root" archive "$pin" | tar -xf - -C "$scratch/platform"
cp "$here/Cargo.toml.in" "$scratch/supplier/Cargo.toml"
cp -R "$here/src" "$scratch/supplier/"
cp "$scratch/platform/Cargo.lock" "$scratch/supplier/Cargo.lock"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-"$root/target"}"
cd "$scratch/supplier"

# Resolve the standalone lockfile from the platform's pinned dependency set.
cargo tree --offline -e normal,build --prefix none > "$scratch/graph"
for patch in fluent-bundle fluent-syntax; do
    grep -F "$scratch/platform/crates/utils/$patch-vendored)" "$scratch/graph" >/dev/null
done
grep -q '^rustok-index-ports v' "$scratch/graph"
if grep -E '^(rustok-index|rustok-core|rustok-runtime|rustok-distribution|rustok-server|sea-orm[^ ]*|sqlx[^ ]*|tokio-postgres|postgres)( |$)' "$scratch/graph"; then
    echo "The portable supplier resolved a host or database dependency." >&2
    exit 1
fi

git init -q
git add Cargo.toml Cargo.lock src
GIT_AUTHOR_DATE=2026-12-21T00:00:00Z GIT_COMMITTER_DATE=2026-12-21T00:00:00Z \
    git -c user.name='Index fixture' -c user.email='fixture@example.invalid' \
        -c commit.gpgsign=false -c core.hooksPath=/dev/null commit -qm 'Pin native offer supplier fixture'
printf 'Platform revision: %s\nSupplier fixture revision: %s\n' "$pin" "$(git rev-parse HEAD)"

cargo test --locked --offline
test -z "$(git status --porcelain)"
