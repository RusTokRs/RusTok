# rustok-pricing / CRATE_API

## Public Modules

- `entities`: Pricing-owned persistence projections (`price`, `price_list`, translations).
- `migrations`: immutable ordered Pricing migrations and dependency descriptors.
- `module`: `PricingModule` registration.
- `ports`: owner implementations and compatibility exports of the canonical portable `rustok-pricing-ports` read/write traits, requests, snapshots and presentation.
- `services`: Pricing, Price List lifecycle and translation services.

## Platform Capability Bindings

- `PricingModule` implements `RusToKModule` and `MigrationSource`; slug `pricing`, kind `Optional`.
- Runtime dependencies: `product`, `region`. `PricingChannelRuntime` supplies selected Channel active-selection and native reference participants; the native Pricing `server` profile imports only Channel ports. The existing `service` composition root retains an explicit service-only native Channel dependency until its independent adapter is reviewed.
- Reverse Product lifecycle uses `in_process_product_pricing_port(product_reference, event_bus, channel_runtime)` with a selected native `ProductVariantPricingReferencePort` and the generic public `ProductPricingPort` contract. Borrowed transaction proofs precede price row IO and events; a missing or foreign authority refuses the operation. No Product runtime is imported by this adapter. Forward Pricing catalog reads, direct price revisions and Index baseline use selected Product public proof or composition-owned sources; Product runtime is dev-only in the Pricing owner.
- Canonical factories: `in_process_pricing_read_port(db, event_bus, product_runtime, channel_runtime, region_read_port)` /
  `in_process_pricing_write_port(db, event_bus, product_runtime, channel_runtime)`, retaining the full selected
  `ProductCatalogReadRuntime` and delegated `PortContext`. The `ports` module-path factories
  forward the same admitted wrappers, not raw services or a second resolver. Embedded SDK
  `PricingService::new(db, event_bus)` is an explicit baseline; host composition must bind its
  selected runtime with `with_product_catalog_read_runtime`. Region-scoped quotes require the
  selected `PricingRegionReadPort` (`rustok-region-ports::RegionReadPort`),
  installed by `with_region_read_port`; unscoped quotes need no Region.
  The admitted embedded quote function borrows the host snapshot and receives
  `Option<PricingRegionCurrencyTransactionRead>` explicitly. Neither path may
  construct a fallback Region owner.
- All nine admitted reads require a positive deadline of at most 30 seconds and bound waiting;
  this is not proof that dropping the future cancels SQL or network work. Metadata SDK
  list/detail/handle projections now take a full `PortContext`, not a fabricated actor/locale.
- `rustok-pricing-ports::PricingReadPort` operations: `resolve_product_price`, `resolve_product_prices`,
  `list_storefront_product_pricing`, `read_price_list_projection`,
  `list_active_price_list_projections`, `list_admin_product_pricing`, `read_admin_product_pricing_projection`,
  `read_storefront_product_pricing_projection`, `preview_variant_discount`.
- `rustok-pricing-ports::PriceListOwnerPort` publishes existing create/update/delete
  identity and localized-copy lifecycle contracts and DTOs. Native owner
  implementation and the Translation journal remain in Pricing. No production
  mounted CRUD consumer was identified; the native factory and its admitted
  contract are retained for actual callers, not fabricated host wiring.
- Native Pricing Admin selects the host's optional Pricing read/write ports for
  all its read and write operations; no local Pricing or Product
  runtime import in its SSR graph. The four writes carry the original admitted
  tenant/actor/request context plus one command identity and bounded wait.
  The native owner now persists receipts. The legacy UI uses a fresh key per invocation, so a timed-out keyless caller must refresh before issuing a new command.
- `rustok-pricing-ports::StorefrontCardPriceReadPort` is the separately scoped
  storefront display-price read. It accepts 1–48 Product IDs from a delegated
  catalog caller, checks the active tenant Channel and all SKU identities, and
  returns one ordered optional price per Product. Exact decimal gRPC is opt-in;
  quotation and write ports are not exposed by this service.
