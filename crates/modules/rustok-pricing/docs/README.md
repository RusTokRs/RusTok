# `rustok-pricing` Documentation

`rustok-pricing` — default pricing submodule of the `ecommerce` family.

## Translation journal ordering

The price list change feed uses tenant-local commit positions on PostgreSQL.
SQLite still uses its existing row sequence because writes already serialize.
A valid legacy `v1` checkpoint replays retained changes to recover rows
that an old reader could skip.

Apply `m20261209_000008_order_price_list_translation_change_commits` before deploying the new
reader. The PostgreSQL migration locks and backfills the journal; allow for
blocked writes during that step. Drain old inventory workers before the new
reader persists a checkpoint.

## Base-price revision for Index M8

The PostgreSQL migration `m20261211_000009_track_base_price_revisions` installs
a Pricing-owned counter per globally unique Variant ID. It locks price writes
while backfilling and installing the trigger; allow for blocking during rollout. It does not replace
the Product revision or define which Products/SKUs a tenant may read.
An absent counter means revision 1; existing base prices also start at 1.
Adding, changing or removing a base-price row advances the counter in the
price transaction, including channel-scoped rows. Price lists, regional and
quantity-specific rows do not contribute; moving a row into or out of base
scope does. An update to timestamps alone does not advance the counter.

The counter survives losing every price row, including Product Variant
deletion. It is not an event or an Index record. The embedded versioned read
uses one repeatable PostgreSQL snapshot for both optional price and counter,
after separately validating the selected Channel and Product identities. The
counter covers all base rows for the SKU, not just the requested currency or
channel. Live publication and reconciliation of deletions are still pending.
Do not roll back the counter migration after a consumer publishes
its versions without fencing and rebuilding that projection. SQLite is
unchanged; no consumer uses this counter there.

### Pending Index refresh (PostgreSQL only)

For explicit publication to a separate Index, the native retirement fence
requires a retained Product deletion, the current Pricing revision and no
remaining base-price rows. The retirement migration is marked for a maintenance
window because it locks Variant writes while advancing already-retired counters
and installing the lifecycle triggers. It also advances the revision for future
tracked deletions without base prices.
When base prices still exist, their cascade advances the revision as before.
Reusing a tracked Variant UUID advances the counter even if no price is added.
An untracked Variant does not acquire a new counter solely by being deleted.
The publisher writes both the Price and membership tombstone for the selected
scope atomically; it adds no automatic worker, serving route or queue acknowledgement.

`m20261211_000010_track_pending_base_price_refresh` adds one durable handoff
per tracked SKU. A row is pending when `refreshed_revision < revision`. All
existing counters and newly tracked SKUs start pending; price writes advance
the current revision in their own transaction without advancing the refresh
checkpoint. The last price disappearing, including by Variant cascade, leaves
the row pending. Regional, price-list and quantity-only updates need no refresh.

This is coalesced work, not an Events/outbox message, global cursor or
historical stream. After all configured Index projections for that SKU and
version commit, the Pricing worker can call the internal SQL operation
`pricing_complete_base_price_refresh(variant_id, expected_revision)`. It returns
true only when it advances the checkpoint for the exact current revision.
Stale, future, already completed and unknown requests cannot clear pending work.
A write racing completion cannot lose its newer revision. Returning false
does not distinguish duplicate from obsolete; the worker must reread before
deciding what remains pending.

Distribution can run one explicit non-serving pass over a bounded Product page
and a complete, fixed set of up to eight independently delegated price
contexts. The trusted setup path must install one row in
`pricing_base_price_refresh_config`: the exact tenant, a non-nil configuration
UUID, a JSON array of `[channel_uuid, canonical_slug, currency_code]` tuples
ordered by UUID, slug and uppercase currency, and the explicitly provisioned
`index_storage_id` of the target Index namespace. The application does not install
a default from the requested contexts. It checks the installed set, tenant,
SKU membership and revisions, intersects with exact pending versions, applies
every context, then under a row lock completes against the same configuration
identity and scope set. An error can leave earlier contexts applied; a retry
reuses the same immutable Index mutation IDs. Zero candidates is not proof of a
drained queue: a newer revision may have superseded the snapshot.

