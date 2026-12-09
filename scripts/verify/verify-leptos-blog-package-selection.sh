#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

for surface in admin storefront; do
  host="rustok-$surface"
  ui="rustok-blog-$surface"
  without=$(cargo tree --locked -p "$host" --no-default-features --features ssr --edges normal,build --prefix none)
  with=$(cargo tree --locked -p "$host" --no-default-features --features ssr,ui-blog --edges normal,build --prefix none)
  default=$(cargo tree --locked -p "$host" --edges normal,build --prefix none)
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
without=$(cargo tree --locked -p rustok-server --no-default-features --features "$embedded" --edges normal,build --prefix none)
with=$(cargo tree --locked -p rustok-server --no-default-features --features "$embedded,mod-blog" --edges normal,build --prefix none)
for ui in rustok-blog-admin rustok-blog-storefront; do
  if grep -q "^$ui v" <<< "$without"; then
    echo "Embedded $ui is still a dependency without mod-blog" >&2
    exit 1
  fi
  grep -q "^$ui v" <<< "$with"
done
echo 'Embedded Leptos: mod-blog selects both Blog UI packages'

# Rehearse the same feature resolver the release builders use. Neither
# snapshot changes the checkout or runtime state.
repo_root=$PWD
source "$repo_root/scripts/build/release-composition-input.sh"
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
# The installer prunes the derived connector with Blog and does not
# restore tenant defaults when it puts the native packages back.
write_snapshot() {
  awk -v remove_blog="$1" '
    /^blog = / { blog++; if (remove_blog) next }
    /^ai_blog_connector = / { connector++; if (remove_blog) next }
    /^default_enabled = / {
      for (i = 1; i <= 2; i++) {
        value = sprintf("%c%s%c", 34, (i == 1 ? "blog" : "ai_blog_connector"), 34)
        sub(value "[[:space:]]*,[[:space:]]*", "") ||
          sub(",[[:space:]]*" value, "") ||
          sub(value, "")
      }
    }
    { print }
    END { if (blog != 1 || connector != 1) exit 1 }
  ' modules.toml
}
write_snapshot 1 > "$scratch/without-blog.toml"
write_snapshot 0 > "$scratch/restored.toml"
diff -u <(grep '^default_enabled = ' "$scratch/without-blog.toml") \
  <(grep '^default_enabled = ' "$scratch/restored.toml")
if grep -Eq '"(blog|ai_blog_connector)"' <(grep '^default_enabled = ' "$scratch/restored.toml"); then
  echo "Restoring the connector must not create tenant default intent" >&2
  exit 1
fi

for variant in without-blog restored; do
  export RUSTOK_MODULES_MANIFEST="$scratch/$variant.toml"
  resolve_release_composition_input
  browser_features=$(release_composition_features admin)
  server_features=$(release_composition_features server "$repo_root/apps/server/Cargo.toml")
  browser_graph=$(cargo tree --locked -p rustok-admin --target wasm32-unknown-unknown \
    --no-default-features --features "$browser_features,pages-inline-edit-launch" --edges normal,build --prefix none)
  server_graph=$(cargo tree --locked -p rustok-server \
    --no-default-features --features "$server_features,pages-inline-edit-assets" --edges normal,build --prefix none)
  if [[ "$variant" == restored ]]; then
    grep -q '^rustok-blog-admin v' <<< "$browser_graph"
    grep -q '^rustok-blog-admin v' <<< "$server_graph"
    grep -q '^rustok-blog-storefront v' <<< "$server_graph"
    grep -q '^rustok-ai-blog-connector v' <<< "$server_graph"
  else
    if grep -q '^rustok-blog-admin v' <<< "$browser_graph" ||
      grep -Eq '^rustok-(blog-(admin|storefront)|ai-blog-connector) v' <<< "$server_graph"; then
      echo "Release resolver retained Blog UI or its AI connector after uninstall" >&2
      exit 1
    fi
  fi
  # Neither the installer schema inventory nor unrelated consumers vanish.
  for dependency in blog ai content events taxonomy channel forum; do
    grep -q "^rustok-$dependency v" <<< "$server_graph"
  done
  blog_features=$(cargo tree --locked -p rustok-server --no-default-features \
    --features "$server_features,pages-inline-edit-assets" --edges normal,features -i rustok-blog)
  grep -Fq 'rustok-blog feature "migrations"' <<< "$blog_features"
  if grep -Fq 'rustok-blog feature "server"' <<< "$blog_features"; then
    [[ "$variant" == restored ]]
  else
    [[ "$variant" == without-blog ]]
  fi
  ai_features=$(cargo tree --locked -p rustok-server --no-default-features \
    --features "$server_features,pages-inline-edit-assets" --edges normal,features -i rustok-ai)
  if grep -Fq 'rustok-ai feature "mod-blog"' <<< "$ai_features"; then
    echo "The AI owner must not select Blog directly" >&2
    exit 1
  fi
  distribution_features=$(cargo tree --locked -p rustok-server --no-default-features \
    --features "$server_features,pages-inline-edit-assets" --edges normal,features -i rustok-distribution)
  grep -Fq 'rustok-distribution feature "mod-ai"' <<< "$distribution_features"
  if grep -Fq 'rustok-distribution feature "mod-ai_blog_connector"' <<< "$distribution_features"; then
    [[ "$variant" == restored ]]
  else
    [[ "$variant" == without-blog ]]
  fi
  ai_ui_features=$(cargo tree --locked -p rustok-admin --target wasm32-unknown-unknown \
    --no-default-features --features "$browser_features,pages-inline-edit-launch" \
    --edges normal,features -i rustok-ai-admin)
  if grep -Fq 'rustok-ai-admin feature "blog-drafts"' <<< "$ai_ui_features"; then
    [[ "$variant" == restored ]]
  else
    [[ "$variant" == without-blog ]]
  fi
  # The Pages release surface stays selected regardless of Blog.
  grep -q '^rustok-pages-admin v' <<< "$browser_graph"
  echo "Release feature resolver: $variant verified for the embedded browser and server"
done

export RUSTOK_MODULES_MANIFEST="$scratch/missing.toml"
if resolve_release_composition_input >/dev/null 2>&1; then
  echo "Missing release snapshot unexpectedly fell back to the default" >&2
  exit 1
fi

export RUSTOK_MODULES_MANIFEST="$scratch/without-blog.toml"
pinned=$(sha256sum < "$RUSTOK_MODULES_MANIFEST")
export RUSTOK_MODULES_MANIFEST_SHA256="${pinned%% *}"
stage_release_composition_input "$scratch/staged.toml"
cmp "$scratch/without-blog.toml" "$RUSTOK_MODULES_MANIFEST"
# A different well-formed manifest must not survive the candidate digest.
export RUSTOK_MODULES_MANIFEST="$repo_root/modules.toml"
if stage_release_composition_input "$scratch/rejected.toml" >/dev/null 2>&1; then
  echo "Release builder accepted a different manifest for the same candidate SHA-256" >&2
  exit 1
fi
unset RUSTOK_MODULES_MANIFEST
if stage_release_composition_input "$scratch/rejected.toml" >/dev/null 2>&1; then
  echo "Candidate digest accepted without an explicit snapshot" >&2
  exit 1
fi
echo 'Release composition digest rejects substitution and missing explicit input'