- The embedded `PricingService::read_storefront_variant_base_prices` is the
  non-serving input for Index M8. It accepts the same trusted read context and
  Product batch with one explicit currency, and returns one
  `StorefrontVariantBasePriceItem` per owner-verified Variant, sorted by Product
  and Variant ID. Each entry carries an exact base price or explicit absence.
  It applies the existing storefront card channel policy for each SKU, without
  collapsing variants to a Product minimum. It does not include price lists,
  quantity/region rules, or act as a quote, a persisted Index projection, or
  a new gRPC operation. The separate
  `PricingService::read_versioned_storefront_variant_base_prices` returns
  `VersionedStorefrontVariantBasePriceItem` with the same price/absence and a
  positive Pricing-owned SKU revision from one read-only PostgreSQL snapshot.
  Missing counters default to 1; missing storage fails the read. The ordinary
  card and unversioned Variant APIs do not require this migration.
  `PricingService::read_storefront_variant_base_price_snapshot` also retains
  the admitted tenant, canonical Channel ID and slug, and normalized currency,
  even for an absent price. A reader cannot replace the scope or rows of that
  snapshot before passing it to the non-serving Index adapter.
  The embedded reconciler can intersect that snapshot with pending Pricing work,
  and complete the exact revisions only after every configured Index context
  verifies and commits the exact current rows or tombstones. Replaying a
  terminal Index receipt does not prove that the revision is still current.
  The admitted scope set must exactly match preprovisioned PostgreSQL
  configuration and Index storage identity; completion fences both. These
  methods do not expose global SKU enumeration, a transport port,
  a new claim or an event contract. The embedded discoverer pages the
  selected Product Variant replay owner, verifies the tenant and cursor,
  then intersects only those identities with pending Pricing revisions.
  Its results are work hints, not mutation authority. The deletion path
  reloads exact Product tombstones and proves the absence of all Pricing
  base rows at the pending revision. That proof can be attached to an owner-
  admitted snapshot for the same tenant and explicit Channel/currency scope.
- `rustok-pricing-ports::PricingWritePort` operations: `upsert_variant_price`, `set_price_list_scope`,
  `apply_variant_discount`, `set_price_list_percentage_rule`.

## Domain Collaborations

- Product owns stable SKU UUIDs and Product membership. Pricing obtains the small,
  tenant-scoped `ProductVariantIdentityReadPort` projection; quote validation does not load
  a complete merchandising document per SKU or read Product's private tables. The capability
  comes from the selected Product runtime. Responses must include exact tenant, ordered SKU
  set and optional expected parent before Pricing can read tenant-less price rows. External
  capability absence/failure never selects local Product. Inspection pages share that selected
  owner (at most 48 Products / 256 SKUs each); admin catalog metadata is not quote authority.
- SKU price writes/legacy discount preview still depend on local Product Variant locks. External
  Product profiles receive an explicit non-retryable capability refusal; lean read identity is
  not remote write CAS, an eligibility grant or a reservation.
- `ChannelReadPort` completes ID-only/slug-only selectors and rejects contradictory,
  foreign, missing or inactive channels. No explicit selector means the supplied context's
  channel, not a UI-invented default or an implicit global override.
- `RegionReadPort` validates region ownership and currency. Pricing does not own region
  lifecycle or compute taxes.
- `rustok-core::money` owns currency normalization, exponent, exact minor-unit
  representability and rounding. Legacy two-decimal mirrors are never quote inputs.
- Commerce publishes the GraphQL adapters (`storefrontPricingCatalog`,
  `storefrontPricingProduct`, `adminPricingProduct`) and consumes the owner port for
  cart/checkout pricing. Next and Leptos use the same owner catalog/quote projections.

## Minimum Contract Set

### Input DTOs/Commands

