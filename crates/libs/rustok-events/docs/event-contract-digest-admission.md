# Event contract digest admission

Status: `current_contract_digest_admitted_local_verification_complete`.

## Purpose

`crates/libs/rustok-events/contracts/event-contract-digests.json` is a reviewed release artifact. The repository-owned
Rust generator is the sole hashing authority; digest values must not be reconstructed, guessed or hand-authored.

The previously stale baseline was regenerated and admitted through PR #3390. `ProductIndexRefreshEvent` was then
merged through PR #3401 with the typed Product locale/ProductVariant refresh family, while the Product-family
canonical digest remained follow-up work.

## SalesChannel Index refresh

`SalesChannelIndexRefreshEvent` seals `channel.index.sales_channel_refresh_requested` v1
with an exact Channel UUID and minimum committed Channel revision. Tenant scope stays in
the envelope. The writer uses the owner transaction; Events requires the matching
SalesChannel Index listener to acknowledge. The canonical Rust generator updated the
registry and typed payload/envelope digests without changing either root digest. This
artifact update does not enable publication or admit any deployment.

## Localized record Index refresh admission

`LocalizedIndexRefreshEvent` adds the sealed
`index.localized_record.refresh_requested` v1 fact. The payload identifies the
owner module, entity, record UUID and minimum committed owner revision. The
tenant is part of the envelope. Dispatch requires acknowledgement from the
matching module listener.

The canonical Rust generator regenerated the artifact from the current tree,
including the Checkout and Inventory definitions recorded as pending below.
The output updates the registry and sealed payload and envelope digests. Both
root digests match the preceding artifact. The consuming modules record
their runtime verification in their own implementation plans.

## Maintainer-provided Product-family generator output

After pulling `main`, the maintainer reported:

- `cargo run --locked -p rustok-events --example event_contract_digests -- --write` completed successfully;
- the generated artifact changed the registry and typed contract payload/envelope digests while leaving root event
  and root envelope digests unchanged;
- `node scripts/verify/verify-index-product-refresh-event-family.mjs` passed with
  `typed_family=true canonical_factory=true digest_regenerated=true`;
- `node scripts/verify/verify-event-contract-digest-admission.mjs` failed before generation because its documentation
  markers still expected the pre-admission status text.

This follow-up admits exactly the maintainer-provided generated JSON and updates that stale source verifier. The
reported command bundle did not include `git rev-parse HEAD`, so one post-merge exact-SHA rerun remains required
before the M5 digest gate is considered fully closed.

## Workflow

The **Event contract digest admission** GitHub Actions workflow remains a read-only, manually dispatched review
packet path.

It supports two modes:

- `generate_patch`: run the canonical generator and retain the generated artifact and exact patch;
- `verify`: run the same generator and fail when the committed artifact differs from canonical output.

The generator command is exactly:

```bash
cargo run --locked -p rustok-events --example event_contract_digests -- --write
```

No alternative hashing implementation, copied digest, hand-authored JSON Schema or parallel generator is admitted.

## Current admission

On 2026-09-06 the canonical generator admitted the new
`module.transition.finalized` and `module.transition.failed_closed` root event
contracts. The committed artifact was generated on the current tree with the
command above, and
`published_event_contract_matches_committed_release_artifact` passed against
that exact output. Both events remain initial schema-version contracts; no
parallel or compatibility event family was introduced.

## Registry-only admission (2026-11-21)