No worker, subscription, public endpoint or grant is installed by default. These rows
confer no tenant or Product authority. The destination must already exist in the target schema in Index's
`index_storage_identity` singleton; neither migration silently chooses an
identity. Existing scope configurations stay unbound until provisioned. If an
Index database is cloned or restored as an alternate destination, give it a
fresh identity before exposing it to the worker. Fence all in-flight work and
reconcile the baseline before rebinding. Before enabling a global worker,
also validate deployment configuration and readiness. There is no live configuration replacement
API: fence running passes, use a fresh configuration ID and rebuild when
scopes change. The row lock fences completion, not historical Index writes
from an in-flight pass. Do not silently reuse a prior configuration ID. Do not use this single checkpoint to acknowledge fan-out consumers
independently.

The embedded discoverer requires the existing Pricing catalog and Product
Variant replay service grants and an installed tenant configuration. It
intersects one bounded page of the selected Product owner's Variant scan with
pending Pricing rows; it never enumerates the global Pricing table. The
continuation belongs to the Product scan even on an empty work page. Repeat
from the beginning on later sweeps to catch writes behind a previous cursor.
A retained Product deletion is surfaced as a separate hint with no live
Product ID; discovery never applies a delete or acknowledges any work.
Distribution can process an explicit, bounded page directly: it rereads the
selected Products in every configured scope, then applies only the live SKU,
parent and Pricing revision tuples actually discovered on that page. A
pending sibling outside the page or a newer revision waits for a later scan.
For retained deletion hints the runner performs a fresh keyed Product-owner
read and checks in PostgreSQL that no base-price row remains, at that exact
pending Pricing revision. Missing identities, live Variants, or delayed
Pricing deletes remain pending. Proven deletions write only the scoped Price
tombstones and use the same all-scopes and configuration fence before completion.

### Opt-in background sweeps

The host may explicitly register `pricing_index_sweep` with the canonical
ModuleWork scheduler, the selected Product and Pricing owners, an Index
connection, a fresh delegated-context provider and an explicit tenant
allowlist. The host supplies the complete configured Channel/currency contexts;
the worker neither creates service grants nor stores credentials in leased work.

The Pricing configuration owns the durable scan cursor and lease. A tenant is
disabled until trusted setup sets `sweep_due_at` and provisions its Index binding.
To disable it, clear the due date and both lease fields; in-flight Index writes
remain safe to replay, but their checkpoint cannot advance.
A pass claims at most one tenant and processes at most 16 Variants. Advancing or
resetting the cursor requires the same unexpired lease. Errors keep the page and
back off; a crashed worker can be replaced after lease expiry. An exact Pricing
completion checks the active lease as well as the configuration and destination.
Successful end-of-sweep resets the cursor so changes behind a prior cursor are
not lost. The server only installs this adapter for an explicit tenant
allowlist on a background-capable profile. It uses the canonical fresh worker
credentials; no automatic grant or storefront cutover is included.

### Non-serving Index comparison

For native owners sharing the Index PostgreSQL schema, Pricing publishes a
read-only relation over the tracked SKU revisions. An amount can only be
admitted at the exact current revision; an untracked SKU cannot contribute
a materialized amount. Distribution combines this relation with the
tenant-owned live Variant and active Channel selectors. Scope, visibility,
completeness and serving-route selection remain separate concerns.

The optional native baseline operation can track revision 1 for a live SKU
observed with no price. It checks Product and Channel ownership in the caller's
PostgreSQL transaction and only inserts a missing counter. Existing counters
win, including the first concurrent price write. This leaves Pricing work
pending without certifying absence or writing to Index. A current scoped
tombstone and receipt are still required; normal Pricing reads do not run
this operation.

## Purpose

The Product catalog-card `priceFrom` projection is a bounded base-price
summary, not a checkout quote. Channel precedence is applied separately to
each SKU and currency before finding the product minimum. An exact channel
price shadows only that SKU's unscoped price in the same currency; other
channels are never fallbacks. Without an explicit currency, mixed eligible
currencies suppress the summary. Equal minimum amounts use stable SKU and
price IDs so the compare-at/sale metadata does not depend on database row
order.

The embedded M8 read exposes the same base-price selection at Variant
granularity with an explicit currency. It keeps channel precedence, exact
amount/compare-at validation, and tenant owner verification. A missing SKU
price returns no price for that SKU, not zero or a price from another channel.
This is a read seam only; the storefront still requests its Product-level
summary and there is no Pricing-to-Index event or stored Price projection.