- `ResolveProductPriceRequest`: Variant UUID, optional expected Product UUID, currency,
  optional region/list/channel ID/channel slug/quantity. An absent price is
  `NotFound` with code `pricing.price_not_found`; missing identities are different errors.
- `ResolveProductPricesRequest`: optional expected Product UUID, **1–256 unique non-nil
  Variant UUIDs**, shared `PriceResolutionContext` in `pricing`.
- `ResolvedProductPricesSnapshot`: normalized context, one UTC `resolved_at`, ordered
  `items` containing canonical Product/Variant UUIDs and an optional `ResolvedPrice`.
  `price: null` is an authoritative unpriced SKU, never an identity/transport refusal.
- `ResolvedPrice`: exact decimal amount/compare-at, actual rounded discount percentage,
  sale flag, selected row scope/tier/list and `PriceResolutionSource` (`base`,
  `price_list_override`, `price_list_rule`) with the real price-row UUID and applied rule.
- `ResolvedProductPriceSnapshot`: the same price/source plus mandatory canonical Product/Variant UUIDs,
  normalized request context and resolution time, including for variant-first input.
- `StorefrontProductPricingListRequest`: locale fallback, channel selector, page/per-page;
  **1–48 Products per page**. Actual SKU counts and unscoped base-price currency/sale
  coverage are inspection data, not context-specific selling quotes.
- `StorefrontProductPricingProjectionRequest`: handle, locale fallback, optional public
  channel ID/slug. Public Product visibility remains Product-owned.
- `UpsertVariantPriceRequest`: Variant UUID, currency, amount/compare-at, optional list,
  channel ID/slug and minimum/maximum quantity.
- `ApplyVariantDiscountRequest`: Variant UUID, currency, percentage and optional list/channel.
- `SetPriceListPercentageRuleRequest`: Price List UUID, optional adjustment percentage,
  locale fallback. `None` clears the rule.
- `SetPriceListScopeRequest`: Price List UUID and optional channel ID/slug. There is no
  customer-group field in the current model.

### Domain Invariants

- No floating-point money arithmetic. Decimal boundary values must satisfy the canonical
  money owner's currency and exact minor-unit contract; zero is a real price.
- Quantity is a positive 32-bit integer, defaulting to one only when omitted. Nil UUIDs,
  duplicate/oversized SKU sets and malformed contexts are rejected before price lookup.
- Quote reads are deadline-bounded, at most 30 seconds. Pricing loads at most **4096 + 1**
  candidate price rows; overflow refuses the read rather than truncating a quote. Public
  catalog inspection has its own **16,384 + 1** base-price row probe.
- Price List lifecycle/rule metadata and prices share one Pricing transaction/snapshot:
  repeatable-read/read-only on PostgreSQL/MySQL, a read transaction on SQLite. A single
  captured UTC time uses `starts_at <= time < ends_at` for list eligibility.
- Embedded named catalog ranking can reuse the Pricing resolver inside the
  host's read-only PostgreSQL snapshot. The host admits the named Channel and
  any selected list for the audience; Pricing verifies tenant-owned SKU
  references, the channel context, the active list window and the read deadline.
  An explicit Region must belong to the tenant and match the currency. Pricing
  reads the Region owner's currency in that same transaction; the winning row
  can be region-specific or have no Region under normal quote precedence.
- Priority: explicit selected-list override; otherwise matching base row with an eligible
  list rule, otherwise matching base row. Row specificity is channel, region, higher
  minimum quantity, lower maximum quantity. An authored minimum-one tier still outranks
  an untiered base row. Equal winning priority is a conflict, not a UUID tie-break.
- Percentage list sales do not stack: offer = rounded percentage of regular reference
  (`compare_at`, otherwise current amount); the lower of current amount and offer wins.
  A weak/rounded-away discount cannot raise or relabel an existing sale. Sale flags and
  discount percentages describe final rounded money. Overrides are not discounted again.
- Unsupported/partial rules and invalid applicable stored prices fail closed. A missing
  quote cannot select another currency, SKU or raw catalog row.