The [Index Contract CI run on `dfc9f64`](https://github.com/RusTokRs/RusTok/actions/runs/44953989407/job/136998009427)
ran the canonical Rust generator successfully. The generated diff changed only
`registry`; all four wire-schema digests were already current on that revision.
The committed artifact applies that exact generated diff. The dated pending
notes below record what was unverified when written; they do not describe the
current artifact bytes. This admission is not runtime or delivery evidence. The
verify workflow and canonical artifact equality test remain unchanged.

## Pending admission (2026-10-07)

A new typed family was added to the canonical contract by the e-commerce deep review, remediation
rows 25-27: the checkout operation journal now publishes `checkout.operation.parked`,
`checkout.operation.reconciled` and `checkout.operation.admission_changed`
(`crates/libs/rustok-events/src/checkout_operation.rs`, registered in `ContractEventPayload`,
`event_schema()` and `event_schemas()`). The family is part of the same sealed payload surface, so
the committed artifact below is **stale** until the maintainer runs the canonical generator once on
that tree — `cargo test -p rustok-events` fails on
`published_event_contract_matches_committed_release_artifact` until then, while every Node gate and
the `Event contract digest admission` workflow contract itself still pass:

```bash
cargo run --locked -p rustok-events --example event_contract_digests -- --write
node scripts/verify/verify-event-contract-digest-admission.mjs
node scripts/verify/verify-checkout-operation-event-contract.mjs
```

Expected diff: `registry` and the `contract_payload` / `contract_envelope` digests change; the root
event / root envelope digests do not. No hand-authored digest value is admitted, and the file in this
repository must not be edited by hand.

## Review packet

When the workflow is used, it archives:

- `event-contract-digests.committed.json`;
- `event-contract-digests.generated.json`;
- `event-contract-digests.patch`;
- `manifest.env`;
- `SHA256SUMS`.

The packet is diagnostic and reviewable. It does not automatically write the repository.

## Write safety

The workflow has only `contents: read` permission and checks out with `persist-credentials: false`. It does not
commit, push or open a pull request and has no scheduled, push, pull-request or workflow-run trigger.

## Product Index dependency

The stale-baseline gate is complete and `ProductIndexRefreshEvent` is merged. The Product-family digest artifact is
admitted by this follow-up from maintainer-generated output.

The remaining closeout is an exact post-merge local rerun on the new `main` head:

```bash
git rev-parse HEAD
node scripts/verify/verify-event-contract-digest-admission.mjs
cargo run --locked -p rustok-events --example event_contract_digests -- --write
git diff --exit-code -- crates/libs/rustok-events/contracts/event-contract-digests.json
node scripts/verify/verify-index-product-refresh-event-family.mjs
```

Only after that reports a passing admission verifier, an empty canonical digest diff and a passing Product-family
verifier does M5 advance to typed Product/ProductVariant delivery into `IndexSourceRefreshEventWorker`.

## Current Product-family boundary

The Product family remains narrow:

- locale target: `product_id`, `locale`, `source_version`;
- variant target: `product_id`, `variant_id`, `source_version`;
- envelope identity/correlation: Product ledger `refresh_id`;
- envelope causation: Product ledger `root_event_id`;
- tenant and actor remain envelope metadata.

No legacy/v2 payload, compatibility decoder or dual publication family is permitted for this repository-owned
pre-release contract.

## Pending Inventory reservation admission (2026-11-01)

`InventoryReservationEvent::Changed` now adds `inventory.reservation.changed` v1 to the sealed
payload and canonical registry. It is quantity-free: stable non-nil Product/Variant UUIDs only.
The root `InventoryUpdated` and root wire are unchanged. This is an additional **pending**
admission, not a claim that the historical Product-family admission regenerated the current tree.
The existing 2026-10-07 Checkout-family pending admission above remains outstanding too.

Cargo/rustc are unavailable in this authoring environment. The generated release artifact has
not been modified and no values were hand-authored. The sole admitted regeneration command is:

```bash
cargo run --locked -p rustok-events --example event_contract_digests -- --write
```

Review the generator's actual full-tree output, then run scoped event contract checks. Registry
and sealed payload/envelope schemas are affected; do not guess their digests or certify root
schema equality from a source marker. Four new family definitions and downstream regressions are
uncompiled/unrun. [Source packet](../../../modules/rustok-inventory/contracts/evidence/reservation-events-source.json).

## Pending Inventory source admission (2026-11-02)

`InventorySourceEvent` additively registers `inventory.source.changed` and
`inventory.source.baseline_activated` v1. Changed carries exact baseline/Variant/positive Inventory
revision; activation carries baseline only. Envelope identity is retained change UUID or the
globally unique original baseline UUID. Root `InventoryUpdated` v1 and the reservation wire
are not widened. Required module handling is compiled policy, not serialized input metadata.

Earlier pending reservation/Checkout admissions remain outstanding. Cargo/rustc are unavailable;
no generator, tests, SQL or runtime ran and no digest was hand-authored. The committed release
artifact is unchanged. The admitted generator remains:

```bash
cargo run --locked -p rustok-events --example event_contract_digests -- --write
```

Review actual full-tree output (registry and sealed payload/envelope schemas) and run maintainer
checks before admission. The [source packet](../../../modules/rustok-inventory/contracts/evidence/source-delivery-source.json)
keeps digest/compiler/runtime, selected Distribution authority/replay/consumer, Index and step-8
gates false. No live baseline before real handlers plus operator preflight/recovery are selected.

## Pending Auth recovery email admission (2026-12-13)

`AuthRecoveryEmailEvent` registers `auth.recovery_email.requested` v1 with
only an opaque UUID and matching envelope/correlation identity. The sealed
family is appended and requires module acknowledgement. Root event types
are unchanged. The committed digest artifact is unchanged pending:

```bash
cargo run --locked -p rustok-events --example event_contract_digests -- --write
```

Compilation and generation are unrun. The release equality test is expected
to fail until the canonical generated output is admitted. No alternative
hash, test bypass or production cutover is admitted.

## Pending Taxonomy Category Media detachment admission (2026-12-15)

The new sealed `taxonomy.category_media.detached` v1 contract requires canonical
regeneration of registry, typed payload and typed envelope digests. Root digests
are unchanged by this family. Run the canonical generator and review its exact
output before enabling publication. No release artifact was manually edited.
This source change has not been compiled or tested.


## Brand lifecycle admission (2026-12-23)

The sealed `BrandLifecycleEvent` family defines `brand.created`,
`brand.updated`, and `brand.deleted` v1. Creation and update identify the
Brand UUID and slug; deletion identifies the never-reused UUID. Tenant and
actor remain in the envelope. Only deletion requires acknowledged module
delivery, because Product association cleanup is a required owner effect.
The same canonical Rust generator updates the registry and sealed
payload/envelope digests; root event representation is unchanged.

## Price List operational policy (2026-12-24)

`PriceListPolicyEvent` adds sealed v1 `pricing.price_list.scope_changed` and
`pricing.price_list.rule_changed` facts carrying the exact Price List identity;
the envelope supplies tenant/actor. Each rejects a nil list identity. The
Pricing owner publishes these inside the policy mutation transaction; no
existing root PriceUpdated shape or Index base-price cause is changed, and
there is no invented required module consumer. Contextual quote consumers
must re-read current owner state.

Regenerated via `cargo run --locked --offline -p rustok-events --example event_contract_digests -- --write`.
Root event/envelope digests are unchanged; sealed registry/payload/envelope
digests reflect additive family registration.
