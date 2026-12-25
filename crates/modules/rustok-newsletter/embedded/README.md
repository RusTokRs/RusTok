# rustok-newsletter-embedded

Native-only discovery and registration of campaign and source factories using
existing host runtime context and typed module extensions. The selected host
binds the owner identity to its real registration hook. Duplicate source slugs
remain rejected. No Newsletter runtime is linked.

All campaign, content, request and response contracts live in the portable
[`rustok-newsletter-ports`](../ports/README.md) package. This support package is
not a module and must not enter the portable ports dependency graph. Verify an
independent source with `cargo test --locked -p rustok-newsletter-embedded
--test native_source`.