- Quotes observe Pricing state; they do not reserve prices, stock, Product identity,
  eligibility or a cross-owner transaction. Checkout must revalidate/reprice.
- Client projection guards check quote-versus-inspection mode, currency/quantity,
  quote context/time presence and effective-price currency agreement. They neither
  recalculate money nor replace Channel/Region/Product owner validation. GraphQL
  errors accompanying partial Next data are failures, not successful not-found reads.
- Native Pricing admin active-list/bootstrap selectors delegate to the same canonical
  list port with trusted tenant/actor/locale/correlation/deadline context. Explicit
  selector halves are completed by Channel, never by the host's other selector half.

### Events / Outbox Side Effects

- Price writes publish existing `PriceUpdated` events transactionally with price rows.
- Reads publish no mutation events and introduce no quote cache.
- The four native selected write-port operations admit a durable owner receipt
  before live writes, commit the response in the same transaction, and replay
  completed success/failure by exact tenant, actor, operation, key and request.
  Known rollback releases retryable failures; a timeout/unknown commit retains
  its receipt fence. The exact optional expected price/list state is compared
  under the native owner lock before mutation. No ABA/monotonic revision claim.
- Price List operational scope and percentage rule changes emit sealed
  `pricing.price_list.scope_changed` / `pricing.price_list.rule_changed` facts in
  the same transaction. Scope mutation proves the tenant of every affected SKU
  through the selected nonlocking Product native reference, without taking the
  inverse SKU lock. These facts do not fabricate base-price revision changes:
  the current Index base-price fence excludes Price List rows, and contextual
  quotes read the current Pricing owner. No separate contextual quote cache or
  unmounted list-lifecycle consumer is claimed.

### Errors / Failure Codes

- Canonical `PortErrorKind` classification and safe `PricingPublicError` presentation remain
  shared by native and GraphQL boundaries; payloads/SQL are not public messages.
- Price-list write port entry logs use the shared bounded Pricing diagnostics.
  They do not log tenant, channel or price-list identifiers as payload fields.
- `pricing.product_identity_capability_unavailable`: selected Product lacks lean SKU identity;
  `pricing.product_write_capability_unavailable`: no supported external SKU write/preview
  protocol. Both are Unavailable/non-retryable, publicly `PRICING_CAPABILITY_UNAVAILABLE`.
- `pricing.variant_identity_invalid`, `pricing.catalog_identity_invalid`: malformed selected
  owner response; no price-row IO or local substitution.
- `pricing.price_list_not_found` is a selector refusal, not an absent Product success response.
- `pricing.price_not_found`: single-SKU price absent after valid ownership/context checks.
- `pricing.variant_not_found`, `pricing.variant_product_mismatch`: identity refusal, never unpriced.
- `pricing.price_ambiguous`: equal-priority price rows; operator correction required.
- `pricing.stored_data_invalid`: unsupported/inconsistent persisted pricing data.
- `pricing.price_row_limit`, `pricing.catalog_price_row_limit`: bounded read refused, not truncated.
- `pricing.channel_invalid`, `pricing.channel_mismatch`, `pricing.region_invalid`,
  `pricing.region_currency_mismatch`: rejected owner scope, not base-price fallback.
- `pricing.resolution_timeout`, `pricing.deadline_invalid`: enforced quote/read budget.
- Generic storage/domain failures retain owner kind, code and retryability through the
  canonical policy. GraphQL public presentation remains static and correlation-safe.

## Known Limitations / Pending Implementation

The native command receipt/CAS and operational Price List event slice is
implemented; see the current plan for executed evidence and limits. Remote
write transport, monotonic revision/ABA checks, unmounted Price List lifecycle
CRUD events, contextual cache delivery, installed-state diagnosis/repair,
customer-group eligibility, tax-inclusive quote policy and general promotions/
stacking remain separate.
Product's sparse-tuple storefront selection, route/context hardening, live quantity refresh
and cart-context handoff remain in the Product implementation plan.
