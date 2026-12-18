# rustok-fulfillment

## Purpose

`rustok-fulfillment` is the default fulfillment submodule of the `Ecommerce` family.

## Responsibilities

- Own shipping-option and fulfillment storage.
- Own typed `fulfillment_items` storage inside each fulfillment.
- Track per-item `shipped_quantity` and `delivered_quantity` inside `fulfillment_items` for partial delivery progress.
- Prepare a stable shipping boundary for checkout orchestration.
- Keep shipment lifecycle transitions isolated from the ecommerce umbrella.
- Provide a built-in manual/default fulfillment flow for the current stage.
- Shipping-selection owner reads reject inactive shipping options at the owner boundary; Commerce storefront selection additionally validates currency, channel, and shipping-profile compatibility against a fresh owner projection before cart mutation.
- Expose a fulfillment-owned provider SPI registry with external carrier registration validation and side-effect-free runtime-mode guardrails before adapter invocation.
- Tracking-webhook ingress is currently planned but not runtime-wired in Fulfillment; provider SPI and historical evidence contracts do not constitute a live HTTP/event ingress path.
- Own storefront shipping handoff and seller-aware shipping selection presentation through `rustok-fulfillment/storefront`; commerce composes it through the aggregate checkout workspace and the explicit checkout runtime API.
- Normalize first-class `allowed_shipping_profile_slugs` on shipping-option contracts into the metadata-backed compatibility shape while older stored rows are still read.
- Provide create/update/lifecycle read-side service operations for shipping-option management that the commerce facade exposes over admin REST and GraphQL.
- Return typed fulfillment items from `FulfillmentResponse` instead of forcing post-order flows to reconstruct line-item scope from metadata blobs alone.
- Support partial `ship` / `deliver` adjustments on typed fulfillment items and append language-agnostic audit events to fulfillment/item metadata while keeping `delivered_note` as a typed field.
- Treat `metadata.audit` on fulfillment and fulfillment-item records as owner-generated lifecycle evidence: create inputs cannot seed it, and lifecycle metadata patches cannot replace existing audit history.
- Support explicit `reopen` / `reship` recovery flows on top of typed fulfillment items, so delivered or cancelled fulfillments can return to actionable post-order states without language-dependent metadata hacks.
- Treat `metadata.provider_operation` as a reserved provider commit receipt: provider-backed `ship` / `reship` / `cancel` flows may attach it after journaling, while ordinary `deliver` / `reopen` metadata patches cannot introduce or replace it.
- `create_label` provider results are owner-persisted atomically: carrier/tracking/label metadata is written to the tenant-scoped Fulfillment row and the provider-operation journal transitions to `committed` in one transaction. A `committed` create-label operation therefore denotes both durable provider-result facts and durable journal completion; recovery reuses that same owner boundary.
- Provider-backed ship/reship/cancel recovery is replay-safe: when a provider operation is already SUCCEEDED but local journal commit was interrupted after lifecycle persistence, the owner recognizes the same persisted provider-operation receipt and returns the existing fulfillment state instead of applying the lifecycle mutation twice.
- The selected admin command records an operator's confirmed provider outcome on the
  tenant-scoped journal. It preserves existing recovery fences and never invokes a carrier
  or advances the local shipment as part of confirmation.
- The quarantine command evaluates the bounded stale age on the owner clock and only
  moves matching executing operations to reconciliation. It never makes them retryable.
- The admin reconciliation read projects the oldest unresolved provider operations for the
  context tenant. The bounded list requires `fulfillments:manage` and omits journal payloads,
  replay keys, and raw errors.
