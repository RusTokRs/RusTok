#!/usr/bin/env bash
# Shared adapter for the native release builders. repo_root is set by the caller.

resolve_release_composition_input() {
  local modules_manifest="${RUSTOK_MODULES_MANIFEST-$repo_root/modules.toml}"
  if [[ -z "$modules_manifest" ]]; then
    echo "RUSTOK_MODULES_MANIFEST must name a modules.toml snapshot" >&2
    return 2
  fi
  if [[ "$modules_manifest" != /* ]]; then
    modules_manifest="$repo_root/$modules_manifest"
  fi
  if [[ ! -f "$modules_manifest" || ! -r "$modules_manifest" ]]; then
    echo "Release composition snapshot is missing or unreadable: $modules_manifest" >&2
    return 2
  fi
  export RUSTOK_MODULES_MANIFEST="$modules_manifest"
}

release_composition_features() {
  (
    cd "$repo_root"
    cargo run --locked --quiet -p rustok-manifest --bin rustok-release-composition -- \
      "$1" "$RUSTOK_MODULES_MANIFEST" "${@:2}"
  )
}

stage_release_composition_input() {
  local destination=$1 actual
  if [[ -v RUSTOK_MODULES_MANIFEST_SHA256 ]]; then
    if [[ ! -v RUSTOK_MODULES_MANIFEST || ! "$RUSTOK_MODULES_MANIFEST_SHA256" =~ ^[0-9a-f]{64}$ ]]; then
      echo "A release manifest digest requires an explicit snapshot and a lowercase SHA-256" >&2
      return 2
    fi
  fi
  resolve_release_composition_input || return
  cp -- "$RUSTOK_MODULES_MANIFEST" "$destination" || return
  if [[ -v RUSTOK_MODULES_MANIFEST_SHA256 ]]; then
    actual=$(sha256sum < "$destination") || return
    if [[ "${actual%% *}" != "$RUSTOK_MODULES_MANIFEST_SHA256" ]]; then
      echo "Release composition snapshot does not match the candidate SHA-256" >&2
      return 2
    fi
  fi
  export RUSTOK_MODULES_MANIFEST="$destination"
}