Product initial/base price writes and direct Pricing single/batch authoring
validate exact currency minor-unit precision for both amount and compare-at
amount before row mutation. This uses the same platform money contract as
resolution, rather than accepting prices that subsequent quote reads reject.
PriceUpdated predecessor and successor amounts are encoded without rounding.
A missing predecessor is represented by None only for an insert; a stored
amount that cannot be represented exactly aborts ordinary authoring, rather
than emitting a fabricated amount or claiming absence. Both writers validate
the persisted successor currency, amount and compare-at against the authored
values before publishing and use the saved row's scope for the catalog revision.
For base-price changes, Pricing passes the published event ID and actor to
Product in the same transaction. Product records the exact variant cause for
Index refresh publication through Events.
Earlier writes in a failed batch roll back with its events. Historical invalid
amounts need explicit reconciliation; ordinary authoring does not repair them
by falsifying event history. Calculated discount rounding and the retained
two-decimal legacy mirror are unchanged.
The canonical decimal columns retain NUMERIC(16,6), whose maximum is
9999999999.999999. The Pricing owner validates both currency minor-unit
exactness and this narrower storage range for amount and compare-at amount.
Product lifecycle adapters return invalid authored money as a typed validation
refusal before bootstrap price persistence; bootstrap also independently checks
the owner rule. Direct Pricing authoring and stored-price resolution use the
same validation. No historical migration or price row is rewritten. The Product
lifecycle adapter receives the shared TransactionalEventBus and initiating actor
through ProductPricingPort; it publishes PriceUpdated from each persisted initial
or replacement successor in the same transaction. Complete base-price clears and
aggregate price-row deletion are signaled by VariantUpdated, VariantDeleted or
ProductDeleted because PriceUpdated has no deletion payload.
Focused regressions are authored but not executed.

Batch base-price authoring admits every input before row or event mutation,
rejects repeated normalized currency / resolved Channel identities (including
ID and slug aliases), and uses the same bounded stored-row ambiguity check as
single-price authoring. Duplicate inputs are validation errors; multiple exact
stored matches return the existing `PRICING_PRICE_AMBIGUOUS` conflict and
abort the entire transaction. The batch still advances the catalog Variant
predecessor once for successful unscoped changes. Direct single/batch base-price writes and base discount preview now match a
tenant-resolved channel by its UUID or its current slug-only representation,
including historical ID-only rows. Multiple matching representations are
conflicts; an update preserves the existing row identity and scope rather
than inserting a duplicate or reassigning the channel. Unscoped rows and
other channels remain distinct. Price-list overrides retain their exact
inherited scope. Historical duplicates are not automatically merged.
New single and batch base-price inserts persist both resolved Channel aliases;
updates preserve the existing scope rather than rewriting historical rows.
The embedded Product list projection resolves the selected slug in the tenant
of its Product-filtered Variant set, and the selected card/Index pricing path
passes the already resolved Channel pair. Both use the same projection:
a stored UUID must match the current Channel UUID, and a stored slug must match
its canonical slug. A retired UUID with a reused slug cannot shadow neutral
or current-channel prices. Historical single-alias rows still match their
supplied alias; slug-only history cannot be attributed to a retired UUID
without explicit repair. Scoped rows are never neutral fallbacks. Active price-list
discovery validates applicable persisted scopes and rules using the same owner
validation as quote resolution; a blank stored slug cannot be advertised as a
neutral list, and malformed applicable records return an invariant error rather
than an actionable list option.
Focused regression sources are authored, not executed.

The host-selected `PricingChannelRuntime` supplies both the portable active
selection and the existing co-located reference participants. Pricing never
creates a Channel provider in its native owner constructors. Missing bindings
refuse scoped reads/writes; global unscoped prices remain valid without Channel.
Batch base price writes validate every stored predecessor and every staged
successor before publishing any `PriceUpdated` event; the owner transaction
retains all rows and events.

