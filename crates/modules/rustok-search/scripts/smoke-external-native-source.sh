#!/usr/bin/env bash
set -euo pipefail

module_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
repo="$(cd -- "$module_root/../../.." && pwd)"
fixture="$module_root/tests/fixtures/external_native_source"
pilot="$(mktemp -d)"
trap 'rm -rf -- "$pilot"' EXIT
mkdir -p "$pilot/data/classifieds-projection/src" "$pilot/supplier/src" "$pilot/probe/src"
cp "$fixture/projection.rs" "$pilot/data/classifieds-projection/src/lib.rs"
cp "$repo/Cargo.lock" "$pilot/data/classifieds-projection/Cargo.lock"
cat > "$pilot/data/classifieds-projection/Cargo.toml" <<TOML
[package]
name = "classifieds-projection"
version = "0.0.0"
edition = "2024"
publish = false

[workspace]

[profile.dev]
debug = 0

[dependencies]
rustok-search-ports = { path = "$module_root/ports" }
chrono = "0.4"
serde_json = "1"
uuid = "1"
TOML

# Resolve and compile the producer alone, with no Cargo patches or host feature
# unification. The exact same package is then linked into the embedded probe.
cd -- "$repo"
producer="$pilot/data/classifieds-projection/Cargo.toml"
cargo tree --manifest-path "$producer" --edges normal --prefix none > "$pilot/producer-tree.txt"
if grep -E '^(rustok-(core|api|search|search-embedded|ui-i18n)|sea-orm(-migration)?|sqlx(-[^ ]+)?|fluent-(bundle|syntax)) v' "$pilot/producer-tree.txt"; then
    echo 'The independent projection producer links a host dependency.' >&2
    exit 1
fi
cargo test --locked --manifest-path "$producer"
if [[ "${1:-}" == "--data-only" ]]; then
    exit 0
fi

cp "$repo/Cargo.lock" "$pilot/Cargo.lock"
cp "$fixture/supplier.rs" "$pilot/supplier/src/lib.rs"
cp "$fixture/host.rs" "$pilot/probe/src/main.rs"

cat > "$pilot/Cargo.toml" <<TOML
[workspace]
members = ["supplier", "probe"]
exclude = ["data/classifieds-projection"]
resolver = "3"

[profile.dev]
debug = 0

# Path dependencies do not inherit the platform workspace's Cargo patches.
[patch.crates-io]
fluent-bundle = { path = "$repo/crates/utils/fluent-bundle-vendored" }
fluent-syntax = { path = "$repo/crates/utils/fluent-syntax-vendored" }
TOML

cat > "$pilot/supplier/Cargo.toml" <<TOML
[package]
name = "third-party-classifieds"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
classifieds-projection = { path = "../data/classifieds-projection" }
rustok-search-ports = { path = "$module_root/ports" }
rustok-search-embedded = { path = "$module_root/embedded" }
rustok-core = { path = "$repo/crates/libs/rustok-core" }
rustok-api = { path = "$repo/crates/libs/rustok-api", features = ["server"] }
chrono = "0.4"
serde_json = "1"
async-trait = "0.1"
sea-orm = { version = "2", default-features = false }
sea-orm-migration = { version = "2", default-features = false }
uuid = "1"
TOML

cat > "$pilot/probe/Cargo.toml" <<TOML
[package]
name = "search-native-host-probe"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
third-party-classifieds = { path = "../supplier" }
rustok-core = { path = "$repo/crates/libs/rustok-core" }
rustok-search = { path = "$module_root" }
rustok-events = { path = "$repo/crates/libs/rustok-events" }
rustok-api = { path = "$repo/crates/libs/rustok-api", features = ["server"] }
rustok-channel-ports = { path = "$repo/crates/modules/rustok-channel/ports" }
async-trait = "0.1"
serde_json = "1"
uuid = { version = "1", features = ["v4"] }
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }
sea-orm-migration = { version = "2", default-features = false }
sea-orm = { version = "2", default-features = false, features = ["mock"] }
TOML

# Run from the RusToK checkout to use its toolchain. The external workspace
# adds two packages to the copied lock before building from that resolution.
cd -- "$repo"
cargo tree --manifest-path "$pilot/Cargo.toml" -p third-party-classifieds \
    --edges normal --prefix none > "$pilot/supplier-tree.txt"
if grep -q '^rustok-search v' "$pilot/supplier-tree.txt"; then
    echo 'The external supplier unexpectedly links the Search engine.' >&2
    exit 1
fi
cargo run --locked --manifest-path "$pilot/Cargo.toml" -p search-native-host-probe -- "$@"
