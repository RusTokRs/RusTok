#!/usr/bin/env bash
# Check offline build wiring without fetching toolchains or building the workspace.
set -euo pipefail
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
fixture=$(mktemp -d)
trap 'rm -rf -- "$fixture"' EXIT
mkdir -p "$fixture/scripts/build" "$fixture/apps/admin" "$fixture/bin" "$fixture/wasm"
cp "$repo_root/scripts/build/"{build-embedded-admin,release-composition-input}.sh "$fixture/scripts/build/"
printf 'candidate modules\n' > "$fixture/snapshot.toml"
printf 'wrong defaults\n' > "$fixture/modules.toml"
printf 'lock\n' > "$fixture/Cargo.lock"
printf 'npm lock\n' > "$fixture/apps/admin/package-lock.json"
printf '<link rel="stylesheet" href="output.css">\n' > "$fixture/apps/admin/index.html"
touch "$fixture/wasm/libstd-test.rlib"
export FIXTURE_DIR="$fixture" PATH="$fixture/bin:$PATH"

cat > "$fixture/bin/cargo" <<'TOOL'
#!/usr/bin/env bash
set -euo pipefail
test "$CARGO_NET_OFFLINE" = true
case "$1" in
  run) grep -Fxq 'candidate modules' "$RUSTOK_MODULES_MANIFEST"; printf 'hydrate,ui-blog,ui-forum\n';;
  metadata) test "$2:$3" = "--locked:--offline";;
  *) exit 91 ;;
esac
TOOL
cat > "$fixture/bin/rustc" <<'TOOL'
#!/usr/bin/env bash
set -euo pipefail
test "$*" = "--print target-libdir --target wasm32-unknown-unknown"
printf '%s/wasm\n' "$FIXTURE_DIR"
TOOL
cat > "$fixture/bin/rustup" <<'TOOL'
#!/bin/sh
exit 92
TOOL
cat > "$fixture/bin/npm" <<'TOOL'
#!/usr/bin/env bash
set -euo pipefail
test "$npm_config_offline" = true
test "$*" = "ci --prefix $FIXTURE_DIR/apps/admin --offline --ignore-scripts --no-audit --no-fund"
TOOL
cat > "$fixture/bin/trunk" <<'TOOL'
#!/usr/bin/env bash
set -euo pipefail
if [[ "$*" == --version ]]; then
  echo "trunk 0.21.14"
  exit 0
fi
test "$*" = "build --release --no-default-features --features hydrate,ui-blog,ui-forum --offline=true --frozen=true --skip-version-check"
grep -Fxq 'candidate modules' "$RUSTOK_MODULES_MANIFEST"
mkdir -p dist
printf '<title>RusToK Admin</title><script src="/admin/test.js"></script>\n' > dist/index.html
printf 'body{}' > dist/output.css
if [[ "${DRIFT_LOCK:-}" == yes ]]; then
  echo drift >> "$FIXTURE_DIR/apps/admin/package-lock.json"
fi
TOOL
chmod +x "$fixture/bin/"*

run_build() {
  bash "$fixture/scripts/build/build-embedded-admin.sh" --offline --tool-root "$fixture" --target-dir "$fixture/target"
}
export RUSTOK_MODULES_MANIFEST="$fixture/snapshot.toml"
unset RUSTOK_MODULES_MANIFEST_SHA256
if run_build >"$fixture/log" 2>&1; then echo "Missing digest was accepted" >&2; exit 1; fi
grep -Fq 'requires an explicit snapshot and SHA-256' "$fixture/log"
export RUSTOK_MODULES_MANIFEST_SHA256
RUSTOK_MODULES_MANIFEST_SHA256=$(printf '%064d' 0)
if run_build >"$fixture/log" 2>&1; then echo "Wrong digest was accepted" >&2; exit 1; fi
grep -Fq 'does not match the candidate SHA-256' "$fixture/log"
RUSTOK_MODULES_MANIFEST_SHA256=$(sha256sum < "$fixture/snapshot.toml")
RUSTOK_MODULES_MANIFEST_SHA256=${RUSTOK_MODULES_MANIFEST_SHA256%% *}
run_build
if DRIFT_LOCK=yes run_build >"$fixture/log" 2>&1; then echo "Modified dependency lock was accepted" >&2; exit 1; fi
grep -Fq 'changed a reviewed dependency lock' "$fixture/log"
echo 'Offline embedded Admin contract passed: exact snapshot, locked offline tools, lock drift rejection'