Price-list creation and explicit scope changes resolve the supplied Channel
selector through the Channel-owned `ChannelWriteReferencePort` in the caller's
existing database transaction. This embedded port is separate from public
active-channel reads and admits valid inactive administrative references.
ID-only or slug-only authoring persists the resolved UUID and canonical slug
as a pair; a missing, foreign or contradictory selector is rejected before
mutating the list, its overrides or the localized-copy journal. An explicit
unscoped list still stores two NULLs. Existing price-list scopes are not
rewritten by migration. A newly authored paired scope cannot silently match a
new Channel UUID merely because its slug was reused after deletion. This is
admission at write time, not a foreign-key cascade or a permanent Channel
existence guarantee. PostgreSQL write admission now rechecks and pins the
Channel identity and its tenant through commit, including direct single and
batch base prices, inherited override scope and price-list create/scope
changes. A concurrent key mutation or deletion is a whole-command
`PRICING_CHANNEL_WRITE_CONFLICT`; unscoped writes and ordinary identity
reads do not acquire this fence. SQLite retains its transaction snapshot
and writer semantics. The focused PostgreSQL test exercises the public port
under a competing delete or exclusive lock. The Pricing regression proves
that Channel participation and the list scope commit or roll back together.

Discount previews and the Product list-price projection resolve existing
Channel references through the embedded `ChannelReferenceReadPort<C, T, E>`.
Pricing binds its existing SeaORM connection, transaction and storage error
at the native composition boundary; neither Channel reference trait imports
an ORM. The owner uses the supplied connection or transaction, including uncommitted
state visible to the caller. These reads do not lock Channel, and do not
treat an inactive reference as public admission.

Direct embedded Pricing base-price authoring advances the Product-owned Variant
predecessor using its co-located transaction seam; the exact PriceUpdated envelope
causes the corresponding Variant Index refresh. Batch writes advance once after
all rows succeed. Contextual price writes do not invalidate the catalog edit
snapshot. No new event family or external write capability is introduced.

Percentage-discount apply computes from the canonical row only after locking
the Variant and selected price list, then writes the calculated price, event
and (for catalog base prices) Product predecessor in the same transaction.
Preview and apply share the calculation and reject invalid historical reference
money or ambiguous canonical rows. A missing row cannot become a new discount
row. Legacy unscoped `get_price` reads only unscoped base rows; it never falls
back to channel prices. Focused regression sources are unrun; PostgreSQL
concurrent execution remains unverified.

Persisted percentage rules require exact NUMERIC(16,6) scale (up to six
fractional digits after removing trailing zeros), in addition to the existing
(0, 100] domain. One-off discount calculation retains its separate contract.
Rule authoring validates the saved row before commit and the projection
mutation captures that row and its localized name within the same transaction.
It no longer re-lists unscoped active price lists after commit, which could
hide a successfully updated channel-scoped list or return a concurrent edit.
That historical projection-only slice did not implement durable receipts; the current selected write commands now use shared owner receipts.

Admin SKU price upserts return the exact persisted row captured in the owner
transaction, after successful commit, rather than searching the variant's
prices again. Regional rows and concurrent later writes cannot substitute
the saved response. Price-list scope inheritance and validation occur under
the transaction's list lock, not from an earlier unlocked list snapshot.
The later selected native command slice adds receipt and optional expected-state CAS around this same owner transaction; evidence is in the active implementation plan.

- price-related service logic;
- pricing migrations;
- `PricingModule` and `PricingService`;
- typed resolver foundation `PriceResolutionContext -> ResolvedPrice` for
  deterministic price selection by `currency_code`, optional `region_id` and optional
  `quantity`, as well as explicit `price_list_id` overlay for active price lists
  without introducing a full promotions layer; the read-side now also returns
  a normalized `discount_percent` for sale rows and effective prices; the current
  resolver also accounts for host-provided `channel_id` / `channel_slug` and
  can select channel-scoped base rows / active price lists without transferring
  ownership of channel identity into the pricing boundary; contract validation requires
  a three-letter ASCII `currency_code`, rejects `quantity < 1`, does not allow
  passing `region_id`, `price_list_id` or `quantity` without `currency_code` and
  also rejects malformed explicit `channel_id`; pricing UI wrappers meanwhile
  validate this contract before falling back from native `#[server]` transport to GraphQL;
- typed percentage-adjustment contract in `PricingService`: the preview/apply helper
  for percent-based sale mutation now lives in the pricing boundary, and the legacy
  `apply_discount` remains a compatibility wrapper over the canonical base-price row;
  the typed adjustment path can now target not only the base row but also active
  `price_list` override rows, including channel-scoped canonical rows;
- pricing-owned read contract for active tenant-scoped price lists, so
  admin/storefront surfaces do not live on raw UUID-only selector semantics; now
  this read contract also carries typed rule metadata;
- first-class `price_list` percentage rules, so an active list can provide
  promotion-ready sale semantics over base-price rows even without explicit override rows;
