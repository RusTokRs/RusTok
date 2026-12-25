---
id: doc://docs/architecture/settings-library-plan.md
doc_type: implementation_plan
status: current
owner: platform-foundation
language: markdown
---
# Settings library implementation plan

**Planned package** · `crates/libs/rustok-settings` · **Implementation** · Not started

This is the technical plan for the shared Rust library. The
[coordination plan](./settings.md#settings-implementation-plan) owns adoption,
tenant administration and release order. The [ownership proposal](../../DECISIONS/2026-12-25-tenant-module-settings.md)
must be accepted before changing where native settings are written.

The package does not exist at the 2026-12-25 review of
`45f14bc330165ab1a04c912fc679245657a30c77`. The [workspace](../../Cargo.toml)
includes `crates/libs/*`. Create the directory with its real manifest and first
consumer. Move this file to `crates/libs/rustok-settings/docs/implementation-plan.md`
in that change. Update inbound links, the local README and docs index,
the [shared library inventory](../modules/registry.md#shared-library-crates)
and the [live plans registry](../modules/implementation-plans-registry.md).
Keep a single copy of the plan.

## Public responsibilities

Start with functions and data types already used by multiple owners. The
first consumers are Modules and the server manifest adapter. Add reusable
behavior only when its owner and observable inputs are known.

| Operation | Library responsibility | Caller responsibility |
| --- | --- | --- |
| Admit a schema | Check keys, nested types, bounds, defaults, supported keywords and field identities. | Bind the exact active package, schema digest and deployment evidence. |
| Normalize input | Produce a complete validated document or a typed error with the field path. | Choose first materialization, replacement, reset or explicit migration. Apply domain rules and permissions. |
| Present fields | Describe type, constraints, sensitivity, localized value eligibility and label references. | Project only authorized fields. Resolve Fluent messages and render controls in the client. |
| Read and change values | Share proven validation, revision checks and error vocabulary. | Read a consistent snapshot and perform the authoritative database compare-and-set, receipt and event write. |
| Cache a projection | Share only deterministic identity or sizing logic that multiple consumers require. | Select a Cache capability, allowed staleness, invalidation scope and failure behavior. |

The dependency direction is from native owners and adapters to the library.
Keep storage drivers, host state, network clients, Cache implementations,
framework-specific forms and module runtimes outside the library. Reuse the
workspace dependency catalog and existing primitives. Do not create a module
manifest, registry entry for a runtime module, service binary or worker.

## Delivery sequence

### 1. Establish behavior before extraction

- [ ] Capture accepted and rejected cases from [Modules validation](../../crates/modules/rustok-modules/src/settings.rs),
  [manifest types](../../apps/server/src/modules/manifest/types.rs) and
  [the conversion adapter](../../apps/server/src/modules/manifest/validation.rs).
  Preserve the distinctions between invalid keys, schemas and values. Check
  transport redaction separately from internal diagnostics.
- [ ] Compare real Blog, Forum and SEO declarations with the
  [compiled distribution schemas](../../crates/modules/rustok-distribution/src/static_settings.rs).
  Distinguish unavailable schema evidence, explicit empty schema, absence of
  a row and malformed persisted data. Record the current digest and receipt
  fingerprints. Any intentional change needs a migration decision.
- [ ] Freeze the existing [numeric boundary](../../crates/modules/rustok-modules/docs/implementation-plan.md#numeric-setting-boundary-follow-up).
  Cover negative, fractional, overflowing and non-finite inputs, integer
  schema limits near 2^53, nested collections, unknown properties, payload
  and recursion limits. Test exact values through both Admin clients.

**Exit condition.** The same fixtures identify any divergence between package
admission, server parsing, normalized values and operator projections.

### 2. Extract the shared implementation

- [ ] Move the canonical `ModuleSettingSpec`, `ModuleSettingsValidationError`,
  schema validation, `normalize_module_settings` and reusable localization
  checks together. Keep presentation-only DTOs in transport adapters where
  required. Remove duplicate semantic validation and obsolete conversions.
- [ ] Update direct imports, Distribution, installer evidence, manifest
  tooling, tests and generator templates together. Preserve any independent
  public wire contract. Check the reduced build for accidental server or
  foreign owner dependencies.
- [ ] Prove deterministic normalization and stable field IDs independent of
  map order. A changed package default must leave a previously materialized
  value intact. Reject unknown keys and invalid default values. Block secret
  bytes from documents, translations, diagnostics, receipts and events.

**Exit condition.** All existing writers still use the current lifecycle
transaction and replay path. This extraction changes no database ownership,
permissions or activation behavior.

### 3. Prove reuse in a native owner

- [ ] After ADR acceptance, implement the [Blog pilot](./settings.md#delivery-order-and-acceptance-gates).
  Bind a typed settings value to an observable operation. Exercise one site
  and two isolated tenants against the same schema. Keep the tenant key in
  both profiles. Use the existing owner transaction and public port patterns.
- [ ] Return scope, revision, schema identity and activation facts from one
  authorized read. Require expected revision, actor and operation identity
  on edits. Test a competing first insert, concurrent updates, exact replay,
  changed input under the same key, permission withdrawal and event failure.
  Verify persisted values and receipts after restart.
- [ ] Verify exact-locale values separately from UI copy and fallback.
  Exercise the shared form and a custom control through the same owner
  command. Check visibility, required dependencies, malformed responses,
  invalid draft retention, conflict recovery and no save after scope change.
- [ ] Use the [Cache checks](../../crates/modules/rustok-cache/docs/implementation-plan.md#settings-read-performance)
  for eligible reads. Keep authoritative policy and write preconditions
  inside the owner transaction. Prove a second real consumer before extracting
  further persistence or caching helpers.

**Exit condition.** A fresh generated owner can reuse the proven contract
without copying validators or importing Blog. The owner can load its own
settings without any remote settings service.

## Evidence to record

Run these scoped commands after the package and its fixtures exist.

```sh
cargo check -p rustok-settings
cargo test -p rustok-settings --lib
cargo tree -p rustok-settings -e normal
cargo test -p rustok-modules --lib settings
cargo test -p xtask --bin xtask scaffold
```

Check that each filter selects the intended tests. Add the first owner's
scoped tests and generated fixture checks from the [scaffold plan](../../xtask/docs/implementation-plan.md#owner-managed-settings).
Record the revision, feature set, fixture, result and outstanding database,
remote and browser evidence in the local plan. Keep generated code and
compilation evidence distinct from runtime results.