- Durable provider-operation request/result JSON is bounded to 32 KiB serialized bytes at the provider SPI and journal boundaries;
- Provider request metadata is subject to the same restricted sensitive/raw-field safety rule before journal admission; caller metadata cannot introduce authorization, tokens, cookies, passwords, private keys, or raw request/response payload fields into the durable provider-operation request record.
- Provider result metadata is restricted to normalized non-sensitive facts: reserved sensitive/raw field names such as authorization, API keys, access/refresh tokens, cookies, passwords, private keys, and raw/request/response payload fields are rejected recursively before the result is durably retained; the same safety rule applies during manual recovery. oversized provider results are rejected before external side effects, while recovery rejects oversized results before persistence.
- Provider webhook results use the same normalized metadata safety/depth/size guard before they leave the provider SPI, and webhook tracking numbers are bounded to the canonical 100-character fulfillment persistence limit.
- The durable provider-result writer revalidates result identity against the journaled operation: provider ID, external reference, tracking-number bounds, and restricted metadata safety must match before the result is persisted; recovery uses the same identity contract.
- Provider-backed lifecycle request and result metadata is required to be a JSON object. Malformed metadata is rejected before provider execution or before local commit merging, so a malformed scalar/array cannot silently replace structured fulfillment metadata; reconciliation recovery applies the same result-shape invariant. Provider operation results also bound `tracking_number` to the 100-character Fulfillment persistence limit before the result crosses into lifecycle persistence. An invalid provider result discovered after the external operation has been invoked is treated as an ambiguous outcome and moved to `reconciliation_required` rather than `provider_error`, so the operation cannot be retried automatically and duplicate the external side effect.
- Provider operations with an unresolved external outcome remain fail-closed during migration rollback: the reconciliation migration refuses to roll back while any `reconciliation_required` operation has no persisted provider result; the operation must be resolved before the older lifecycle contract is restored.
- Checkout `create_label` payment protection is also fail-closed on rollback: the payment-guard migration refuses to roll back while a retryable or executing create-label operation is tied to an unpaid or invalid tenant-scoped order, so removing the guard cannot reopen premature provider execution.
- When an order is cancelled, any in-flight checkout `create_label` operation is moved to `reconciliation_required` rather than left executable; pending label operations are removed. This preserves the provider journal as the canonical fail-closed record for cancellation races.
- The cancellation quarantine is applied both to existing rows during migration upgrade and to live order-cancellation transitions; cancellation becomes the recorded reason for the reconciliation state.
- Direct checkout `create_label` journal insertion as `executing` is permitted only for a tenant-scoped `paid` order; the migration quarantines legacy premature executions and refuses downgrade while any checkout label execution is still in flight.
- Before the typed checkout-identity cutover, the legacy metadata contract requires `checkout.fulfillment_key` and a non-empty `checkout.operation_id` together. PostgreSQL, SQLite, and MySQL now enforce that pair on both insert and metadata update; immutable-key enforcement remains separate.
- The shipping-option translation change journal is durable incremental-sync evidence, not a rebuildable cache: its change sequence and historical resource revisions are consumed by the Translation target cursor. Rollback refuses to drop a non-empty journal rather than silently invalidating that cursor history.
- Checkout fulfillment identity is anchored per `(tenant_id, checkout_operation_id)` in owner-owned typed persistence; the anchor binds `order_id`, `customer_id`, and normalized `plan_hash`. New fulfillment indices cannot bind one checkout operation to a divergent order, customer, or plan, and the anchor is established with a conflict-safe insert before the fulfillment row is written. Checkout execution requires a non-empty request set whose indices form the dense zero-based set produced by the immutable Commerce fulfillment plan, so empty, sparse, or out-of-sequence identity writes fail before owner writes. Commerce skips the Fulfillment write boundary entirely for checkout plans that contain no fulfillment work. Ensure of the full checkout fulfillment set is serialized by locking that operation anchor and runs missing child creation in one transaction. An existing child index outside the requested immutable set is rejected, so retries cannot grow or shrink the fulfillment aggregate under one operation identity.
- The typed checkout-identity migration is a clean cutover: MySQL removes the pre-cutover legacy INSERT guard, PostgreSQL/SQLite/MySQL rollback paths restore the current legacy identity contract, and PostgreSQL legacy numeric-index backfill is length-bounded before BIGINT casting.
- The fulfillment migration registry contains only executable canonical migrations; an unregistered historical `m20260713_000111_enforce_order_line_allocation` prototype was removed rather than silently activating a cross-row trigger implementation that is not part of the accepted current contract.
- Support post-order follow-up fulfillments through the commerce facade, where manual create paths validate order-line ownership and remaining quantities before calling `FulfillmentService`.
- Publish a module-owned Leptos admin UI package in `admin/` for shipping-option operations.

