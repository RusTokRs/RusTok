# rustok-distribution documentation

## Native Cart dependency composition

`mod-cart` selects Tax, Region and Fulfillment through their respective module features. Tax has an ordinary optional registry identity and no migrations; it is not registered when its feature is absent. The native package/registry graph is distinct from individual physical/digital checkout rules. Source regressions remain unrun.

## Optional registry selection

Social Graph is registered only under `mod-social_graph`, which `mod-profiles` and the matching server feature select. `mod-flex` owns the direct optional Flex dependency and registration; `mod-docs` selects it. `mod-forum` includes its declared Media dependency, not Page Builder. The optional builder integration remains governed by the Forum consumer contract. These changes do not eliminate all transitive domain or host dependencies: Flex and other owners can still be linked by their consumers. Feature-specific registry regressions are authored, not executed.

## Scope

This support crate is the selected-distribution module registry owner. It has
no UI surface and no FFA/FBA boundary of its own.

`build_runtime_extensions(...)` combines module-owned contributions with
explicitly selected cross-module bridges. The `ai-translation` feature is a
composition feature, not a module slug: it requires `mod-ai` and
`mod-translation` and publishes a Translation-owned lazy factory without
placing AI/Translation imports in the server host. The production server
profile selects this bridge only when AI is present in the deployment manifest.
Translation is registered unconditionally as Core; its existing feature enables
runtime work support, independently of whether the optional AI bridge is selected. Composition evidence verifies the fail-closed
deployment state: without the result keyring, the factory resolves to no
machine provider and manual Translation workflows remain available.

The `mod-product` profile builds the in-process Product Taxonomy adapter.
When the registry includes both Groups and Taxonomy, the distribution publishes
the Groups Taxonomy factory in the shared runtime extensions. Both native
adapters delegate to Taxonomy owner methods, including when the caller supplies
its transaction. A host may supply an explicit Groups provider in its runtime.

`composition_identity()` publishes a canonical hash of the selected module
registry. Trusted CLI and HTTP hosts bind this identity into the installer
topology before preflight and apply, rather than accepting a host-local or
manually entered distribution label. Distributed role deployment is still
pending the trusted owner-admission resolver and desired/observed rollout
adapter. Installer apply uses one exact bundle request and one receipt with
per-role observations; it never creates per-role release heads through
`rustok-build`.

`generate_static_distribution()` accepts only a complete running owner claim
that passes `ModuleStaticDistributionWorkItem::validate()`. It emits three
deterministic build-time outputs: a Cargo `[dependencies]` fragment using generated
aliases and fixed materialization paths, the Rust registry source that registers
the reviewed native entry types, and a canonical JSON manifest. Cargo paths are
relative to the generated distribution manifest; the worker's materialization
paths remain relative to the workspace root. The output
digest binds every immutable manifest field, output destination, and exact
generated Cargo/Rust byte sequence. The generator never writes the repository or runs
Cargo. A CI executor must apply the files only inside the digest-pinned
materialized platform workspace.

`rustok-static-distribution-worker` is the separate process that stages these
outputs into an immutable job bundle. Its fixed deployment launcher, rather
than this crate or the control plane, owns CAS materialization, Cargo execution,
tests, signing, evidence publication, and the bound terminal receipt.

## Verification

- `cargo check -p rustok-distribution --no-default-features`
- `cargo check -p rustok-server --no-default-features`
- `cargo test -p rustok-distribution --no-default-features --features ai-translation selected_ai_translation_bridge_publishes_factory_and_stays_optional_without_keyring`
- `node scripts/verify/verify-api-surface-contract.mjs`
- `node scripts/verify/verify-ai-translation-boundary.mjs`

The current control-plane work permits only lightweight formatting, diff, and
metadata checks; the compile commands above remain the target verification gate.

## Related documents

- [Selected Inventory → generic Index consumption](./inventory-index.md)
