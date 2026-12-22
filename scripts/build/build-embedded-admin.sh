#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: build-embedded-admin.sh [--tool-root DIR] [--target-dir DIR] [--public-url /path/] [--pages-inline-edit-launch] [--skip-tool-install] [--offline]
       build-embedded-admin.sh --hydrate --offline --wasm-bindgen FILE --wasm-opt FILE --wasm-opt-sha256 HEX [--target-dir DIR]
USAGE
}

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
tool_root="$repo_root/.tools/trunk-0.21.14"
target_dir="${CARGO_TARGET_DIR:-$repo_root/target}"
public_url="/admin/"
pages_inline_edit_launch=0
skip_tool_install=0
offline=0
hydrate=0
wasm_bindgen=""
wasm_opt=""
wasm_opt_sha256=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --tool-root)
      [[ $# -ge 2 ]] || { usage >&2; exit 2; }
      tool_root=$2
      shift 2
      ;;
    --target-dir)
      [[ $# -ge 2 ]] || { usage >&2; exit 2; }
      target_dir=$2
      shift 2
      ;;
    --public-url)
      [[ $# -ge 2 ]] || { usage >&2; exit 2; }
      public_url=$2
      shift 2
      ;;
    --pages-inline-edit-launch)
      pages_inline_edit_launch=1
      shift
      ;;
    --skip-tool-install)
      skip_tool_install=1
      shift
      ;;
    --offline)
      offline=1
      shift
      ;;
    --hydrate)
      hydrate=1
      shift
      ;;
    --wasm-bindgen)
      [[ $# -ge 2 ]] || { usage >&2; exit 2; }
      wasm_bindgen=$2
      shift 2
      ;;
    --wasm-opt)
      [[ $# -ge 2 ]] || { usage >&2; exit 2; }
      wasm_opt=$2
      shift 2
      ;;
    --wasm-opt-sha256)
      [[ $# -ge 2 ]] || { usage >&2; exit 2; }
      wasm_opt_sha256=$2
      shift 2
      ;;
    --help|-h)
      usage
      exit 0
      ;;
    *)
      echo "unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

[[ "$public_url" =~ ^/([A-Za-z0-9._-]+/)*$ ]] || {
  echo "--public-url must be / or a canonical absolute path ending in /" >&2
  exit 2
}

if [[ $hydrate -eq 1 ]]; then
  if [[ $offline -ne 1 || $pages_inline_edit_launch -ne 0 || "$public_url" != "/admin/" ||
        ! -x "$wasm_bindgen" || ! -x "$wasm_opt" || ! "$wasm_opt_sha256" =~ ^[0-9a-f]{64}$ ]]; then
    echo "Opt-in hydration requires offline mode, /admin/, explicit preinstalled tools and a wasm-opt SHA-256; Pages inline launch is a separate profile" >&2
    exit 2
  fi
  if [[ "$(sha256sum < "$wasm_opt")" != "$wasm_opt_sha256  -" ]]; then
    echo "wasm-opt does not match the reviewed SHA-256" >&2
    exit 2
  fi
elif [[ -n "$wasm_bindgen$wasm_opt$wasm_opt_sha256" ]]; then
  echo "Explicit WASM tools require --hydrate" >&2
  exit 2
fi

source "$repo_root/scripts/build/release-composition-input.sh"
if [[ $offline -eq 1 ]]; then
  if [[ ! -v RUSTOK_MODULES_MANIFEST || ! -v RUSTOK_MODULES_MANIFEST_SHA256 ]]; then
    echo "Offline Admin build requires an explicit snapshot and SHA-256" >&2
    exit 2
  fi
  skip_tool_install=1
  export CARGO_NET_OFFLINE=true
  export npm_config_offline=true
  cargo_lock=$(sha256sum < "$repo_root/Cargo.lock")
  npm_lock=$(sha256sum < "$repo_root/apps/admin/package-lock.json")
fi
if [[ -v RUSTOK_MODULES_MANIFEST_SHA256 ]]; then
  composition_dir=$(mktemp -d)
  trap 'rm -rf -- "$composition_dir"' EXIT
  stage_release_composition_input "$composition_dir/modules.toml"
else
  resolve_release_composition_input
fi
if [[ $hydrate -eq 1 ]]; then
  target_dir=$(mkdir -p "$target_dir" && cd "$target_dir" && pwd)
  export CARGO_TARGET_DIR="$target_dir"
  admin_features=$(release_composition_features admin-hydrate)
  wasm_libdir=$(rustc --print target-libdir --target wasm32-unknown-unknown)
  if ! compgen -G "$wasm_libdir/libstd-*.rlib" > /dev/null; then
    echo "Offline Admin build requires the preinstalled wasm32-unknown-unknown Rust standard library" >&2
    exit 1
  fi
  # This path compiles the library directly, without Trunk's separate
  # metadata resolver. Resolve only the actual locked WASM build below;
  # full-workspace metadata would unnecessarily require host/Android caches.
  cargo metadata --locked --offline --no-deps --format-version 1 \
    --manifest-path "$repo_root/apps/admin/Cargo.toml" > /dev/null
  npm ci --prefix "$repo_root/apps/admin" --offline --ignore-scripts --no-audit --no-fund
  (
    cd "$repo_root"
    env -u RUSTOK_PAGES_INLINE_EDIT_ADMIN_SAME_ORIGIN \
      RUSTOK_ADMIN_ROUTE_BASE=/admin/ \
      cargo build --release --offline --locked -p rustok-admin --lib \
        --target wasm32-unknown-unknown --no-default-features --features "$admin_features"
  )
  python3 "$repo_root/scripts/build/pack-embedded-admin-hydration.py" \
    --workspace "$repo_root" --target-dir "$target_dir" \
    --wasm-bindgen "$wasm_bindgen" --wasm-opt "$wasm_opt" --wasm-opt-sha256 "$wasm_opt_sha256"
  if [[ "$(sha256sum < "$repo_root/Cargo.lock")" != "$cargo_lock" ||
        "$(sha256sum < "$repo_root/apps/admin/package-lock.json")" != "$npm_lock" ]]; then
    echo "Offline Admin build changed a reviewed dependency lock" >&2
    exit 1
  fi
  exit 0
fi

admin_features=$(release_composition_features admin)

tool_root=$(mkdir -p "$tool_root" && cd "$tool_root" && pwd)
target_dir=$(mkdir -p "$target_dir" && cd "$target_dir" && pwd)
trunk="$tool_root/bin/trunk"

if [[ $skip_tool_install -eq 0 ]]; then
  CARGO_TARGET_DIR="$tool_root/target" \
    cargo install trunk --version "=0.21.14" --locked --root "$tool_root"
fi
[[ -x "$trunk" ]] || {
  echo "exact Trunk binary is missing: $trunk" >&2
  exit 1
}
[[ "$($trunk --version)" == "trunk 0.21.14" ]] || {
  echo "unexpected Trunk version: $($trunk --version)" >&2
  exit 1
}

if [[ $offline -eq 1 ]]; then
  wasm_libdir=$(rustc --print target-libdir --target wasm32-unknown-unknown)
  if ! compgen -G "$wasm_libdir/libstd-*.rlib" > /dev/null; then
    echo "Offline Admin build requires the preinstalled wasm32-unknown-unknown Rust standard library" >&2
    exit 1
  fi
  # Trunk 0.21.14 probes metadata separately from its frozen build command.
  # Reject a stale workspace lock before Trunk can resolve anything.
  cargo metadata --locked --offline --format-version 1 \
    --manifest-path "$repo_root/apps/admin/Cargo.toml" > /dev/null
  npm ci --prefix "$repo_root/apps/admin" --offline --ignore-scripts --no-audit --no-fund
else
  rustup target add wasm32-unknown-unknown
  npm ci --prefix "$repo_root/apps/admin" --no-audit --no-fund
fi
rm -rf "$repo_root/apps/admin/dist"

trunk_args=(
  build
  --release
  --no-default-features
  --features "$admin_features"
)
trunk_env=(env -u RUSTOK_PAGES_INLINE_EDIT_ADMIN_SAME_ORIGIN)
if [[ $pages_inline_edit_launch -eq 1 ]]; then
  trunk_args=(
    build
    --release
    --no-default-features
    --features "$admin_features,pages-inline-edit-launch"
  )
  trunk_env=(env RUSTOK_PAGES_INLINE_EDIT_ADMIN_SAME_ORIGIN=true)
fi

if [[ $offline -eq 1 ]]; then
  trunk_args+=(--offline=true --frozen=true --skip-version-check)
fi

(
  cd "$repo_root/apps/admin"
  "${trunk_env[@]}" \
    CARGO_TARGET_DIR="$target_dir" \
    RUSTOK_ADMIN_ROUTE_BASE="$public_url" \
    TRUNK_BUILD_PUBLIC_URL="$public_url" \
    TRUNK_BUILD_LOCKED="true" \
    "$trunk" "${trunk_args[@]}"
)

index="$repo_root/apps/admin/dist/index.html"
css="$repo_root/apps/admin/dist/output.css"
[[ -s "$index" ]] || { echo "embedded admin index is missing" >&2; exit 1; }
[[ -s "$css" ]] || { echo "embedded admin stylesheet is missing" >&2; exit 1; }
grep -Fq '<title>RusToK Admin</title>' "$index" || {
  echo "embedded admin title marker is missing" >&2
  exit 1
}
grep -Fq 'href="output.css"' "$repo_root/apps/admin/index.html" || {
  echo "admin source stylesheet must remain mount-relative" >&2
  exit 1
}
if [[ "$public_url" != "/" ]]; then
  if grep -Eq '(src|href)="/(rustok-admin|snippets|output\.css)' "$index"; then
    echo "embedded admin output contains a root-mounted asset URL" >&2
    exit 1
  fi
  grep -Fq "$public_url" "$index" || {
    echo "embedded admin output does not contain public URL $public_url" >&2
    exit 1
  }
fi

if [[ $offline -eq 1 ]] &&
  [[ "$(sha256sum < "$repo_root/Cargo.lock")" != "$cargo_lock" ||
     "$(sha256sum < "$repo_root/apps/admin/package-lock.json")" != "$npm_lock" ]]; then
  echo "Offline Admin build changed a reviewed dependency lock" >&2
  exit 1
fi

mode="standard"
if [[ $pages_inline_edit_launch -eq 1 ]]; then
  mode="pages-inline-edit-launch"
fi
echo "✔ built deterministic admin assets for $public_url with Trunk 0.21.14 ($mode)"