## Translation ownership

- `fulfillment/shipping_option_copy` is the only current Fulfillment Translation target. It owns exact localized shipping-option `name` rows and their independent revision/change evidence.
- Shipping-option write paths canonicalize locales through `TenantLocale`; the storage-only `und` provenance locale is never admitted as runtime translation input, while legacy persisted `und` rows remain read-only provenance and are excluded from runtime locale resolution.
- Bulk shipping-option translation reads are ordered by owner ID and locale before runtime fallback resolution, so the existing first-available fallback and `available_locales` projection are deterministic across database executions.
- Fulfillment collection reads use explicit ID tie-breakers after timestamp ordering, keeping list pagination, latest-by-order selection, and item projection order deterministic when timestamps are equal. Lifecycle projections read parent rows, pagination totals, and typed fulfillment items inside one database transaction; PostgreSQL uses explicit repeatable-read/read-only settings, while SQLite retains one transaction snapshot even though its driver ignores those configuration knobs.
- Shipping-option currency codes are normalized as uppercase ASCII three-letter codes at the owner-service boundary, matching the provider currency invariant before persistence.
- Malformed `shipping_profiles.allowed_slugs` compatibility metadata fails closed in Fulfillment projections: a present but structurally invalid shipping-profile namespace or allow-list entry yields an empty allowed-profile set rather than silently removing the profile restriction; an explicitly empty `allowed_slugs` array means unrestricted compatibility, while completely absent `shipping_profiles` retains the existing unrestricted semantics.
- Supplying typed shipping-profile restrictions requires object-shaped shipping-option metadata; non-object metadata is rejected rather than discarded when the compatibility projection is materialized. A present `shipping_profiles` namespace must also remain object-shaped during any shipping-option metadata write; malformed existing values are rejected instead of being silently replaced, including updates that do not supply the typed restriction field.
- Shipping-option translation names are limited to 120 Unicode characters at the owner-service boundary, matching persisted schema and exact-locale mutation validation before storage.
- Shipping-option translation updates and deletes remain tenant-scoped at the mutation-query layer: the child translation row is constrained by its shipping_option_id and an EXISTS check against the tenant-scoped parent shipping_options row; no duplicate tenant_id is stored on the translation table.
- The exact-locale TranslationTarget path uses the same tenant-owned parent relation for translation reads and mutations: child queries join shipping_options and filter tenant_id, existing-target updates require the tenant-scoped parent EXISTS predicate and exactly one affected row, and new-target inserts use a tenant-filtered INSERT ... SELECT; parent-row locking plus the unique (shipping_option_id, locale) constraint serialize concurrent exact-locale writes.
- Translation change-journal inserts are also tenant-bound at the SQL boundary: journal rows derive tenant_id and shipping_option_id from the tenant-filtered shipping_options parent, and zero-row inserts fail as owner not-found. This keeps journal evidence tied to the same parent relation as the mutation and avoids trusting paired caller-supplied identifiers.
- Fulfillment lifecycle `delivered_note` and `cancellation_reason` are bounded to their persisted 255/500-character columns at both the DTO and owner-service boundaries. Admin cancellation validates the reason before any provider side effect is attempted. Checkout lifecycle reconciliation diagnostics are shape-only: tenant/channel context and fulfillment/order identifiers are represented by bounded facts, never raw identifiers or raw owner status values.
- Fulfillment lifecycle audit append requires object-shaped metadata; malformed scalar/array metadata is rejected instead of being silently discarded when the owner records lifecycle history.
- Lifecycle metadata merge rejects both non-object persisted metadata and non-object metadata patches before merging, preventing scalar/array patches from replacing valid structured metadata before audit recording.
- Checkout fulfillment creation requires object-shaped root and item metadata; the checkout projection rejects a non-object root or malformed `checkout` namespace instead of converting it to an empty object and silently losing data, while preserving the canonical item `cart_line_item_id` projection.
- Fulfillment and fulfillment-item audit history now treats both `audit` and `audit.events` as reserved structured evidence; lifecycle append rejects malformed audit shapes instead of silently replacing them.
- Fulfillment-item metadata treats legacy checkout identity keys (`operation_id`, `order_id`, `order_plan_hash`, `fulfillment_index`, `fulfillment_key`) as owner-reserved and strips them at create; `checkout.cart_line_item_id`, when present, must be a non-nil canonical UUID string.
- Fulfillment-item lifecycle arithmetic revalidates persisted quantity/shipped/delivered counters before subtraction or increment; inconsistent legacy snapshots fail closed instead of reaching unchecked integer arithmetic.
- Fulfillment-item create inputs and checkout projections strip caller-supplied `metadata.audit` before persistence; lifecycle append is the sole owner path that creates item audit history.
- All FulfillmentService entrypoints that accept tenant identity reject the nil UUID before persistence or tenant-scoped reads; tenant identity remains an explicit invariant of the owner service boundary.
- Fulfillment provider recovery entrypoints apply the same non-nil tenant/operation identity fence before any tenant-scoped lookup or mutation; recovery cannot turn malformed UUID inputs into DB no-op or broad-scope queries.
- Checkout fulfillment plan hashes are canonical lowercase 64-character hexadecimal values at the owner boundary; validation normalizes both incoming and persisted hashes so legacy typed rows with valid uppercase hex remain readable and adoptable.
- `metadata.provider_operation` is write-reserved: fulfillment creation and public lifecycle service entrypoints strip caller-supplied receipt data; only the designated provider-result lifecycle boundary attaches the journal-owned receipt after the provider operation has been journaled.
- Create-label recovery uses only the canonical `metadata.provider_operation.id` as its persisted operation locator; secondary or caller-controlled `label.provider_operation_id` values are not treated as lifecycle identity.
- Shipping-option `provider_id` values use the canonical Fulfillment provider-registry identifier grammar at the owner boundary, so persisted options cannot contain provider IDs that the registry would later reject.
- The broad `fulfillment/fulfillment_copy` readiness row is an aggregate classification only and must not be registered as a second Translation provider.
- `carrier` and `tracking_number` are identifiers and must be non-blank on ship/reship owner commands; provider IDs, shipping-profile slugs, metadata, amounts, currencies, routing and lifecycle state are operational facts rather than translatable copy.
- `delivered_note` and `cancellation_reason` belong to fulfillment history and preserve their original operational context. Translation must not retroactively rewrite those facts.
- Any future mutable Fulfillment presentation surface must be introduced as its own typed owner resource with exact locale storage, CAS/idempotency and change evidence instead of widening the aggregate row or scanning metadata.