- transport parity for admin-side `price_list` rule/scope mutation paths:
  future/expired lists and channel-scope mismatch must now be rejected without
  hidden fallback and without side-effect writes/mutations of override rows;
- the active price lists selector does not drift after scope save/clear: channel-bound
  lists disappear from other channels and return after scope removal;
- module-owned admin UI package `rustok-pricing/admin` for price visibility,
  sale markers, currency coverage inspection and operator-side effective price preview by
  `currency + optional region_id + optional quantity` via build-profile-selected native `#[server]`
  transport with a GraphQL selected path, as well as for authoring base variant price rows and
  active `price_list_id` override rows, including quantity tiers by `min_quantity` /
  `max_quantity`, and now also for typed percentage-discount preview/apply over
  canonical base row or selected active `price_list` override, plus for editing
  selected active `price_list` rule and channel scope on variant price rows / active
  price lists; channel scope authoring now takes selector options from
  `rustok-channel` read model, not from raw UUID/slug text inputs; the active
  `price_list` selector in the admin effective context also now
  recalculates from the explicitly selected `channel_id` / `channel_slug`, rather than
  living on a bootstrap snapshot of the host context;
- module-owned storefront UI package `rustok-pricing/storefront` for public pricing
  discovery, currency coverage, sale-marker visibility and effective price preview by
  optional route context (`currency`, `region_id`, `price_list_id`, `channel_id`,
  `channel_slug`, `quantity`) via native server functions;
  the effective context for channel-aware pricing is not constructed from a package-local
  fallback chain: locale remains host-owned, and channel override arrives only as an
  explicit route/server-function input or from the host `RequestContext`; the GraphQL selected path
  meanwhile also receives `available_channels` and channel-aware active
  `price_lists` via the storefront facade fields `storefrontPricingChannels` and
  `storefrontActivePriceLists(channelId, channelSlug)`, rather than degrading to an empty
  selector state; the pricing detail fallback also no longer lives on a generic
  catalog product contract and uses dedicated facade roots `storefrontPricingProduct`
  and `adminPricingProduct` to maintain `effective_price` parity for explicit
  `currency/price_list/channel/quantity` context; these facade roots validate the
  resolution context as strictly as `PricingService`, so context modifiers
  without `currencyCode` are not silently ignored; the generic `product` /
  `storefrontProduct` should be treated only as a catalog snapshot
  contract, even if they still carry `variants.prices` for compatibility;

## Selected Product identity (source continuation, 2026-10-30)

Canonical Pricing read/write factories now take the host-selected full Product runtime.
Embedded Product supplies the lean identity capability; external Product must register it
explicitly. Missing or malformed identity refuses before money IO without a local catalog
fallback. The same selection is retained through Commerce and native preparation/repricing.
External SKU authoring/legacy preview remains explicitly unsupported because its current
protocol locks local Product Variant rows. Read identity is not write CAS or eligibility.
See the [API](../CRATE_API.md) and [implementation plan](implementation-plan.md) for bounds,
context, source regressions and unexecuted release gates. This is not remote execution proof.

## Scope

- runtime dependencies: `product`, `region`; channel identity is core-owned;
- the module owns the pricing boundary and the operator UI surface for prices, including
  the base-price write path for variant pricing;
- the module now also owns the public storefront read-side pricing surface,
  which builds a pricing atlas over the published catalog and variant-level prices;
- the current active resolver uses deterministic precedence
  `explicit override row -> active price_list rule -> base prices`,
  then `exact region -> global` and `higher min_quantity -> lower max_quantity`;
  promotions over multiple list layers and outside the price-list boundary still
  remain a separate follow-up;
- GraphQL and REST transport for promotions/rules still remain in the
  `rustok-commerce` facade, but the base pricing write path and active price-list override authoring for admin are now moved to
  module-owned `rustok-pricing/admin` via native `#[server]` transport; the
  typed base-row percentage adjustment path with preview/apply semantics is also
  wired in; the parallel GraphQL facade now also holds admin pricing write surface
  for variant price updates, typed percentage-discount preview/apply and selected
  active `price_list` rule/scope updates, not just pricing-authoritative
  read roots; those GraphQL write adapters now call the typed owner-managed
  `PricingWritePort` rather than constructing `PricingService`;
- shared DTOs, entities and error surface come from `rustok-commerce-foundation`.
- `rustok-commerce` durable checkout pricing and REST/GraphQL storefront cart
  pricing consume the owner-managed `PricingReadPort` factory rather than
  constructing `PricingService`.

