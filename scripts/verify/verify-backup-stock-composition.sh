#!/usr/bin/env bash
# Focused Backup owner acceptance. Invoke in a dedicated CI job with independent
# disposable PostgreSQL 16 services on loopback 5432 and 5433. Never run on a
# deployed installation. This script does not publish or execute target migrations.
set -euo pipefail

[[ "${CI:-}" == true && -n "${GITHUB_SHA:-}" && -n "${RUNNER_TEMP:-}" ]]
root="$(git rev-parse --show-toplevel)"
cd "$root"
[[ "$(git rev-parse HEAD)" == "$GITHUB_SHA" ]]
[[ -z "$(git status --porcelain=v1 --untracked-files=all)" ]]
umask 077
evidence="$(mktemp -d "$RUNNER_TEMP/backup-stock-composition.XXXXXXXX")"
target_dir="$root/target/backup-stock-composition"
export CARGO_TERM_COLOR=never CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0

for case in \
  migrations::source_inputs::discovery::tests::observes_only_selected_cli_dep_info \
  migrations::source_inputs::discovery::tests::standard_binding_requires_real_compiled_owner_source \
  migrations::source_inputs::observed::tests::rejects_mismatched_observation_and_authority \
  migrations::source_inputs::observed::tests::refuses_changed_compiler_observed_source_bytes; do
  cargo test --locked --target-dir "$target_dir" -p xtask --bin xtask "$case" -- --exact | tee "$evidence/xtask-test.log"
  grep -Fq 'test result: ok. 1 passed; 0 failed;' "$evidence/xtask-test.log"
done
cargo build --locked --target-dir "$target_dir" -p xtask --bin xtask
xtask="$target_dir/debug/xtask"

# Build the CLI and the migration executable together, so the selected package
# features are shared. Record each executable's source evidence before the next
# selection can overwrite the build outputs; preserve the migration executables.
cargo build --locked --target-dir "$target_dir" --no-default-features \
  -p rustok-cli -p rustok-migrations --features rustok-migrations/composition-base \
  --bin rustok-cli --bin rustok-migrate
"$xtask" migrations bind-observed-inventory --commit "$GITHUB_SHA" \
  --cli "$target_dir/debug/rustok-cli" > "$evidence/core-source.json"
cp "$target_dir/debug/rustok-migrate" "$evidence/core-migrator"
cargo build --locked --target-dir "$target_dir" --no-default-features \
  -p rustok-cli -p rustok-migrations \
  --features rustok-cli/digital-case,rustok-migrations/composition-base \
  --bin rustok-cli --bin rustok-migrate
"$xtask" migrations bind-observed-inventory --commit "$GITHUB_SHA" \
  --cli "$target_dir/debug/rustok-cli" > "$evidence/digital-source.json"
cp "$target_dir/debug/rustok-migrate" "$evidence/digital-migrator"

export RUSTOK_BACKUP_STOCK_CI=1
export RUSTOK_BACKUP_STOCK_CORE_REPORT="$evidence/core-source.json"
export RUSTOK_BACKUP_STOCK_DIGITAL_REPORT="$evidence/digital-source.json"
export RUSTOK_BACKUP_STOCK_CORE_MIGRATOR="$evidence/core-migrator"
export RUSTOK_BACKUP_STOCK_DIGITAL_MIGRATOR="$evidence/digital-migrator"
cargo test --locked --target-dir "$target_dir" -p rustok-backup-archive --test forward_roundtrip \
  stock_core_archive_imports_and_reviews_on_digital_case -- --ignored --exact --nocapture \
  | tee "$evidence/stock-roundtrip.log"
grep -Fq 'test result: ok. 1 passed; 0 failed;' "$evidence/stock-roundtrip.log"
# Only the bounded redacted result is a candidate for CI evidence. Do not upload
# executable artifacts or source reports (paths and build metadata).
python3 - "$evidence/stock-roundtrip.log" "$RUNNER_TEMP/backup-stock-evidence.json" <<'PY'
import json, os, sys
from pathlib import Path
lines = Path(sys.argv[1]).read_text().splitlines()
rows = [json.loads(line.removeprefix("stock-backup-roundtrip: ")) for line in lines
        if line.startswith("stock-backup-roundtrip: ")]
assert len(rows) == 1
result = rows[0]
assert result["scope"] == "actual-core-to-digital-case-import-and-linked-review"
assert result["revision"] == os.environ["GITHUB_SHA"]
for field in ("captured_migrations", "pending_migrations", "object_bytes"):
    assert type(result[field]) is int and result[field] > 0
for field in ("post_capture_source_data_preserved", "captured_journal_preserved", "linked_review_matches_receipt"):
    assert result[field] is True
for field in ("migration_authorized", "serving_authorized"):
    assert result[field] is False
with Path(sys.argv[2]).open("x") as output:
    json.dump(result, output, indent=2)
    output.write("\n")
PY