## Shipment stock port

F owns `ShipmentStockPort::prepare` and the returned `PreparedShipmentStock::apply` protocol.
C composes the selected saved Order binding read with Inventory's native proof/arithmetic;
F has no Order/Inventory dependency. Preparation precedes carrier/F write transaction, and
an opaque token must match the full locked F snapshot before native effects use that same
transaction as progress/provider checkpoint. Maximum scope is 1024 items; creation and native
complete projections share that bound, refusing oversized retained work without truncation.

`FulfillmentService::new` is fail-closed for positive stock movement. A fresh header-only Ship
is unknown, not SKU-less: native composition refuses, Unconfigured fails before carrier, and
only explicit `NoopShipmentStockPort` opts out. Pending cancellation, delivery and undo-delivery
do not acquire stock dependencies. Deadlines remain the original decreasing positive budget.

Owner local recovery retains the literal saved provider key and current operator context,
never invokes a carrier, and commits native stock/progress/checkpoint atomically. Committed
recovery does not require O/I. `cancel_pending_fulfillment` rechecks Pending under lock; kernel
deliver/reopen replay uses a request/response receipt, unlike plain domain methods.

The forward-only F121 provider-admission correction is registered after F120, but unexecuted.
Pending claim/private uninvoked release require absent result/reference/completion/commit
markers; shared unresolved fencing includes malformed Pending and incomplete Committed.
Explicit operator no-effect confirmation requeues the same Recon/ERROR identity Pending only
without reference/result/commit evidence. ERROR never permits automatic carrier execution.
Success resolution preserves/CASes retained reference; Executing needs explicit stale quarantine.
Retained tenant/Fulfillment/literal key pins provider selection; bounded ambiguous bindings
refuse under parent admission/claim locks. Terminal status is not key/payload replay. Late success
stays quarantined with immutable result/reference; explicit identical success resolution preserves
stored facts/completion time. Automatic lifecycle/create-label calls honor that quarantine.
Unavailable registry preflight leaves a known-uninvoked original intent Pending.
Pending cancellation reopens Pending unless actual shipped progress/timestamp exists.
Recovery/native wrappers and final progress/receipt commits keep the original decreasing budget;
Delivered reship correlates a movement-free native scope without stock peers.
Rollout must drain old provider/stock writers and install both I025 and F121 before enabling
matching binaries. Historical migration payloads, rows and immutable keys are not rewritten.