## Integration

- the module is part of the ecommerce family and must maintain its own storage/runtime boundary
  without returning responsibility to the umbrella `rustok-commerce`;
- transport and GraphQL are still published through `rustok-commerce`, while the pricing-owned admin/storefront
  UX is already published through `rustok-pricing/admin` and `rustok-pricing/storefront`,
  and the admin surface has already switched to build-profile-selected native `#[server]`
  data layer with a GraphQL selected path;
- cross-module contract changes must be synchronized with `rustok-commerce`
  and neighboring split modules.

## Verification

- `cargo xtask module validate pricing`
- `cargo xtask module test pricing`
- targeted commerce tests for the pricing domain when changing runtime wiring
- the current broad verification baseline for the pricing slice includes
  `pricing_service_test`, full `graphql_runtime_parity_test` and SSR suites
  `rustok-pricing-admin` / `rustok-pricing-storefront`

## Related documents

- [README crate](../README.md)
- [README admin package](../admin/README.md)
- [Commerce split plan](../../rustok-commerce/docs/implementation-plan.md)
- [`rustok-pricing` implementation plan](./implementation-plan.md)
- [Pricing Owner Port Error Safety](./pricing-owner-port-error-safety.md)
- [Admin GraphQL Error Safety](./admin-graphql-error-safety.md)
- [Storefront GraphQL Error Safety](./storefront-graphql-error-safety.md)
- [Storefront Native Error Safety](./storefront-native-error-safety.md)
- [Read Local Context](./read-local-context.md)
- [Write Local Context](./write-local-context.md)

## FFA separation for admin and storefront

The admin package now uses the `admin/src/transport.rs` facade and an explicit Leptos rendering adapter `admin/src/ui/leptos.rs`; the crate root only connects module layers and re-exports `PricingAdmin`. The storefront package already maintains the separation of `storefront/src/core.rs`, `storefront/src/transport/` and `storefront/src/ui/leptos.rs` with parity between native and GraphQL selected paths.


## Product error contract continuation (2026-10-18)

The existing explicit Product-service error adapter handles Product's generic Conflict as an
existing RichError Conflict with static copy and `PRODUCT_CONFLICT` code. It does not relabel it
as Validation or duplicate SKU/handle. This is exhaustiveness/classification source work only;
Pricing's wider error pipeline and runtime behavior are not certified by the Product slice.

## Pricing public error continuation (2026-10-18)

Canonical ports and direct service consumers now share the Pricing-owned Foundation/Core/Rich
classifier. Product native pricing and Commerce mutation public errors use static owner
presentation with fresh references; query failures retain owner retryability. Ten owner entry
logs no longer emit request payload. See the [current contract](pricing-owner-port-error-safety.md#nested-error-and-public-consumer-continuation-2026-10-18).
This is source-only, unintegrated work; five new Rust scenarios are unrun, and compilation,
mounted execution, and broader Pricing/Translation/price-list auditing remain open.


## Authoritative quote contract (2026-10-29)

The current canonical read contract is specified in [CRATE_API.md](../CRATE_API.md)
and the [implementation plan](implementation-plan.md#authoritative-quote-continuation-2026-10-29).
It adds bounded batch quotes and a Pricing-owned atlas projection, one Pricing
snapshot/time, small Product-owned identity checks, Channel/Region owner validation,
explicit unpriced items and source provenance. Percentage list sales do not stack or
raise an existing sale; unknown rules, unsafe data and winning ties refuse resolution.
Native/GraphQL atlas and quote DTOs are synchronized. Inspection rows never replace a
missing contextual effective price. Missing selectors use the current host channel,
not an implicit global override.

The prior read-side summary above does not establish durable write receipts, price
CAS, complete list-change events, tax/customer eligibility or runtime certification.
Those gaps are explicit in the crate README and active plan. Tests, Rust compilation,
PostgreSQL concurrency and mounted evidence are unrun for this continuation.


The two ignored standalone storefront process scenarios require explicit
`RUSTOK_PRICING_EVIDENCE_DATABASE_URL` and use exclusively acquired supervised
databases. The Product and Pricing children are registered before their
readiness probes; deliberate Pricing termination remains part of the outage
assertion, and outstanding socket/lock tasks abort on drop. The scoped Test
utilities CI type-checks this harness without executing the external processes.
