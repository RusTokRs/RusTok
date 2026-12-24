#!/usr/bin/env bash
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
export CLIPPY_CONF_DIR="$root/scripts/ci/clippy-review"

# Preserve the ordinary strict lint policy. Only the selected expanded
# diagnostics are explicit review warnings until representative findings
# have been triaged. Compiler errors and all other deny lints still fail.
# Include the opt-in Clippy-owned shapes retired from Doctor's native
# scanner; independent scheduled coverage is part of that ownership.
cargo clippy --locked --workspace --all-targets --all-features --no-deps -- \
  -D warnings \
  --force-warn clippy::too_many_arguments \
  --force-warn clippy::result_large_err \
  --force-warn clippy::large_enum_variant \
  --force-warn clippy::type_complexity \
  --force-warn clippy::enum_variant_names \
  --force-warn clippy::cast_possible_truncation \
  --force-warn clippy::cast_possible_wrap \
  --force-warn clippy::cast_sign_loss \
  --force-warn clippy::cast_precision_loss \
  --force-warn clippy::fallible_impl_from \
  --force-warn clippy::large_futures \
  --force-warn clippy::mem_forget \
  --force-warn clippy::undocumented_unsafe_blocks \
  --force-warn clippy::map_err_ignore \
  --force-warn clippy::format_push_string \
  --force-warn clippy::mutex_atomic \
  --force-warn clippy::mutex_integer \
  --force-warn clippy::or_fun_call \
  --force-warn clippy::needless_collect