This is source-only, uncompiled/unexecuted work, not carrier/SQL/remote certification. See the
[owning amendment](../../../DECISIONS/2026-10-21-shipment-stock-port-and-return-restock.md#shipment-identity-and-native-movement-provenance-amendment-2026-11-01)
and [source handoff](../rustok-commerce/docs/implementation-plan.md#shipment-stock-provenance-source-evidence).

## Interactions

- Depends on `rustok-core` for module contracts and fulfillment permission vocabulary.
- Used by `rustok-commerce` as the default fulfillment submodule of the ecommerce family.
- Links to orders and customers by identifier without taking ownership of those domains.
- `apps/admin` consumes `rustok-fulfillment-admin` through manifest-driven `build.rs` composition for shipping-option CRUD and lifecycle work.
- `rustok-commerce-storefront` consumes `rustok-fulfillment-storefront` for delivery-group shipping selection UI while it still orchestrates cross-module checkout transport and delegates shipping-selection fallback policy to the fulfillment-owned transport facade.

## Conditional capability boundary

Fulfillment owns shipping options and shipment lifecycle only for lines carrying a
typed physical-fulfillment requirement. It must not create shipment state for digital
lines or require Commerce/Product to enable Fulfillment for digital-only operation.
Historical fulfillment data remains Fulfillment-owned even when new capability use is
disabled. See
[`docs/architecture/settings.md`](../../../docs/architecture/settings.md).

## Entry points

- `FulfillmentModule`
- `FulfillmentService`
- `providers::*`
- `admin::FulfillmentAdmin` (publishable Leptos package)
- `dto::*`
- `entities::*`

See also `docs/README.md` and [CRATE_API.md](CRATE_API.md).

## Native physical stock invalidations

Native I now queues the canonical stock invalidation on F's existing physical write
transaction. F retains lifecycle, progress and consumer ownership, with no new Inventory/Order dependency
or substitute F publisher. Preparation/no movement emit none; required publication errors
roll back local effects. The [Inventory contract](../rustok-inventory/CRATE_API.md#native-stock-outbox-2026-11-01-source-only)
and [source handoff](../rustok-commerce/docs/implementation-plan.md#native-stock-outbox-continuation-source-evidence)
record descriptive global quantities and 16 additional Rust/10 Node cases, all unrun.
Delivery, concurrency, generic Index and Product step 8 remain unverified.
