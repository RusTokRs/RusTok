# Implementation Plan for `rustok-product`

> Canonical large-reference hardening is tracked in
> [reference-hardening-current.md](./reference-hardening-current.md). That cursor is authoritative
> for cross-module parity with the source-certified Blog v1 reference; this long-form plan remains
> authoritative for Product feature delivery and runtime evidence.

For product options, start with the [catalog vocabulary](../README.md#attributes-options-and-variants)
and follow [Variant axis delivery](#variant-axis-delivery). The dated reviews below
record separate work with their own scope and evidence.

## PostgreSQL translation fixture ownership — 2026-12-24

The six Product, Variant, Attribute, AttributeValue, AttributeSchema and
CategoryForm server translation contracts now use the shared
[owned PostgreSQL fixture](../../../utils/rustok-test-utils/docs/implementation-plan.md#database-isolation),
following Product Image. Their primary pools and two independently opened
replica pools are acquired and registered by that fixture. No database is
dropped before an exclusive creation succeeds. The seven tests require an
explicit `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` pointing to a disposable
PostgreSQL admin environment, with no implicit localhost fallback. Owner
migration, tenant isolation, revision conflict, replay and business
assertions are unchanged.

Verification of the seven ignored server targets is pending. Use their
existing manually dispatched Product Translation PostgreSQL Evidence workflows,
or one maintainer invocation against an explicitly disposable server:

```sh
cargo test --locked -p rustok-server --no-default-features --features mod-product \
  --test product_product_translation_target_postgres \
  --test product_variant_translation_target_postgres \
  --test product_attribute_translation_target_postgres \
  --test product_attribute_value_translation_target_postgres \
  --test product_attribute_schema_translation_target_postgres \
  --test product_category_form_translation_target_postgres \
  --test product_image_translation_target_postgres \
  -- --ignored
```

Record the tested revision and the result of every target; compiling without
executing the ignored tests is not owner evidence. No broad server or
workspace run is required for this fixture-only change.

## Cross-owner public contract inventory — 2026-12-23 (CodeGraph audit)

Reviewed base `abf061b9e1`. This is a boundary audit and an open migration
queue, not certification of Product business logic, UI parity or detached
deployment. Automation/Workflow are excluded from behavioral review. Refresh
the graph and compare the actual selected feature profiles before each cutover.

### Evidence and coverage

- Existing CodeGraph index synchronized 243 changed files. It reports 11,272
  files, 263,676 nodes and 1,029,816 edges, with 929,663 unresolved references
  across the repository. Exact callers were checked after synchronization.
  A cross-boundary Rust edge export produced 9,267 candidates; common method
  names, trait dispatch, inline tests and inferred imports produce false
  edges. Do **not** treat that count as dependency pairs. Each finding below
  is corroborated by a concrete source path or a declared owner contract.
- At the audit base, compare locked Cargo metadata for **all workspace packages**,
  not just the native-owner FBA rows: 14 other packages declared a normal/build dependency
  on Product runtime. Four are native domain owners (Commerce, Marketplace
  Listing, Product Bundles, Product Relations); three are host/schema
  composition (server, Distribution, migrations); the remaining seven are
  native SSR UI packages (Inventory Admin, Pricing Admin, Product Admin,
  Cart Storefront, Pricing Storefront, Order Storefront, Product Storefront).
  Product Admin/Storefront are the same owner's UI, not two foreign domain
  owners. Pricing and Inventory domain roots import Product ports only.
- Product's declared outbound runtime edges are Flex and Events. Flex is
  **migration-only** (workspace defaults disabled); Events is **service-only**.
  Public direct ports: Channel, Flex, Media, Pricing, Search, Taxonomy.
  Product's package requirement on Taxonomy is not a Cargo runtime import.
- Cross-check real calls, direct foreign-table SQL, owner DTO/trait definitions
  outside `ports/`, raw reference helpers, runtime fallback construction,
  cross-owner foreign keys, lifecycle events and ADR obligations. In particular,
  a **missing** dependency such as Brand validation cannot appear in a Cargo
  dependency graph. CodeGraph misses dynamic dispatch and SQL-built edges;
  source and manifest review supplement it, not the reverse.

### Schema, Media and Shipping Profile contract cutover (2026-12-23)

- Five existing interfaces are now declared in the pure Product ports package, with
  the same wire shapes and receipt-key namespace. Lifecycle SQL uses private
  owner row projections mapped into the public DTOs; ORM derives are absent from
  the public declarations. Owner validation, receipt admission, SQL, and Media
  maintenance behavior remain in the runtime.
- Commerce now imports Product ports as a normal optional server dependency.
  Its mounted GraphQL schema operations, admin Media maintenance and Shipping
  Profile implementation use those declarations directly. Product Admin native
  schema handlers resolve the selected read/write capabilities from host runtime
  composition and fail closed if absent, even if a Taxonomy factory exists.
- Existing index caller trace: `service_from_context` → `native_context` →
  17 handlers; the trace was stale after editing and was checked against current
  source. No full graph rebuild or claim of independently deployed schema RPCs.
  Category image command, direct pure host publication for arbitrary independent
  consumers, Taxonomy native transaction contract, and storefront fallbacks
  remain separate. Full reviewed inventory: 59 public pairs, 60 runtime pairs;
  20/27 strict package layout from previous check, unchanged scope.
- Verification: default native server library (including SSR) compiled in 4m07s.
  Product lib: 334 passed, two opt-in tests ignored. Product ports lib: 67 passed,
  including the original caller-key digest golden vector, bounded JSON precision
  and strict lifecycle DTO serialization. Product Admin SSR lib: 179 passed
  (including missing selected schema provider with a Taxonomy factory), three
  existing UI source-string tests failed on unchanged files:
  `catalog_quick_and_bulk_actions_share_the_durable_serial_dispatch`,
  `media_recovery_is_mounted_before_the_document_lock_and_fences_settlement`,
  and `mounted_document_save_and_retry_share_immutable_owner_gateway`. The
  expected literals were absent on the pre-change HEAD as well. 94 source
  mutation tests passed, one older catalog schema fixture failed on its
  existing transaction-source marker. Updated targeted schema read/write,
  lifecycle, attribute validation, Shipping Profile, Media retention, Admin
  boundary and receipt guards passed; older broad catalog/media-price/Taxonomy
  source checks still report unrelated pre-existing marker drift. No full
  workspace test, PostgreSQL execution or browser runtime proof is claimed.
  Base and gRPC-client Product ports normal/build Cargo graphs are free of
  Product runtime and ORM/SQLx. Architecture table and staged remediation gate
  passed.


### Mounted Cart, Pricing and Product Storefront selection (2026-12-23)

- Existing CodeGraph caller queries on the audit index found eight Pricing
  Admin callers of `product_read_runtime` and five Product Storefront callers
  of its same-named helper. The index is stale after changes; current source
  confirms all five production embedded Product fallback constructors in the
  four native UI packages are gone. The remaining constructors in Pricing
  Admin are deliberate owner test fixtures.
- The host publishes explicit optional pure Product read and schema-read
  capabilities, the selected Product pricing proof bundle, selected Pricing
  read and Inventory availability ports. None is authoritative, not a reason
  to rebuild an embedded owner. A synthesized Pricing read port remains only
  in its optional output slot; the legacy bare Arc remains an explicit input.
  Commerce mounted checkout/REST/GraphQL honor present None, preserving
  detached explicit-port compatibility when the optional slot is absent.
- Cart creates one workflow from those selected ports for add and decrement
  (quantity-one removal still needs only the selected Cart owner).
  Inventory checkout uses the same durable storage and event bus while
  synthesizing its Product-dependent binding per host, not retaining a stale
  Product selection from an earlier host. Explicit server-owned Inventory
  runtime is preserved.
- Pricing Admin uses the explicitly selected pricing proof bundle, including
  native write/revision participants only when present. Pricing Storefront
  and Product buyer quote/recommendation pricing use the selected Pricing
  reader. Product Storefront catalog read/schema/facet paths use pure
  contracts; the existing same-owner runtime remains for decorated detail
  and selected catalog-list execution. Missing deployment Product binding
  refuses all native buyer entry points after request/Channel admission.
- Locked metadata: other workspace packages with normal/build Product-runtime imports
  decreased from ten to seven (Cart Storefront, Pricing Admin, Pricing
  Storefront removed). Cart Storefront also imports Inventory ports rather
  than the Inventory owner. Pricing Admin tests retain Product as a dev fixture.
  The domain-owner inventory remains 59 public / 60 runtime pairs
  (reviewed), because these are UI package edges. The canonical table matches
  locked metadata. No claim that Commerce's transitive runtime graph is gone.
- Native default server library and SSR compiled with locked metadata (2m31s).
  Five targeted source guards plus checkout execution admission and shipping
  transport parity passed. All 18 source mutation regressions passed, including
  explicit None refusing a legacy bare Pricing provider. The older native
  checkout catalog source guard expects `CheckoutPlanBuilder::new`, absent
  in the unchanged staged checkout implementation. The architecture table and
  staged remediation gate passed. The focused server host-composition test
  command was interrupted during cold test-profile dependency compilation
  (exit 130), before any host tests executed, to avoid spending the remainder
  of this slice on a full default server test build. No additional Cargo
  process remains; built dependencies stay in the primary target for reuse.
  New host-selection, Cart absence and Pricing Admin absence regressions are
  authored, not executed. No host or browser runtime result is claimed.


### Product ↔ Taxonomy native collaboration and Category Image admin port (2026-12-23)

- The pre-change CodeGraph index traced category-image read/write to the same
  admission function. Dynamic dispatch was not visible as direct calls to the
  Distribution adapter, so current source and Cargo metadata were checked too.
- The existing Product-owned [Taxonomy collaboration](../ports/src/taxonomy.rs)
  is now declared entirely in Product ports. Generic borrowed pool/transaction,
  error and already-admitted image scope types are chosen by native composition.
  Private Product runtime supplies the concrete SeaORM/CommerceError aliases and
  maps missing optional capabilities to the same retryable dependency failure.
  Distribution implements the canonical public trait. All category/term DTOs,
  ordering, hierarchy, revision, and transaction semantics are preserved; no
  remote transaction or duplicate persistence path was introduced.
- [Category Image admin](../ports/src/category_image.rs) is a separate public
  read/write contract with exact full-width revision and authenticated host
  facts. GraphQL and native Admin use the explicit optional host capability,
  not a Product runtime helper. Final host composition installs it after
  policy and Media retention registration. The implementation reuses the exact
  selected native Product command Taxonomy participant; it never constructs a
  second via a factory. External or missing Product/Taxonomy capability is
  refused. Tenant, direct-user, Products/Taxonomy permission, effective module
  policy, Media-read permission, category identity and CAS are retained.
  The default image route remains legacy/staged exactly as before; this work
  does not enable a retention deployment or change its transaction boundaries.
- Product ports base and gRPC-client normal/build Cargo trees remain free of
  Product and Taxonomy runtime, SeaORM and SQLx; a pure dummy implementation
  covers borrowed transaction and default-unavailable capability. Reviewed
  inventory remains 59 public / 60 runtime domain-owner pairs, because Product
  already depended on Taxonomy ports. The canonical table matches metadata.
  No independent package deployment, remote category-image RPC or PostgreSQL
  execution is implied.
- At the refreshed merge base `1469fef166`, the full server library check
  reached the server and exposed an independent OAuth code-generation error
  conversion. The targeted safe internal-error mapping is in separate commit
  `1197b4d623` (no OAuth semantics changed); the failed compiler was stopped
  after reporting that blocker. All six directly relevant source guards and
  four new mutation regressions passed; architecture table and staged
  remediation gate pass. The batched Product/ports/Distribution tests completed:
  337 Product unit tests, 68 portable Product ports tests, 8 real Taxonomy
  integration tests and 100 Distribution unit tests passed (513 passing total;
  six ignored). The real category-image integration drives the selected admin
  port against the existing structural Product row, checks exact CAS conflict
  and deletion refusal, and retains the lower-level tests; tag insert rollback,
  category copy/move, and same-ID owner projection are green. One unchanged
  Distribution Index bridge unit test
  `selected_product_and_channel_bridge_registers_channel_admission_and_convergence_work`
  failed expecting 3 admissions, observing 2 in the selected mod-product test
  profile. No changed registration logic touches that assertion. No PostgreSQL
  or browser runtime result. Final locked offline server library and SSR
  compilation after the OAuth error-mapping fix passed (4m28s) with the
  exact committed public-contract implementation. No parallel Cargo process
  or extra target directory remained.

### Selected Product command, schema, Media and checkout host bindings (2026-12-23)

- CodeGraph on the existing index reported the GraphQL query import of
  `product_command_runtime` but not the direct Rust call edges; the old checkout
  input symbol was not indexed. Current source callers and Cargo metadata
  were cross-checked rather than interpreting unresolved graph edges as absence.
- Commerce REST/GraphQL lifecycle commands and Product Admin native SKU/axes operations
  consume `ProductCatalogCommandPort` from the selected optional binding. Schema read/write
  and attribute lifecycle use the selected public schema bindings; REST Media maintenance
  consumes the selected public maintenance port. Host publication occurs after Product Brand,
  Shipping Profile and Media collaboration is composed. Explicit None takes precedence over
  a legacy concrete owner, including when the deployment does not select Product. Explicit
  older embedded fixtures can still supply a runtime carrier to Commerce; detached GraphQL
  construction remains isolated to the no-host/no-runtime-data branch.
- REST, GraphQL and native Order checkout now share one `StorefrontCheckoutRuntime` with
  the selected optional pure Product read port. The previous duplicate runtime-bearing
  completion APIs and direct Order Storefront Product dependency are removed. Fresh planning
  still uses the selected Pricing, Region, Inventory and Cart capabilities; exact admitted
  completed checkout recovery works without Product or Inventory, while changed requests,
  missing Cart authority and fresh operations cannot bypass the journal. No new remote
  checkout or transaction protocol.
- Remaining direct normal/build Product runtime carriers: Commerce, Distribution,
  migrations, server, Product Admin, Product Storefront (six, down from seven).
  The last two are same-owner UI; the middle three compose owners and migrations. Commerce
  still uses a concrete Product read carrier for Cart/shipping repricing, native proof and
  decorated catalog detail/list; its detached adapter construction and runtime error
  reexports remain. Reviewed native owner counts remain 59 public / 60 runtime pairs.
  Do not infer that Order or Commerce's transitive Cargo graph is Product-runtime-free.
- Scoped Commerce library run: 378/384 passed. Five failures concern unchanged
  module metadata, migration ordering and Fulfillment Admin routes. The sixth
  stopped at the existing payment-collection reuse without Region assertion,
  before the modified checkout path. Its implementation still reprices using
  a Product runtime carrier before looking up the reusable Payment collection;
  review that path together with Cart/Pricing selected capabilities, preserving
  the exact cart/amount/currency admission rather than bypassing a stale quote.
  The pre-change suite was not rerun. The new refusal/replay assertions were
  moved to the passing guest checkout fixture.
- The focused rerun passed 32 Commerce library tests (including missing Product/
  Inventory refusing fresh work with no journal mutation; exact authorized
  completed replay; changed request and lost guest capability refusal; unchanged
  journal), four integrated REST/GraphQL failure-contract tests (pure command
  slot without concrete command runtime, authoritative explicit absence despite
  alternate inputs, safe public errors), and all 19 Product GraphQL parity
  cases on the final compiled test binary. Two stale fixtures were corrected:
  real selected Shipping Profile admission and current category move revision /
  destination-sibling preconditions. All 19 foreign-actor operations now execute
  independently so one GraphQL validation or non-null error cannot mask the
  other operations. Total: 55 focused Rust tests passed; no broad green claim.
- 15 affected source guards and 40 corresponding mutation regressions passed;
  18 additional Pricing identity mutation cases passed. The broad storefront
  transport handoff verifier still expects two Payment presentation helper names
  absent on unchanged HEAD. Other unrelated older catalog/runtime and AI/lifecycle
  guard markers are not certified here. The locked architecture table and staged
  remediation gate passed. Final locked offline server library compilation
  (default native SSR profile, including Product Admin and Order Storefront)
  passed in 3m29s; existing unused/dead-code warnings remain. The host
  composition pointer assertions were authored, not executed as server tests.
  No PostgreSQL, browser or external owner RPC proof.

### Commerce read and Pricing/Inventory selected capability cutover (2026-12-23)

- CodeGraph caller query for the old resolver-scoped Product runtime reported
  no indexed definition; the current factory query found the explicit detached
  Commerce baseline and the test-only HTTP baseline among Pricing owner
  consumers. Current source, host composition and locked metadata were checked
  in addition to graph edges. Mounted Product/Cart/Pricing routes must not
  manufacture a second local owner.
- Commerce HTTP and GraphQL runtime data no longer require or store
  `ProductCatalogReadRuntime`. Ordinary catalog/admin/brand/recommendation reads
  and structural Bundle/Relation proofs select explicit public capabilities.
  [Filtered list and stock-hydrated detail](../ports/src/storefront_catalog.rs)
  are published as pure declarations; the old Product list wrapper moves
  unchanged (tag and price echo verification), and the Product owner's detail
  adapter delegates to its existing exact stock/tenant/channel/deadline
  implementation. Native Product Storefront uses the same optional list/detail
  binding. Legacy HTTP list also has an explicit optional binding.
- Cart add, quantity and context updates take the host's selected Product,
  Pricing and Inventory availability ports. Cart context planning keeps the
  complete original guard, bounded batch price observation and single Cart
  command. An empty Cart can prepare context without a Pricing provider;
  nonempty SKU groups require Pricing. Payment preparation reprices with the
  selected Pricing reader, not a new local Pricing service with a different
  Region binding. Reuse still occurs only after Cart admission and repricing;
  fresh payment collections still require the selected Region metadata reader.
- Commerce pricing queries, discount preview and all four typed pricing writes
  now take the selected Pricing owner capabilities. Host composition publishes
  optional Pricing read and write ports from the same selected Product proof,
  Channel and Region inputs; a custom bare read (or write) override is not
  permission to synthesize the other local owner. Explicit absence is
  authoritative and request inputs cannot override mounted schema data.
  Only explicit detached schemas compose the baseline; legacy explicit Product
  runtime inputs remain recognized for fixture compatibility when no optional
  public slot exists. Pricing read/write traits still live in the Pricing root;
  this is host selection, not full Pricing package extraction.
- Six direct normal/build Product-runtime importers remain: Commerce (domain
  DTO/error compatibility, detached owner construction, other owner-service
  surfaces), Distribution, migrations, server, Product Admin and Product
  Storefront. The two latter packages share the Product owner. No wholesale
  transitive decoupling is claimed. Reviewed inventory 59 public / 60 runtime
  domain pairs remains unchanged; no new package or remote transport.
- Verification: one grouped locked offline run built Commerce and Product
  ports and executed the relevant Product/Pricing/Cart/payment cases:
  86 Commerce library and 9 Product ports tests passed (including exact
  list scope, empty vs populated Cart with missing Pricing, fresh checkout
  missing Product/Inventory/price provider, refusal without mutation and
  exact authorized replay). The prior red REST payment reuse/Region test
  now passes. Two integration regressions were diagnosed: mounted Brand
  reads were eagerly requesting the EventBus even with a selected read
  port; its lookup is now lazy on the detached branch only. The GraphQL
  payment fixture previously disabled both the Commerce Region reader and
  Pricing Region authority, which are distinct capabilities. With Pricing's
  selected Region proof, fresh Payment metadata fails without its Region
  owner, while exact collection reuse succeeds. With neither Region
  authority, quote/reuse fail closed. After these corrections the selected
  integration binaries passed **5/5** failure-contract and **43/43** GraphQL
  parity tests (using the configured 8 MiB Rust test stack). In total 143
  distinct scoped Rust tests passed across the group and focused rerun.
- 14 affected source guards and all 36 source mutation tests passed. Broader
  existing checks retain unrelated drift: Commerce runtime smoke's Inventory
  trace operation marker and the Index parity verifier's old Product SQL count
  marker on unchanged owner code; older Pricing diagnostic guards still name a
  removed `src/ports.rs` file. No broad green claim. Locked base and gRPC-client
  normal/build trees of Product ports exclude Product/Taxonomy runtimes,
  rustok-core, SeaORM and SQLx. Architecture inventory/table and staged
  remediation gate passed. No PostgreSQL, browser or external provider
  execution proof. The resumed locked offline default server library/native SSR
  check passed (1m 34s); full server unit compilation was not attempted.
- Next: Pricing read/write declarations and their DTOs remain rooted in
  Pricing runtime despite selected binding; CodeGraph also identifies the
  Pricing Admin discount, inspection and active-list adapters composing their
  selected Product proofs. Review public Pricing capabilities and Commerce's
  detached Product factories, DTO/error/query-builder reexports, followed
  by Product lifecycle/FK residuals instead of introducing another owner
  runtime carrier.
- Follow-up: [portable Pricing read/write declarations and selected native readers](../../rustok-pricing/docs/implementation-plan.md#portable-pricing-readwrite-declarations-and-selected-native-readers-2026-12-23)
  now publish the quote/command traits and DTOs. Product Storefront, Cart Storefront,
  Pricing Storefront and Product Relations no longer directly depend on Pricing
  runtime. Pricing Admin consumes selected read capability. Product audit remains
  open for hidden FK lifecycle and detached Product compatibility edges.


### Open work (rank by risk and actual consumption, not by import count)

| Priority / direction | Concrete operation and evidence | Public contract migration / acceptance |
| --- | --- | --- |
| **P0 Product ↔ Brand (native admission and lifecycle implemented)** | [Brand ADR](../../../../DECISIONS/2026-11-04-hybrid-brand-catalog-and-product-binding.md#2-rustok-product-owns-product-to-brand-bindings) requires selected tenant-active Brand validation before assignment and `BrandDeleted` cleanup. On the audit base, CodeGraph identified `sync_product_brands_in_tx` as called by `create_product` and `update_product` ([commands.rs:296,709,1196](../src/services/catalog/commands.rs)); it checked not-nil, duplicates and primary only, inserting `brand_id` without a Brand read. `product_brands` has Product FK but not Brand FK ([migration](../src/migrations/m20261104_000039_create_product_brands.rs)). CodeGraph's only actual `BrandReadPort::validate_brand_ids` caller is the Commerce storefront **filter**, constructing BrandService locally ([product_catalog.rs:205](../../rustok-commerce/src/graphql/product_catalog.rs)), not Product owner write. [On the audit base, Brand deletion](../../rustok-brand/src/services/brand/commands.rs#L224) deleted and committed without a BrandDeleted publication; no matching consumer/event was found. | Native slice publishes the storage-free [Brand reference read](../../rustok-brand/ports/src/lib.rs) and explicitly selects it inside Product owner composition without a hard deployment cycle. Every link write now invokes admission in the same transaction, before replacing links (Brand requires Product today; empty association lists remain valid when Brand is absent). Native admission rejects foreign, missing, inactive and unavailable providers before new assignment. Sealed BrandDeleted delivery is required; selected Product handles it in bounded native transactions, removes only matching tenant links, preserves or deterministically promotes primary, advances Product revision and publishes normal ProductUpdated/Index refresh. Replay finds no link and emits no extra revision. The existing `catalog_service_handles_product_brands_lifecycle` test **passed 1/1** on the audit base ([fixture](../tests/product_brands.rs#L544)): it creates random Brand UUIDs without a Brand table/provider and explicitly expects persistence. That is reproduction of the missing admission, not validation success. The obsolete positive fixture has been replaced with the real selected Brand authority. Legacy invalid associations and remote lifecycle remain unverified; current Brand filter uses Product owner membership rather than a materialized Brand facet. Also resolve Brand's separate category identity policy: [assign_brand_category](../../rustok-brand/src/services/brand/commands.rs#L268) checks a nonnil category UUID but no selected category authority. Determine whether the reference is canonical Taxonomy or Product category before publishing the relevant port. |
| **P0 Inventory Admin → Product / Product Admin owner UI (native bypass removed)** | CodeGraph: `product_catalog_service_from_context` → `inventory_products_native` and `inventory_product_native` ([native_server_adapter.rs:301,626,694](../../rustok-inventory/admin/src/transport/native_server_adapter.rs)). Each constructs `CatalogService::new` and calls owner list/detail instead of the selected runtime. Product Admin list and facets likewise construct CatalogService ([admin_catalog_native.rs:281,456](../admin/src/transport/admin_catalog_native.rs)), despite existing owner ports. | Host publishes the selected pure ProductCatalogReadPort binding (or explicit absence). Inventory Admin now uses only Product ports for list/detail, scopes auth tenant/locale and validates returned detail tenant and ID; Product Admin list/facets reuse the same selected port. No local CatalogService fallback. Both preserve existing permission gates and safe provider errors. Broader native/GraphQL behavior and external runtime parity remain unverified until executed. |
| **P1 Product Bundles → Product (native structural proof implemented)** | Audit-base CodeGraph: `validate_product_ref_in_tx` calls `product_exists_in_tx`; `validate_variant_ref_in_tx` calls `variant_parent_in_tx` ([bundle_service.rs:60-114](../../rustok-product-bundles/src/services/bundle_service.rs)). Both formerly imported Product runtime's SQL helpers. These are owner reference proofs, not Product merchandising reads. | Selected storage-neutral [ProductStructuralReferencePort](../ports/src/structural_reference.rs) verifies exact Product/tenant and SKU parent in the borrowed Bundle transaction. Composite FKs remain the native concurrent deletion fence; Bundle does not acquire inverse Product locks. Absent/malformed proof refuses new links; receipt replay bypasses live authority. Existing FK-driven lifecycle reconciliation remains open. |
| **P1 Product Relations → Product (native proof implemented) / Pricing (open)** | Audit-base CodeGraph: `create_relation_in_tx` calls `product_exists_in_tx`; `lock_product_for_update` calls `lock_product_reference_in_tx` ([relation_service.rs:53,224](../../rustok-product-relations/src/services/relation_service.rs)); reload after source lock serializes update/delete/reorder. [Storefront recommendations](../../rustok-product-relations/src/storefront.rs) already use ProductCatalogReadPort/DTOs via runtime reexports, but quote via PricingReadPort from the Pricing owner root. | Shares the native structural reference port. Source Product lock/reload and nonlocking target proof preserve reciprocal relation inserts, group ordering and receipts. Pure Product DTOs/read traits in storefront. Pricing quote trait still declared in Pricing runtime; native FK cascade lifecycle reconciliation remains open. |
| **P1 Marketplace Listing → Product (exact draft identity, publication and withdrawal verified)** | Audit-base CodeGraph: `create_listing_replay_safe` calls the **existing public** `ProductCatalogReadPort::read_variant_product_projection` ([replay_safe_commands.rs:97](../../rustok-marketplace-listing/src/replay_safe_commands.rs)); service and DTO reexports use Product root. The create path passes `product.id` into its receipt-bound insert without checking returned tenant or exact requested SKU/parent; the later publication/reactivation path revalidates Seller and terms, not Product. Listing master IDs have no Product FK. Buyer shadow comparison separately consumes Product-admitted candidate pairs. | Selected pure ProductVariantIdentityReadPort and exact response validator admit draft SKU/parent. New selected [publication observation](../ports/src/variant_publication.rs) verifies exact tenant/SKU/parent/Channel and live editorial publication for fresh publish/reactivate and administrative eligibility. Missing or malformed proof fails closed; completed receipts replay independently. Retain Listing seller state/history when Product is withdrawn/deleted; fresh eligibility and Product-admitted buyer candidate selection exclude the unavailable SKU. No distributed lock, new buyer serving route or automatic Listing event. Actual PostgreSQL 16.13 public Product lifecycle and Listing publish/reactivate/eligibility/replay, including competing Listing owner transitions, passed; two-store comparison and owner buyer-scope tests passed. Seller runtime migration is now verified separately; externally selected publication transport remains open. |
| **P1 Commerce/Product UI → Product schema (portable/selected; category image selected)** | CodeGraph finds Commerce `product_schema_read_port` ([graphql/query.rs:113](../../rustok-commerce/src/graphql/query.rs)) and `product_schema_write_port` ([graphql/mutations/catalog.rs:258](../../rustok-commerce/src/graphql/mutations/catalog.rs)); Product attribute lifecycle native UI also consumes them. `ProductCatalogSchemaReadPort` / `ProductCatalogSchemaWritePort` were declared only in runtime adapters on the audit base; now published in [Product ports](../ports/src/schema.rs). Audit-base requests/results and GraphQL bindings referenced `services::*` types; those call sites now import the pure declarations. The former direct category-image helper has been replaced with the selected public Category Image admin port in Commerce GraphQL and native Admin. | Publish existing schema DTOs and typed operations (attribute definitions/options/lifecycle, category directory/move/copy/SEO, schemas/groups/bindings, effective forms and Product/SKU attribute values); keep receipts, revisions, validation, owner persistence and Taxonomy/Media composition inside Product. Selected Category Image port preserves Taxonomy revision and owner admission. Test stale revision, missing attached schema, exact locale, rollback, native/GraphQL parity. Do not claim remote schema operations that are not published on a transport.  CodeGraph on the existing index reported 17 callers of the former local `native_context` owner constructor; current source cross-check confirms six read handlers and eleven write handlers now select the existing owner ports. The effective-form projection is no longer assembled by the client-side native adapter. No implicit SchemaService. |
| **P1 Product ↔ Commerce shipping profiles; Product ↔ Media (published contracts)** | [ProductShippingProfilePort](../ports/src/shipping_profile.rs) is an existing selected, transport-neutral read contract implemented by [Commerce ShippingProfileService](../../rustok-commerce/src/services/shipping_profile.rs#L590), now published in Product ports. [ProductMediaReferencePort](../ports/src/media.rs) is implemented by the server adapter (retain/release/lookup/list); [ProductMediaMaintenancePort](../ports/src/media.rs) is used by [Commerce admin REST](../../rustok-commerce/src/controllers/admin/product_media.rs#L72). CodeGraph confirms the type consumers. | Publish the existing pure declarations and their DTOs; host composes owner implementations, including bounded retention/release. Preserve Product receipt ordering, idempotency, tenant/deadline, fail-closed missing shipping/media authority, detached compatibility and the same-owner maintenance binding. Test image retain/release/cleanup, media failure, explicit shipping-profile slug not found, and replay. |
| **P1 Product ↔ Taxonomy native transaction (published contract)** | Portable term names and hierarchy reads already migrated. [ProductTaxonomyPort](../ports/src/taxonomy.rs) now uses generic borrowed storage and error types; the runtime alias pins DatabaseConnection, DatabaseTransaction, CommerceError and admitted image scope. Category copy/move and category-image DTOs are public. CodeGraph confirms [Distribution adapter](../../rustok-distribution/src/product_taxonomy_port.rs#L256) and Product read/write consumers. | Published declaration and types; native owner binds the concrete borrowed transaction/connection and typed error. Preserve existing Taxonomy native lock/order/revision, tag writes and same-snapshot name resolution; no remote transaction substitution. Category Image GraphQL/native SSR selects the same admitted port. Verify category copy/move/reorder and failure rollback across both owners; no remote transaction claim. |
| **P1 Mounted native host selection (UI, checkout, catalog read and Pricing cutover implemented) / Commerce Product runtime cutover (implemented and verified)** | Cart native [buyer add](../../rustok-cart/storefront/src/transport/buyer_native.rs#L235) and [decrement](../../rustok-cart/storefront/src/transport/native_server_adapter_ssr.rs#L281), [Pricing Storefront](../../rustok-pricing/storefront/src/transport/native_server_adapter.rs#L386), [Pricing Admin](../../rustok-pricing/admin/src/transport/native_server_adapter/context.rs#L128), [Product Storefront](../storefront/src/transport/native_server_adapter.rs#L633) constructed embedded Product when runtime registration was missing on the audit base. All five fallback constructors are removed. Cart selects public Product, Pricing and Inventory capabilities; Pricing Admin selects Product read/proof bindings; Pricing Storefront and Product Storefront use selected read capabilities and fail closed on absence. Order Storefront no longer imports Product runtime; REST/GraphQL/native Order completion use the same selected pure read port on Commerce checkout. Commerce command/schema/Media routes consume public host bindings. Commerce mounted catalog read/list/detail and structural/reference paths, Cart pricing/availability and Pricing commands now use selected bindings; concrete Product read carrier is removed from mounted state. Commerce [REST](../../rustok-commerce/src/controllers/mod.rs), [GraphQL](../../rustok-commerce/src/graphql_runtime.rs) and [staged checkout](../../rustok-commerce/src/services/staged_checkout.rs) now retain selected portable capabilities rather than constructing Product. The remaining native Inventory transaction reference is supplied by host composition for cancellation, return and shipment; the normal/build Commerce graph excludes Product runtime even transitively, with Product construction restricted to dev fixtures. See the [Commerce plan](../../rustok-commerce/docs/implementation-plan.md#commerce--product-native-inventory-transaction-cutover-phase-2). | Use explicit host-selected narrow port carriers (Pricing already has the pattern). Distinguish mounted host absence/owner disabled from an explicitly detached embedded test profile. Never select a local owner after a chosen provider fails. Retain composition roots in server/Distribution rather than removing their legitimate owner imports. Review Commerce's runtime reexported DTOs and public error mapping; leave implementation/ORM errors inside Product. Do not require a separate package or publish unused compatibility APIs. |
| **P2 Product deletion → Bundles / Relations / Commerce collections (co-located lifecycle verified)** | Product commands explicitly clean Inventory and Pricing, then delete Product/SKU and emit ProductDeleted/VariantDeleted ([commands.rs:1507,2194](../src/services/catalog/commands.rs)). However DB cascades also silently mutate foreign owner rows: [Bundle owner/item Product+SKU FKs](../../rustok-product-bundles/src/migrations/m20261017_000004_enforce_bundle_tenant_integrity.rs), [Relations source and target FKs](../../rustok-product-relations/src/migrations/m20260921_000002_enforce_product_foreign_keys.rs), [Commerce collection/category-product links](../../rustok-commerce/src/migrations/m20250130_000017_create_commerce_collections.rs). Those lifecycle edges are not Cargo dependencies or normal call edges. | Verified selected Product commands against actual Pricing, Inventory, Bundles, Relations and Collection schemas: unpublication preserves configuration while hiding recommendation cards; SKU/product cascades clean exact dependent rows; final Outbox refusal restores them; original command receipts replay without resurrection or duplicate events. Surviving Product revision unchanged because no derived Bundle/Relation materialized consumer exists. Product locale/SKU deletion clocks match the atomic refresh ledgers. Native SQL Collection facts now declared by Product ports; federated comparison passed. Retain FK constraints and no cross-database atomicity claim. |
| **P2 Relations target FK cleanup and Commerce → Relations selected boundary (native implementation)** | Native target cascade removed an edge while leaving a gap in the source group; the public DTO promised contiguous order. Relations now projects dense ordinal from its own complete source/type group on list/reverse/exact reads and metadata-update responses; ordered writes still compact storage. Commerce consumed concrete Relations constructors and local recommendation functions. | Portable Relations read/write/recommendation declarations are selected by host and preserve durable receipt snapshots. FK constraints remain in the native owner migrations; no inverse Product lock or speculative event. Bundle supports sparse positions and currently has no materialized serving projection. Collection native cascade and tenant integrity are covered in the separate row below. Collection membership comparison re-reads current scope, with membership-specific cursor fingerprint. Do not claim events for a nonexistent subscriber or remote FK equivalence. |
| **P2 Commerce → Bundles and native Product FK lifecycle (native tests verified)** | Commerce previously constructed BundleService for four reads and five commands. Native owner/component/SKU FKs already remove owned aggregates or matching component items; sparse positions and empty active compositions are existing valid owner states. | Selected portable Bundle read/write capabilities, canonical receipt DTO/key and typed owner errors. Validate exact tenant/id/owner and item scope before GraphQL mapping; preserve historic receipt response after cascading deletion without resurrecting records. Scoped native SQLite Product/SKU FK/replay and selected mounted Bundle/Relations tests passed. Locked default server and Commerce GraphQL parity target compiled after both merges; Four native PostgreSQL read snapshots and integrated Product deletion/rollback/replay now passed. No invented lifecycle events, inverse locks or schema changes. |
| **P2 Commerce Collection → Product native membership integrity (SQL verified)** | The old `collection_products` table independently referenced Collection and Product IDs, so even though reads checked both tenants a raw insertion could persist a cross-tenant link. Whole-repository references show no mounted membership writer; the only membership reader is the non-serving Distribution comparison. Historic `product_category_products` is a legacy table with no current business caller; current Product category assignments have their own Product-owned tenant constraints. | Append-only Commerce migration introduces mandatory tenant identity and composite Collection/Product FKs, preserving native hard-delete cascade, existing position/time and valid rows. Legacy corrupt links refuse the migration atomically. The comparison joins exact membership tenant before current-snapshot filtering; no invented port, event, remote FK or serving claim. Executed the same migration SQL on isolated PostgreSQL and in-memory SQLite: valid backfill, corrupt legacy rollback, foreign insert/update and parent tenant change rejection, both cascades, rollback/reapply; SQLite orphan rejected even with FK checks disabled. Commerce migration-only Rust suite passed 4/4, including both new native SQLite lifecycle tests and topology registration. The full federated comparison passed on PostgreSQL 16.13 after declaring the Product native candidate facts and selecting the existing Region reader in the fixture. |
| **P2 Commerce → Brand selected catalog and durable write capabilities** | Nine Commerce read paths and three mutation paths directly constructed or imported Brand runtime, including storefront active admission, directory and optional primary Brand, product relationship hydration and logo presentation. Detached Product constructed a native Brand reference even without binding. | Existing Brand ports now publish seven reads and three receipt-bound writes plus canonical DTO and logo validator. Host-selected catalog and transaction reference capabilities honor authoritative absence; a custom catalog cannot imply local same-transaction reference authority. Commerce Brand root is dev-only. 25 scoped Rust tests include mounted selected GraphQL, PostgreSQL/SQLite replay and actor/lifecycle/rollback, Product native reference and patch semantics. FFA native owner UI and remote deployment are separate. |
| **P2 Product → Flex migration; Product → Events service** | Product's Flex direct dependency is a `migrations` feature (workspace default disabled); [cache-generation migration](../src/migrations/m20260716_000002_add_product_field_cache_generation_trigger.rs) calls Flex schema helpers, no ordinary Flex runtime calls found. Product donor reads its owned `product_field_definitions` in the shared native write snapshot; selected Flex read/projection already exists. Product standalone [service.rs:291](../src/bin/service.rs#L291) calls Events `database_publisher`; ordinary server code uses the host TransactionalEventBus. | Classify the historical Flex schema prerequisite under MP-05, preserving canonical Flex owner, migration identity, shared trigger and atomic receipts; do not replace borrowed donor schema snapshot with unrelated remote read. Move standalone Events provider selection to explicit composition/published transport factory, keep actual transactional delivery semantics. Flex is a documented migration-only prerequisite; the standalone Events edge still blocks Product's strict layout; no new ordinary Product→Flex or Product→Events domain API is required. |
| **P2 Product ↔ Search/Index native composition (named Search cutover verified)** | Distribution named Search consumes the selected [Product named Search transaction port](../ports/src/search_projection.rs) instead of Arc<CatalogService>; the borrowed admitted session checks exact tenant/locale, reads axes before quote and builds copies in the same snapshot. Pricing receives an explicitly selected native Product variant reference; Channel is selected independently at host composition. Product-owned neutral Search source may still use its own concrete service internally. resolve_variant_axis_filter_in has a comparison-fixture-only caller, not a serving route; no new public endpoint is introduced for it. | Preserve same-transaction Channel decision, candidate/SKU bounds, owner facts and exact freshness, stock/price correlation; reject absent authority and inconsistent copy. Distribution is the legitimate native composition root, not an independent Product owner. Keep historical Flex migration helpers and the standalone Events publisher boundary separate; the FK lifecycle group has independent native verification. |
| **P3 Native comparison / unused legacy helpers** | [Commerce collection membership](../../rustok-commerce/src/collection_membership.rs) composes the declared Product native candidate relation; [Product tag membership](../src/tag_membership.rs#L83) joins Taxonomy terms. CodeGraph actual callers are respectively `exercise_dynamic` in federated_collections and `exercise` in federated_tag_filter PostgreSQL diagnostics only. [Commerce foundation title search](../../rustok-commerce-foundation/src/search.rs) references Product translation tables; CodeGraph found tests/reexports, no in-tree production caller. | Do not count these as active mounted consumer migrations or publish private SQL as a public DTO. The Collection native projection now preserves the exact shared one-statement snapshot and complete scope. Remaining Tag/legacy comparisons are explicitly non-serving; if mounted later, select a Taxonomy native projection or upper composition. Do not create a new serving endpoint for comparison-only code. |

The nullable Product `seller_id` remains an opaque string identity used by
cart/order/fulfillment, not necessarily the Marketplace Seller UUID. Clarify
its owning identity and admission policy before adding a dependency; do not
conflate it with Listing's UUID seller. Product's internal
`ProductIndexRefreshEventFactory` has no verified external business consumer;
it need not become a public port merely because it is a trait. AI Product
runtime references identified outside its manifest are inline dev fixtures;
the production adapter is composed at Distribution. Tenant/Taxonomy schema
prerequisites and existing Inventory/Pricing native proof contracts must not
be counted as newly discovered runtime dependencies.

### Native Brand admission evidence (2026-12-23)

- `cargo test --locked --offline -p rustok-product --test product_brands`: 2/2
  passed. Native Product uses the real Brand owner migrated into the shared
  test store. Unknown, foreign, inactive, missing and malformed providers
  refuse create/update; rejected writes preserve existing links and revision.
  A successful public command receipt replays its original snapshot with
  Brand unavailable; explicit clearing still works without Brand.
- `cargo test --locked --offline -p rustok-brand --lib --test brand`: 17
  passed, one PostgreSQL-specific test ignored because its test URL is unset.
  The latter now asserts the PostgreSQL shared-lock conflict with a concurrent
  owner writer using NOWAIT; this lock behavior is authored, not executed.
- `cargo check --locked --offline -p rustok-server --tests` passed, including
  default embedded admin/storefront and compilation of the selected-provider
  composition regression. The server test was not executed.
- `cargo check --locked --offline -p rustok-product --features service --bin rustok-product-catalog-service`
  passed; the standalone service remains fail-closed for nonempty Brand assignments
  without a native Brand authority.
- Refreshed CodeGraph: 14 changed source files, 574 indexed nodes. The two
  callers of the only `sync_product_brands_in_tx` writer are create and update;
  its mandatory call to `admit_product_brands_in_tx` is the single proof path.
  Supplemented by source review because unresolved dynamic graph references
  remain. This is a targeted closure check, not proof of all Brand lifecycle paths.
- Strict FBA 20/27 reviewed packages; the new Brand package passes.
  Normal/build dependency graph of the pure Brand package excludes SeaORM/SQLx
  and the Product service graph excludes Brand runtime. Board and inventory
  checks pass. No standalone remote Brand adapter is claimed. Native deletion lifecycle
  was implemented in the following slice.

### Native Brand lifecycle and selected admin read evidence (2026-12-23)

- One targeted batch (`cargo test --locked --offline -p rustok-events -p rustok-brand
  -p rustok-product --test canonical_contracts --test brand --test product_brands`)
  passed 32 tests (16 contract, 14 Brand, 2 Product). The PostgreSQL fixture
  remains ignored without its test URL. Actual SQLite Outbox rows prove
  atomic lifecycle publication; absent writer rolls back create/update/delete.
  Product consumes the committed BrandDeleted envelope through acknowledged
  module delivery; absence of selected listener refuses ACK, mismatched tenant
  does not mutate the Product, failed Product event publication rolls back
  links/revision, replay produces no additional update, primary promotion and
  final association removal are covered. The root event digests are unchanged;
  the canonical generator updated registry/payload/envelope digests.
- Inventory Admin list/detail and Product Admin list/facets share the selected
  public ProductCatalogReadPort. Inventory Admin has no direct Product runtime
  manifest edge; detail checks exact response tenant and Product ID, both
  screens keep tenant admission and actual permissions. Missing/disabled owner
  does not create a local catalog. Host-level external binding and deselection
  regression authored (not executed). Default embedded server library
  `cargo check --offline -p rustok-server --lib` passed, including Brand,
  Inventory and Product Admin SSR compilation. Inventory Admin's 10
  source-boundary tests passed, and its SSR normal/build Cargo tree contains
  no `rustok-product` runtime. Broader SSR/browser behavior and external
  transport parity are not claimed.
- Product admin boundary source guard passed; the reviewed FBA table matches
  locked metadata. Across the old admin/facet/control source test suites,
  56/61 cases passed; remaining five are stale cap/selection expectations and
  Next extensionless pagination-import harness failures in unchanged sources.
  The broader legacy source guards still report unrelated stale markers;
  this change updates only the selected-read boundary checks.

### Native structural + Listing identity evidence (2026-12-23)

- Original CodeGraph caller paths reconfirmed from the audit-base index; source
  review and locked Cargo metadata verify the replacements without treating a
  stale graph as proof. Only the Product owner retains its internal SQL
  existence and source lock helpers. Three normal/build runtime links targeting
  Product become public ports links: Bundles, Relations and Marketplace Listing.
  Current all-workspace locked metadata reports ten non-Product packages with
  normal/build Product runtime declarations; only Commerce is another native
  domain owner. The others are host/schema composition or native SSR UI. The
  original audit counted 14, including since-migrated Inventory Admin.
- The selected generic [ProductStructuralReferencePort](../ports/src/structural_reference.rs)
  carries exact Product/tenant and SKU-parent identifiers with borrowed native
  transaction + typed storage error. Bundles uses nonlocking proof and retains
  its composite FK checks; Relations acquires source Product NO KEY UPDATE,
  reloads the relation, and checks target identity without taking a second source
  lock. The receipt protocol remains owner-local. No distributed transaction is
  implied, and hidden FK cascade effects remain separate lifecycle work.
- Marketplace draft admission reads only one selected ProductVariantIdentityReadPort
  identity (not a full Product document). The subsequent selected
  ProductVariantPublicationReadPort checks the saved parent and named Channel
  for fresh activation and current eligibility; receipt replay precedes owner
  IO. Product withdrawal/deletion is verified in the co-located lifecycle
  regression; the Seller owner runtime and external publication transport
  remain separate.
- Combined `cargo test --offline -p rustok-product-bundles -p rustok-product-relations
  -p rustok-marketplace-listing --lib --test bundle_service_tests --test relation_service_tests`:
  55 passed, six PostgreSQL-specific tests ignored without disposable stores.
  New cases prove missing/malformed selected reference refusal with real local
  owner rows present, Bundle/Relation receipt replay without the owner,
  exact Listing identity and absent/wrong provider. Existing owner invariants,
  reorder, migration, storefront quote and receipt rollback passed.
- Default embedded server library including native SSR packages compiled with
  `cargo check --locked --offline -p rustok-server --lib`. Normal/build Cargo
  trees for Bundles, Relations and Marketplace Listing contain no Product
  runtime; actual Product owner test dependencies are dev-only.
- Native receipt source contract guard passed and its 51 mutation tests passed;
  Marketplace Listing boundary and admin FFA source guards passed. Locked board
  now 58 public and 60 runtime import pairs in the reviewed scope; 20/27 strict
  packages unchanged. Pricing quote and Buyer remote lifecycle remain open.

### Completion gate for each row

1. Identify every actual production call and injected provider; distinguish
   owner-local helpers, published operations, UI/native composition, migration
   dependencies and non-serving comparisons. Check normal/build graphs for
   root **and service** features plus affected SSR host packages (dev edges
   do not count).
2. Verify the selected contract is in the owner public package and does not
   import owner runtime or ORM. For native participants, retain the same
   transaction/error type through generic handles; no remote atomicity claim.
3. Trace read/command, missing/foreign/malformed/unavailable provider,
   authorization, tenant/channel/locale, replay, revision/lock and error
   behavior. Test via the real consumer, not just its mock owner.
4. Trace foreign SQL, FK/trigger effects and event/outbox producer/consumer
   lifecycle, including missing dependencies required by ADRs. For intentional
   native SQL fences use the owner definition selected by system composition;
   do not publish arbitrary SQL or count PostgreSQL compile as execution.
5. Recheck actual Cargo/CodeGraph delta, table/registry/evidence and affected
   native/SSR/service profiles; preserve external independent-repo/deployment
   checks as separate gates. Generated consumers must use the same public
   declarations without a foreign runtime dependency. Keep unchecked rows
   open and re-run the boundary audit before declaring Product complete.

## Portable Pricing read bindings and identity validation — 2026-12-23

The Product ports package owns the catalog-read execution profile,
`ProductPricingReadBindings<T, D, E>` and exact SKU identity validators.
The existing Product runtime converts only its selected catalog, identity,
native reference and native revision handles into the consumer's narrow
carrier. The standalone Pricing service uses the portable gRPC reader
directly; native writes remain unavailable for a read-only external profile.
Product owns the live-variant PostgreSQL projection, which Distribution
selects for the unchanged native Pricing baseline fence. Pricing no longer
imports Product runtime in either production feature graph; the owner is
retained as a dev fixture. See the
[Pricing plan](../../rustok-pricing/docs/implementation-plan.md#product-runtime-dependency-cutover--2026-12-23)
for the separate owner, mounted profile and PostgreSQL evidence.

## Native Pricing reference and revision collaboration — 2026-12-23

Product ports expose the generic `ProductPricingPort` reverse price lifecycle,
the tenant/parent/SKU reference port and the selected
`ProductCatalogPriceRevisionPort` without importing SeaORM or the owner runtime.
Product implements native reference proof and locks, revision advancement and
Index refresh cause in the caller-owned transaction. The embedded
`ProductCatalogReadRuntime` installs both Product participants; an external
read-only profile cannot implicitly authorize local price commands.
The Pricing consumer proves the exact returned identity and records the last
unscoped event only after admitting the whole batch. Failure of the chosen
revision participant aborts the caller transaction. See the
[Pricing plan](../../rustok-pricing/docs/implementation-plan.md#selected-product-sku-commands-and-catalog-price-revision--2026-12-23)
for owner, mounted facade, Outbox and PostgreSQL verification scope.

## Inventory availability reference — 2026-12-23

`rustok-product-ports::ProductVariantInventoryReferenceReadPort` publishes a
bounded, nonlocking SKU policy observation: exact tenant, parent Product,
variant identity and current backorder policy. It does not expose SKU text,
Product tables, merchandising visibility, or a reservation guarantee.
`ProductCatalogReadRuntime` retains the selected capability; the native owner
adapter requires a service claim/deadline and proves tenant/parent identity using
Product's owner-local reference query. External profiles have no implicit local
fallback. Inventory consumer tests exercise the actual Product adapter's
claim, foreign tenant/parent refusal and policy refresh, plus selected
provider failure and stock reads without Product tables. No gRPC transport is
claimed.

### Native transaction capability and stock lifecycle contract

The same owner now implements the generic native transaction reference port
and publishes the reverse Inventory stock lifecycle declaration in
`rustok-product-ports`. No ORM or owner runtime is imported by the contract
crate; the native binding supplies the original borrowed DatabaseTransaction
and DbErr. Product converts the typed stock collaboration error at the catalog
boundary. Inventory acquires the reference/parent proof through the selected
capability without changing the owner SQL or lock order. Stock writes still
take place in the caller's transaction. This is not a gRPC/remote transaction
contract; batch identity and remaining native Product runtime references are
tracked in the Inventory owner plan.


## Current state

### Catalog functional review (2026-12-15)

Scope: inspect existing Next and Leptos clients without modifying frontend source; repair
owner/backend defects directly on main. Base: `aed2a0bdb537a696a7610ab416a8f6966bc0c20e`.
No compilation, tests, database or browser runs in this pass. Source presence is not certification.

| Capability | Owner / review boundary | Current review result |
| --- | --- | --- |
| Category create, localized name/description, slug and parent | Product schema service → transactional Taxonomy sync | Entry path inspected; further validation and integration review pending |
| Category SEO at creation | Product category SEO storage | Blank copy omitted; unsupported nonblank writes refused before any owner write; two regression definitions unrun (`5fff2ad4c0796d53b3603aee91a20b105d7b71ec`) |
| Category tree and ordering | Taxonomy hierarchy → Product directory | Snapshot, ordering and cycle checks inspected; mutation review pending |
| Category edit, reparent, delete | Taxonomy + Product lifecycle and dependent references | Embedded move now compares canonical owner revision and exact ordered destination siblings; changed placements advance owner revisions. Copy/SEO and conservative leaf-delete owners exist; Native/delete transports, cleanup and runtime evidence remain pending; no UI controls |
| Category image set/replace/remove | Product admission → Taxonomy presentation → Media | Admission source inspected; owner retention, revision and delivery review pending |
| Category SEO read/edit/clear, SEO overrides | Product category SEO / SEO owner | Exact-locale SEO read/replace/clear exposed through GraphQL and receipt-backed owner ports; Native, route metadata, overrides and sitemap review pending |
| Product create/update/delete, publish/unpublish/archive | CatalogService, command port, receipts, events | Entry points identified; full mutation chain pending |
| Variant create/update/delete, axes, sparse combinations | Product SKU/axis owner, Pricing, Inventory | Entry points identified; full mutation and combination review pending |
| Product images, attributes, categories, tags, brands, related items, bundles | Product and selected owner ports | Pending |
| Price, stock, channels, localized copy, fulfillment and shipping | Selected owner ports | Pending |
| Admin Next / Leptos and storefront API parity | Existing clients, GraphQL, native and selected runtime profiles | Category workspace source inspected on both clients; missing category mutation controls recorded; remaining transport comparison pending; no UI edits |

Continue vertically: category CRUD and destructive invariants first, then Product document
CRUD and publication, variants and axis changes, ancillary catalog operations, and finally
cross-client payload/response/error parity. For every mutation trace tenant admission,
validation, revision/receipt, transaction, related owner effects, events and readback.
During this catalog review only, record client defects for maintainer review without
editing UI code. The variant axis feature work has its own client tasks below.


### Category CRUD boundary continuation (2026-12-15; source only)

- Both mounted Product category pages were inspected: Next `src/pages/categories-page.tsx`
  and `src/api/categories.ts`, Leptos `admin/src/ui/categories.rs`. Creation supports a
  parent and description. Image editing is separate. Neither inspected category workspace
  exposes full update/reparent/delete or direct localized SEO authoring; the Product schema
  command port exposes create and schema operations, not these lifecycle commands.
- Taxonomy has transaction-bound module move, sibling reorder, placement delete and
  scoped term deletion APIs. These primitives do not enforce Product membership,
  effective form or SKU policy. A generic Taxonomy placement writer currently checks
  same-scope hierarchy but did not call Product's policy impact validation; the generic
  admission correction below closes that path. Do not use the scoped Taxonomy primitives
  as a Product lifecycle shortcut.
- Fixed missing Taxonomy provider classification for Product tag creation and category
  sync: unavailable dependencies use the existing Core External mapping, so the receipt
  is not terminally rejected for an unavailable provider. The empty tag operation remains
  a no-op. One focused regression definition is unrun
  (`e8199e4655c34e0174ac97b2b193f31c94d3bbbb`).
- Child creation now reads only the selected parent ancestry under the shared writer
  fence, validates each exact owner, checks cycles/depth, and preserves visible-root
  semantics. It no longer depends on the 1,000-row directory cap. The directory remains
  bounded and needs a separate paging contract. A Distribution regression covers the
  targeted write beyond the cap with unrelated Product fixtures; the SQLite SEO fixture
  also now asserts refusal before retrying without SEO. Neither regression is executed.
- The generic Taxonomy placement and cleanup-delete entry points now refuse module-owned
  categories before hierarchy writes, translation evidence or cleanup. Product, Forum and
  other module owners retain their explicitly scoped APIs. The generic global route and
  read behavior are unchanged. Two focused source regressions cover refusal and unchanged
  owner state; not executed. This closes an alternate entry point, not Product CRUD itself.
- Added the embedded Product category move service and receipt-backed schema command
  port. It compares the observed current parent/position, verifies live tenant membership
  for target/parent/affected siblings, delegates to the scoped Taxonomy move, validates
  before/after effective SKU-axis and publish requirements under the existing exclusive
  fence, reads back the requested placement and publishes existing category-update
  events in the transaction. The move now compares the positive canonical owner revision
  and exact ordered destination sibling identities from `catalogCategoryMoveSnapshot`;
  Taxonomy advances the owner revision for every placement actually changed. This rejects
  target-placement ABA and stale destination membership/order. GraphQL exposes the move
  snapshot and receipt-backed mutation through selected Product read/write ports, with
  tenant/permission admission, scoped idempotency and existing public errors.
  Foreign-tenant/actor and root-field source regressions were extended. Native exposure,
  remote profile, downstream fanout and policy-conflict runtime checks remain pending.
  No UI edits or tests run.
- Added embedded category copy read and receipt-backed update for a single exact locale,
  including absent locale creation. The selected Taxonomy adapter locks the scoped owner
  and compares its positive aggregate revision before sync; existing alias history,
  current placement, presentation, Product membership and SEO are preserved. Stale copy
  edits conflict, and an unchanged owner revision does not publish a Product update.
  A Distribution source regression covers exact-locale absence, rename, clear description,
  new locale, stale revision, unchanged parent and old slug resolution; unrun. GraphQL now
  exposes exact-locale copy read and replacement through selected owner ports. Positive i64
  revisions travel as decimal strings, absence is explicit, and the existing authorization,
  tenant admission, scoped receipt and public error contracts remain in force. Source tests
  cover revision bounds, root fields and foreign-tenant/actor denial; unrun. Native exposure,
  direct Product SEO authoring now has embedded read/write ports (see below); category deletion remains open.
- Added direct Product SEO authoring on the existing PostgreSQL localized owner table:
  exact locale read, first-copy creation, replacement, single-field/full clear, opaque
  aggregate revision compare under the Product row lock, existing database revision
  trigger, exact readback, no-op receipt and transactional category event/Translation
  journal. Removing the last locale uses the established journal tombstone path.
  Separate Taxonomy copy and SEO-module overrides are untouched. Unit source scenarios
  cover normalization, field bounds and exact-locale absence. GraphQL exposes
  catalogCategorySeo and updateCatalogCategorySeo through the selected owner ports,
  with opaque revision text, explicit absence and full-locale replacement semantics.
  Foreign-tenant/actor and root-field source regressions extended, unrun. PostgreSQL
  integration, Native exposure, effective SEO precedence and route/sitemap fanout remain pending.
- Added PostgreSQL read-only deletion preflight in the Product schema service and
  selected schema read port (products:manage). It verifies live same-ID owner membership,
  direct Taxonomy children (even outside the Product live subset), image/cover references,
  primary Product and navigation/virtual assignments, external clone/group dependencies,
  local schema/attribute/SEO data, and live virtual subtree rules. Rule rows are paged and
  parsed; invalid stored rules fail closed. This is advisory only, not deletion admission:
  the embedded delete command now repeats checks under owner locks and calls the scoped
  Taxonomy leaf delete with explicit Flex cleanup; no mounted transport or runtime evidence.
- Conservative embedded hard delete: requires PostgreSQL and the selected Distribution
  adapter built with mod-flex (missing capability/storage fails closed); checks Product
  row, Taxonomy owner revision and observed placement, refuses all listed dependencies,
  deletes membership explicitly, compacts siblings, records Taxonomy and Flex Translation
  deletion evidence, and publishes Product deletion/sibling events with the receipt in
  one transaction. Product-owned SEO/schema rows and Media references must be cleared
  separately. Canonical route reservations/aliases are removed by Taxonomy hard deletion;
  public redirect/tombstone policy, other external consumers, PostgreSQL regression and
  mounted delete/preflight remain open. Added unrun stale-revision
  Taxonomy source regression. This is not yet a public deletion API.
- Commerce GraphQL now exposes `catalogCategoryDeletePreflight` and
  `deleteCatalogCategory` through the selected schema read/write ports. Both require
  products:manage and authenticated tenant admission; the dependency enum maps every
  owner blocker. The preflight is advisory only. The delete mutation takes a positive
  decimal owner revision from exact copy and the observed parent/position from placement,
  and uses the existing scoped idempotency key without a pre-read or fallback. Owner
  errors use the existing Product public error boundary. Source regressions extend
  cross-tenant and cross-actor denial and cover read-only actor denial; unrun. Native
  exposure, UI, PostgreSQL execution, redirect policy and downstream deletion fanout
  remain unverified or pending.
- Category SEO route audit: the Taxonomy provider previously selected a translation
  by tenant and slug without locale/scope discrimination, ignored historical aliases
  and could claim unrelated single-segment routes. The provider now uses the canonical
  route-key registry, restricts matching to its existing category paths, follows locale
  precedence and refuses ambiguous cross-scope matches. Added unrun source regressions
  for path ownership, locale fallback, alias and tenant/scope collision. This resolves
  target identity, not HTTP alias redirects. Product localized SEO fields are still
  absent from the generic Taxonomy fallback, category OG images are not projected, and
  sitemap admission, URL-family disambiguation, explicit SEO override cleanup and
  post-delete redirect/tombstone policy remain open. No client changes.
- Next backend slice: establish Product-authorized category mutation admission,
  exact current owner revision, descendant/schema impact under the existing tenant
  fence, dependent membership/deletion refusal, SEO and Media cleanup, and selected
  transport error mapping. No client changes in this pass; missing UI controls remain
  explicit gaps, not completed features.

## Variant axis delivery

**Status on 2026-12-15** — Step 1 in progress; stages 2–7 remain open.
Record the result of each step here, including tests actually run, remaining risks
and the next action. Preserve the separate category review and downstream checkout
work.

#### Step 1 — Search per-SKU channel availability (2026-12-15)

Owner per-SKU channel availability continuation (2026-12-15):
the Product Search input now carries the Product-owned backorder decision from
each exact Variant and combines it with Inventory's public-channel stock
projection. It distinguishes proven stock identity, positive stock, backorder
permission and whether the SKU can be ordered. The calculation matches the
existing storefront rule (positive channel stock OR the Variant's continue
policy); a missing Inventory identity never falls back to unscoped stock.
Raw quantity counts are not included in Search facts. Focused source coverage
covers negative, zero, positive and missing stock under restrictive and
continue policies; uncompiled/unrun. This is owner input only: no Search
document writer, query/facet switch, event refresh or legacy Index retirement.

#### Step 1 — Search channel base prices (2026-12-15)

Owner channel base price continuation (2026-12-15): Product Search
now reads selected channel base prices through the existing ProductPricingPort
in the caller transaction. The Pricing owner independently proves all requested
SKU/parent/tenant identities and resolves the supplied Channel identity before
reading its tenant-less rows. The existing storefront candidate and precedence
functions select exact-channel over neutral rows separately for every SKU and
currency; no product-wide minimum, unrelated channel, price list, region or
quantity tier. Bounded reads refuse overflow and ambiguous selected currency
rows. The document calls the result channel_base_prices instead of unscoped
base_prices. Missing capability is an explicit error. Two Pricing test definitions
cover per-SKU/currency selection and ambiguity; uncompiled/unrun. Full quote
resolution, SKU channel admission, event invalidation, driver cutover and Index
query retirement remain open. No schema, dependencies or legacy adapter added.

#### Step 1 — Search commerce inputs (2026-12-15)

Owner commerce input continuation (2026-12-15): the document read now
uses the selected transaction-bound ProductPricingPort and ProductInventoryPort
for the actual SKU IDs from the same Product snapshot. Unscoped base prices
remain typed Decimal/currency pairs, with exact minor-unit validation, bounded
per-SKU cardinality and duplicate/foreign identity rejection. Channel Inventory
uses the selected public-channel operation and preserves signed values only
while validating and deriving per-SKU availability flags; raw inventory counts
are not projected. Missing stock proof remains distinct from explicit zero.
No fallback to Product's stored stock, no currency mixing, no absent-provider
success; errors propagate.
These are not effective channel/list prices, availability admission or sellability;
per-SKU channel overlays and selected effective Pricing remain open. Two focused
regression definitions cover SKU/currency correlation, signed/absent stock and
invalid provider responses. Cargo/rustc unavailable; tests and runtime unverified.
No new schema, dependency, adapter or active Search writer; existing query paths
and retired Index references remain unchanged.

#### Step 1 — Search root attribute inputs (2026-12-15)

Owner root attribute continuation (2026-12-15): the document input now
includes typed root EAV values, effective filter/search/numeric-sort flags,
stable option IDs/codes, localized option labels and the existing facet-label
resolver. Shared owner row/option/locale readers are reused; active option
admission now requires same tenant and attribute in the shared option reader.
Disabled or out-of-form bindings cannot enter a categorized Product's Search
facts. Explicit false overrides win; no JSON or floating-point numeric
conversion. Localized Search text does not fall back to base display text.
Read bounds refuse over 1,000 attributes or 10,000 option assignments.
Two focused unit definitions cover flag overrides and raw scalar preservation;
uncompiled/unrun. Existing root list/facet query semantics and localized blank
edge cases still need parity reconciliation, as do full effective-form costs,
Pricing/Inventory, channel overlays and owner event invalidation. No query
switch, storage change, or runtime coverage claimed.

#### Step 1 — Search document input (2026-12-15)

Product/Search continuation (2026-12-16): repaired the misplaced ingestion
reindex function declaration and hardened the registered Product source so
missing catalog runtime returns an External error on both standalone and
transaction-bound reads rather than a successful empty page/entity. Product
documents expose the primary category, category memberships and existing
normalized attribute terms in Search facets. Existing payload fields remain
unchanged. Added unavailable-runtime and facet-shape regression definitions;
compilation and tests are unverified. No serving-query switch or tenant rebuild
was performed. The single-writer handoff, channel/locale admission parity,
retired Index SQL replacement and clean-schema runtime checks remain open.

Owner document input continuation (2026-12-15): Product now exposes
`CatalogService::project_search_document_facts_in` with exact-locale title,
handle, description, vendor, metadata keywords, publication/timestamps,
canonical Product channel allowlist, actual axis facts and bounded direct
category IDs in the caller's repeatable-read transaction. Missing exact
translation returns no document; fallback locale is only used for option
labels. Both owner reads reuse the same actual-axis implementation. Direct
memberships combine the canonical primary category and explicit navigation/
collection assignments, deduplicate, require same tenant and live active
structural/collection categories, and ignore primary mirrors and virtual
assignments. The new `category_ids` also contains active, live structural/
collection ancestors returned by the strict transaction-bound Taxonomy owner
read; inactive, deleted and virtual ancestors are omitted. The shared 16-edge
Taxonomy depth bound and 10,000-identity bound fail closed, and cycles or missing
parent proofs are rejected. Virtual-rule evaluation, category/channel policy
parity and related-owner invalidation remain open.
A SQLite regression definition covers duplicate, inactive, deleted, virtual,
foreign and stale primary-mirror assignments; the pure category-ancestor
assembly regressions cover shared parents, inactive/virtual ancestor omission,
missing proof, cycles and depth bounds. the pure category-ancestor assembly regressions cover shared parents,
inactive/virtual ancestor omission, missing proof, cycles and depth bounds.
Unrun. Root attribute terms/sort keys, channel-selected base prices and per-SKU
stock/backorder facts are now present in the owner read; full effective Pricing,
per-SKU channel visibility beyond stock/backorder, channel-specific overlays,
document paging, driver ownership transfer and retired Index SQL removal remain open. No serving route or document writer changed.

#### Step 1 — Search owner-read graph admission (2026-12-15)

Owner-read graph admission continuation (2026-12-15): reject missing,
archived or incompatible configured definitions instead of treating them as
non-filterable; reject empty SKU graphs and multiple no-axis defaults.
Validate actual canonical tuple uniqueness before filtering by effective
category policy. Distinct tuples with the same filterable subset remain
separate SKUs. Two focused unit regression definitions added; no Cargo or
PostgreSQL execution (local tools unavailable). Existing Product and Variant
events already refetch the parent through the direct projector; the neutral
driver still reserves the direct product keys and excludes those rows from
scope replacement. Do not register a second writer or switch the serving path
until the complete owner document contract, scope ownership and query cutover
are implemented together. Root attributes, memberships, price/stock,
channel overrides and retired Index table removal remain open.

#### Step 1 checkpoint — scoped selection contract (2026-12-15)

- Starting main: `4a13f8cac02f65f624d587ee220f2093c959a994`.
  Concurrent unrelated main commits were retained during integration.
- The [owning ADR §11a](../../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md#11a-scoped-catalog-axis-predicates)
  now specifies independent root and axis filters, exact canonical UUID pairs,
  request budgets, dictionary admission vs no-match semantics, same-variant
  predicates, scope-specific facet self-exclusion and selected-owner price/stock
  admission. ADR commit `60c62ff0514b59bf0da73980e1ad9d279b8a13cc`
  preceded source implementation.
- `rustok-product-ports::ProductVariantAxisSelection` is implemented in
  [storefront_filters.rs](../ports/src/storefront_filters.rs) at
  `3a1fd542e7bb94cb96c6e6a1df5cf4438a7396ea`: normalized UUID pairs,
  bounded structural admission including serde, repeated decoded URL-value
  round trip, axis-only self-exclusion and a single-eligible-tuple reference
  predicate. Three focused regression definitions cover these rules, including
  Red/M, Blue/L and unused Green. This is a contract and test oracle only;
  tenant/dictionary admission, root deduplication, owner snapshots and
  production facet/visibility/stock/price execution are not implemented here.
- Verification attempts: `cargo check -p rustok-product`,
  `cargo test -p rustok-product --lib`, and
  `cargo test -p rustok-product-ports --lib variant_axis_selection_tests`
  each failed to start (Cargo unavailable, exit 127). The local environment has
  no repository checkout, and `git ls-remote` could not resolve github.com.
  GitHub repository reads and commits succeeded through the connector.
  PostgreSQL, Flutter and rustfmt are unavailable; no behavioral test,
  compilation, mounted-client test or capacity measurement has run.
- Owner predicate checkpoint: `f2103a8bda0fa492a4a146ab3b71f840ce951d84`
  adds exact tenant-owned active dictionary-pair admission and a correlated
  assignment predicate in [attribute_filters.rs](../src/services/catalog/attribute_filters.rs).
  The predicate requires configured/allowed axes, active EAV and option ownership,
  and binds every axis to one Variant. The SQLite regression definition covers
  Red/M, Red/L, OR colors, unused Green, foreign/mismatched dictionary IDs,
  detached EAV and archived options. The owner list and facet paths do not yet
  invoke these helpers: the effective-form and selected visibility/availability
  admission are not established by an assignment predicate alone. No public
  route accepts the new selection.
- Verification retry: `cargo check -p rustok-product`,
  `cargo test -p rustok-product --lib axis_assignments_match_one_variant_and_admit_exact_dictionary_pairs`
  and the focused ports test all failed to start (Cargo missing, exit 127).
  Local Git DNS access also failed. No runtime result is claimed.
- Owner list continuation (2026-12-15): reuses the existing effective-category
  policy resolver, including disabled/forbidden axes and category filterability
  overrides, and admits the complete selected dictionary before matching. Bounds
  category identity acquisition using the existing Taxonomy read budget, then
  applies the correlated axis condition before count/order/page in the owner-local
  `list_published_products_with_axis_selection`. The old owner list delegates
  with an empty selection. A nonempty selection refuses remote-parent-only or
  missing Taxonomy composition and the existing product-card price filter/probe;
  neither can prove this scoped request. Existing Product publication/channel
  visibility is used; separate Variant channel overlays and same-SKU price/stock
  admission remain open. The current schema map loaders still read tenant-wide
  schema/binding data; end-to-end capacity and deadlines need evidence before
  public exposure. A focused category eligibility test is authored, not run.
  No GraphQL/REST/gRPC or client admission is enabled by this checkpoint.
  Cargo/PG/Flutter are unavailable locally, and Git DNS failed; source only.
- Axis facet continuation (2026-12-15): adds the separate owner-only
  `StorefrontVariantAxisFacet` response and `storefront_variant_axis_facets`
  operation. Root predicates are retained, the facet's own axis selection is
  removed, and the actual bucket and remaining axes are correlated through one
  Variant. SQL counts distinct Product IDs before bucket truncation, shares
  the assignment predicate with the list and reuses localized dictionary labels.
  A facet with no active eligible assignments returns no buckets. A source
  regression checks the correlation. Existing product facets do not yet accept
  axis filters; combined facet snapshots, selected remote providers, per-SKU
  visibility/stock/price, bounded schema resolver cost, and public adapters
  remain open. No compilation or runtime evidence; Cargo/PG unavailable and
  Git DNS access failed. No checkbox is closed.
- Shared facet snapshot continuation (2026-12-15): adds the owner-only
  `StorefrontScopedCatalogFacets` response and `storefront_scoped_catalog_facets`
  operation. Product facets keep all selected axes while excluding only their
  own product filter; axis facets keep all product filters and remove only their
  own axis. Both execute within one read transaction, using one category subtree
  and one effective axis policy snapshot, rather than resolving tenant forms per
  facet. Combined requests share the eight-facet budget. Existing unscoped
  requests keep the original price and remote-provider path. Scope-specific
  price/stock and remote Taxonomy remain explicitly unsupported; no public
  adapter or index admission changed. A focused source regression covers independent
  self-exclusion with the same attribute in both scopes. Cargo check and lib test failed to start
  (exit 127, Cargo missing); PostgreSQL unavailable. Source-only checkpoint.
- Canonical assignment projection continuation (2026-12-15): the owning
  [ADR §11b](../../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md#11b-canonical-axis-assignment-projection-and-version-admission)
  now distinguishes canonical actual pairs from filter/visibility admission and
  requires a coordinated Index schema/replay cutover. ADR committed first
  (`92a5b9306ef66b98efc8e3f751c58acec6ee2793`). The Product-owned
  `PRODUCT_VARIANT_AXIS_ASSIGNMENTS_FROM` relation in
  [index_projection.rs](../src/index_projection.rs) is reused by localized
  buyer assignment projection and the correlated list/facet predicates. It
  admits only configured, allowed, active, non-detached and unambiguous
  assignments, never unused choices. Filterability stays at the predicate
  boundary, not in canonical identity. A portable source regression covers
  unused allowed options, ambiguous select values and archived options.
  Source trace confirms axis reconfiguration touches affected Variant
  revisions and publishes ProductUpdated through the existing refresh ledger;
  standalone Variant events also enter that ledger. This is not replay or
  convergence evidence. ProductVariant Index v2 still contains only the derived
  combination string; it is deliberately unchanged. Search's clean-schema
  migration away from retired Index tables remains open. Scoped Product,
  Distribution and Search Cargo commands failed to start (exit 127).
- Current Index contract continuation (2026-12-15): initial-development
  decision supersedes the earlier schema-promotion proposal in ADR §11b
  (`92a9bbb7a0d63dc948f6c190c21de2a9d6d2ea42`). Extend only the current
  ProductVariant replay contract: required typed, ordered actual axis pairs
  in the same SQL snapshot as Variant revision, bounded to the owner axis
  limit, refusing incomplete and ambiguous tuples. Distribution projects
  atomic attribute/option terms into a filterable many-valued `axis_terms`
  field on the existing Variant schema. Existing numeric routing keys,
  Product links, event identity, transport methods and deletion semantics
  stay unchanged. No compatibility adapters or additional schemas.
  Existing incompatible development Index materializations require a clean
  rebuild including registrations and delivery dedupe; do not bypass schema
  fingerprints or erase owner data. Source tests and verifier markers updated.
  Cargo check and focused Distribution test failed to start (exit 127);
  PostgreSQL, runtime replay/rebuild and ranked query admission are unverified.
  Dictionary/schema invalidation and effective channel/price/stock admission
  must still be proved before enabling a scoped Index query.
- Query Graph continuation (2026-12-15): Distribution translates the canonical
  selection into one `AnyLinked(variants, AND(OR(Contains(axis_terms))))`
  predicate. The linked field path remains root-qualified. Existing root filters
  remain outside the Variant scope; future same-SKU price/stock predicates must
  be composed inside it. A unit regression checks the predicate structure and
  an isolated PostgreSQL fixture checks real sparse Red/Small and Blue/Large
  variants, unused Green, cross-variant refusal, distinct Product count and
  pagination. This is a graph building block, not public serving admission.
  The 128-node Index query budget is smaller than the Product maximum of 160
  pairs; full-budget parity remains unresolved and oversized graph requests
  must fail shape validation, never truncate. The fixture includes that refusal.
  Dictionary/effective-schema admission and revision invalidation still require
  proof before public routing. Cargo check failed to start (exit 127);
  PostgreSQL fixture and unit test not executed. No new schema version,
  fallback, migration or serving adapter.
- Current admission continuation (2026-12-15): one Product owner operation
  resolves active dictionary pairs and the effective category policy in the
  caller's read transaction. Owner list and combined facets reuse it.
  Distribution's graph builder combines the resulting primary-category
  membership at the root with the single linked Variant predicate, refusing
  absent evidence and producing a false condition for an empty eligible set.
  The tuple projection deliberately does not contain mutable filterability or
  effective-category flags: changing those flags must withdraw query admission,
  not manufacture SKU revisions. Existing lifecycle archive inspection refuses
  attributes/options referenced by configured axes, allowed choices or EAV.
  Source regressions cover disabling/re-enabling filterability without altering
  canonical pairs and independent graph category admission. The shared owner
  snapshot must still extend to actual graph execution; no public route enabled.
  Root Product term invalidation on dictionary flag changes, Search invalidation,
  and same-SKU price/stock/channel authority remain open. No new version,
  storage or compatibility path. Cargo check could not start (exit 127).
- Embedded snapshot evidence continuation (2026-12-15): extends the axis
  PostgreSQL equivalence fixture with a real Taxonomy category and its custom
  effective Product form. Composes current owner dictionary/category admission
  using the existing `PostgresIndexQueryPort::execute_query_from_snapshot`
  boundary; page, exact count, owner admission and freshness use the same
  transaction and deadline. The fixture commits a category filterability
  withdrawal on a second connection between admission and execution, expects
  the in-flight result to retain its snapshot and the next query to exclude
  the product, then checks restoration and dictionary refusal without changing
  Variant revisions. This is ordinary Index-query evidence only, not a public
  storefront or remote/localized serving plan. The generic Index filter-node
  budget is unchanged pending measured full-budget parity. Cargo check and
  focused PostgreSQL test could not start (Cargo missing, exit 127); no
  execution, performance or convergence claim.
- Axis replay ordering continuation (2026-12-15): the PostgreSQL fixture
  now changes the Blue/Large Variant to Blue/Small under the same UUID, checks
  withdrawal of the stale projection before delivery, applies the current
  owner replay mutation twice, retries the original already-delivered event,
  and verifies that two matching SKUs still yield one Product. It also
  captures an undelivered intermediate Large revision, delivers a newer Small
  revision first, then expects the intermediate delivery to be stale-ignored.
  The fixture writes owner EAV directly to exercise storage clocks and replay;
  it does not prove merchant command/outbox delivery or rebuild convergence.
  Index's existing scalar `In` is not list intersection; reusing it for
  `axis_terms` would violate the typed query contract. The generic 128-node
  budget and explicit oversize refusal remain unchanged until a measured
  compact list-membership contract or budget change is justified.
  Actual `cargo check -p rustok-distribution` and focused integration test
  both failed to start (exit 127; Cargo missing). No runtime evidence.
- Search owner facts continuation (2026-12-15): ADR §11c
  (`a9e79d5477bf9c9047b00fbeeaecb12132177ba2`) specifies bounded complete
  actual SKU tuples and separate current filterability/audience admission.
  `CatalogService::project_search_variant_axes_in` reads one published
  Product in an explicit channel/locale, retains its real Variant identities
  and source revisions, validates the full canonical tuple against configured
  axes before reducing it to the filterable effective form, and retains
  localized option labels. Missing/invisible Product is None; invalid or
  oversized tuples refuse rather than silently truncate. A unit regression
  covers complete-before-filtering validation. The existing Search document
  writer and ranked SQL remain unchanged; this owner read is not a serving
  route or proof of projection freshness. The clean-schema Search migration,
  bounded driver integration, category/attribute sort and facet parity,
  invalidation, and pricing/stock overlays remain open. Cargo unavailable;
  source-only, no compilation or runtime result.
- Next: verify effective category admission from the existing schema resolver,
  verify selected channel/Variant visibility and the owner list with real
  PostgreSQL fixtures, then connect scope-specific facet operations before totals,
  sorting and pagination. Then trace Index/Search projection and replay,
  transport parity, stock/price owner joins and both web clients.
  Do not enable an adapter that ignores the selection. No checkbox is closed;
  the existing public list, facets, storage, clients and deployment stay unchanged.
  Steps 5–7 must remain decisions grounded in actual use cases and measurements,
  not automatic schema additions.

### Accepted variant-axis target

[Unified variant axis architecture](../../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md)
is the accepted target for Product variant identity. Implementation is **In progress**. Current
writers already use the unified model; the ADR's historical legacy inventory is not evidence
that similarly named current dictionaries, journals or installed rows may be deleted.

Product already owns [category rules](../../../../DECISIONS/2026-07-01-product-category-bound-attribute-schemas.md),
[sparse combination selection](variant-combinations.md) and
[atomic reconfiguration](variant-axis-reconfiguration.md). The [web buyer](#buyer-source-implementation-and-handoff-2026-10-30)
selects existing variants. Reuse these entry points and the common attribute
dictionary. Preserve variant UUIDs, existing receipts and saved values. Do not
reintroduce a separate ProductOption dictionary or generate every combination.

Steps 1–3 cover the current feature delivery. Step 4 (Flutter) is deferred and
is not a completion gate for this refactor. Steps 5–7 require a decision based
on actual catalog needs. Document the outcome of each decision here. Before changing an
accepted rule, update the owning contract and ADR under AGENTS.md §11. Implement
and verify the agreed design, or record why the existing behavior should remain.
An unresolved decision leaves its step open.

Delivery status (2026-12-19):

- **Step 1:** Same-SKU selection and exact facets are verified in the explicitly
  scoped Product Search pilot, including mounted Next, Leptos SSR and the
  native and GraphQL routes against PostgreSQL. This does not switch ordinary
  Search or prove replay on a deployed relay. Keep public cutover separate from
  closed-pilot acceptance; the latter still needs a review of the remaining
  transport and storefront criteria below.
- **Step 2:** Owner acceptance covers create and publish, activation, schema and
  category changes, and axis removal. The remaining feature acceptance is the
  merchant's publish flow in both mounted web admins. No live scope migration
  has been requested; audit existing bindings before proposing one.
- **Step 3:** Mounted Next and Leptos editor checks cover sparse drafts,
  localized labels, collisions, stale preview, lost replies and shared option
  permissions. Reconcile the checkpoints below against the editor acceptance
  checklist; do not treat recovery of a write that never reached the owner as
  verified.
- **Step 6:** The current 256-SKU limit passed owner, Index replay, quote HTTP
  and buyer browser checks. No capacity increase is proposed.
- **Steps 4, 5 and 7:** Flutter stays deferred. Use an allowed subset for a
  product-specific selection; private option identity and numeric units need
  concrete catalog requirements before changing the model.

### 1. Match filters and facets on one variant

- [ ] **Product contract.** Start with [attribute filters](../src/services/catalog/attribute_filters.rs),
      [facets](../src/services/catalog/facets.rs) and [index terms](../src/index_projection.rs).
      Today these read product values. Define a scoped axis selection in the
      published Product query contract. Keep existing product predicates independent,
      including when the same code can occur at both levels. Specify allowed IDs,
      bounds, invalid input errors and URL round trips before changing transports.
- [ ] **Product reads.** Match actual assignments on one visible variant. Apply OR
      within an axis and AND across axes, alongside existing product predicates.
      Respect the effective schema, filterability, tenant, channel, publication,
      locale and caller visibility. Exclude detached values and unused choices.
      Apply eligibility before totals, sort and pagination. Count distinct products
      per facet bucket, excluding only that facet's own filter.
- [ ] **Index and Search.** Preserve attribute/option pairs per variant through
      [projection and invalidation](../../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md#11-projection-and-index).
      Verify revision changes, replay, rebuild and removal after SKU or axis edits.
      Compare the selected Product read path with indexed results under the
      [Query Graph contract](../../../../DECISIONS/2026-12-03-index-query-graph.md#invariants).
      Product owns catalog facets. Search owns ranked facets and audience checks.
      Publish filter metadata through the existing owner ports. Never parse
      `combination_identity` in a client or read another owner's private tables.
- [ ] **Clients and availability.** Carry the selection through GraphQL, native,
      REST and standalone adapters where they expose the operation. Exercise both
      Next and Leptos catalog filters, facet counts, deep links and reset. For a
      query requiring stock or a qualifying price, bind those checks to the same
      variant through Inventory and Pricing. Use the [Index fixture](../../rustok-index/docs/implementation-plan.md#one-product-one-matching-variant)
      for the proposed combined query. Verify provider errors separately from zero
      matches. The fixture does not establish a public price sort or stock filter.

Use these cases across owner tests, transports, search and clients. A shirt has
Red/M and Blue/L. Its axes also permit Green, but no variant uses it.

| Request or change | Expected result |
| --- | --- |
| Red + L | No match, even though both values occur on the product |
| Red + M | One product. After choosing Red, the Size facet counts M once and L zero times |
| Red or Blue, no size | One product across all pages, even when two variants match |
| Green, hidden variant or detached value | No match and no contribution to counts |
| Red/M sells out, Blue/L stays stocked | Red/M still exists. A Red/M query requiring stock excludes the shirt |
| Reassign Blue/L to Blue/M and replay the update twice | Blue/L disappears, Blue/M counts once, variant UUID unchanged |

### 2. Remove duplicate entry at publication

The current Product command now checks the stored SKU-axis configuration
against the live category when publishing a draft, both through Publish and
through a status update to Active. It checks ordinary Product/Variant value
requiredness separately. Axis-only settings use
`scope = variant`: their values are the existing SKU option assignments,
not a second Product value. A required `both` binding still means two
independent facts. Before changing a shared definition, inspect the current
effective forms, including inherited bindings and per-category overrides,
and any existing Product-level values. No tenant definitions or values
were migrated.

The local PostgreSQL 18.7 regression proved that a required variant-only
Color publishes from the two SKU assignments without adding any Product
attribute row. A draft missing a required axis, or missing the independent
Product fact after changing the fixture to a required `both` binding,
stayed draft with unchanged revision and no publication event. Successful
publication emitted one event, retry emitted none, and an ordinary Variant
EAV patch could not replace a configured axis. The Full host delivered the
successful event via Outbox; GraphQL, Leptos SSR and Chromium/Next then ran
the existing sparse-catalog Search checks.

The follow-up PostgreSQL owner regression passed atomically creating and
publishing a product with two SKUs and no Product-level Color. Missing
required axis, an independent Product value under a required `both`
binding, and an ordinary SKU edit targeting an axis all refused without
leaving catalog rows or publication events. An exact receipt replay
returned the original Product and did not create another one or publish
twice. Activation via a status update also refuses the missing axis.
Moving an active Product to a stricter category rolls back without the
new required Product fact; with that fact in the same command, the move
succeeds without adding Product Color. Removing the required Color axis
is refused in both preview and application and preserves the original
SKU identities.

The follow-up on main `2191e7decf` passed both disposable PostgreSQL
tests. A default axis hint on an allowed Finish binding did not affect
published Products. Tightening the same binding to a required axis, or
adding an unmet required Product fact, was refused with no new binding
or outbox event. Size was then made an ordinary required SKU value while
remaining an optional axis. Removing it from Red/Small + Blue/Large kept
both SKU UUIDs, the stored Size values, base prices, inventory items and
levels, and variant images. The previous preview was refused on a new
apply. Removing Size from Red/Small + Red/Large reported a duplicate
combination with both SKU UUIDs; apply refused the plan and left the
original preview state unchanged. These are owner-command regressions.
Mounted admin workflows and live-tenant inventory before any scope
migration remain open; no migration or public pilot rollout was performed.

- [ ] Trace [required values](../src/services/catalog_schema_service/values.rs)
      and [schema changes](../src/services/catalog_schema_service/policy.rs).
      `scope = both` currently permits independent values and ordinary requiredness
      checks both levels. Distinguish that rule from `variant_axis_policy = required`
      and the editor's default hint. Use variant scope for axis-only data.
- [ ] Derive displayed choices from actual eligible variants. Publishing a multicolor
      shirt must not require a fictitious product color solely to enable filtering.
      Keep genuine product facts independent. Identify existing required `both`
      bindings and conflicting values before changing semantics or migrating data.
      Test create, publish, active edits, category moves, schema changes and axis
      removal. Verify ordinary variant patches cannot overwrite configured axes.

### 3. Simplify the two web editors

- [ ] In Next and Leptos, let the merchant add an option in the product editor,
      choose an eligible attribute, restrict its values and pick actual combinations.
      Reuse authorized dictionary commands for missing values. Explain missing
      category, policy and permission constraints without silently editing a shared
      schema. Show the impact of shared edits within the caller's permissions.
- [ ] Exercise both mounted editors with localized labels and keyboard navigation.
      Verify sparse creation, stale previews, collision diagnostics, exact retry
      after a lost response and preservation of unsaved input. Removing Color from
      Red/M and Blue/M must report the collision without losing either variant,
      its prices, inventory links or images.

**Keyboard and recovery checkpoint (2026-12-18).** Next and Leptos now include
the localized axis name in the move/remove button labels, and focus preview
after removing a draft axis. Chromium exercised the actual Next axes component
in English and Russian with a test-provided owner preview: exact proposal,
keyboard focus, both affected SKU IDs and refused apply. This was an isolated
component check, not a live catalog. Next's recovery fixture now also verifies
that an open peer conflict blocks replay without discarding the stored request;
after the conflict clears, replay sends the same input, locale and key.

Product Admin now passes the scoped `cargo check` for both `ssr` and
`wasm32-unknown-unknown --features hydrate` after fixing build blockers in the
editor, catalog UI, transport imports and shared SEO panel. This is not
mounted Leptos evidence. The focused Next axis and save/retry suites passed
25/25; the full Product suite improved from 222/248 on clean HEAD to
232/248, with no new failing cases. Next host typechecking still reports
missing pagination constants in the unchanged Forum package.

The Product atomic-save source guard now follows the mounted Leptos document
journal dispatch instead of looking for the acknowledgement inside the submit
closure. All 25 verifier fixtures passed, including dispatch bypass, a second
write from the journal transport, and an ordinary acknowledgement that would
refetch over another unsaved draft. Explicit recovery must reload the owner
projection. These source checks do not replace the browser recovery scenario.

The first full Admin WASM build reached a Page Builder hydration layout depth
limit that `cargo check` did not exercise. The Page Builder Admin crate now uses
the same recursion limit as the Admin host and Product Admin. The full
`hydrate,ui-commerce` debug build succeeded, but its 1,101,053 functions exceed
the locked wasm-bindgen CLI's 1,000,000-function input limit. No browser test
started with that artifact. The next run uses an optimized WASM build with
the same features and Admin route base, then the live Chromium fixture.
The stylesheet builds and Playwright lists all four locale/host cases;
neither check is evidence that the Leptos editor works in the browser.

A later native build reproduced the same pagination resolve-depth error in
Finance, Tasks and Party. The shared Leptos DataGrid footer now erases its
nested view type at the component boundary. Grid, Party and Tasks passed 18
SSR tests in total, with no Tasks-specific recursion override. The refreshed
optimized Admin WASM and wasm-bindgen also passed. The embedded host and
browser collision evidence are recorded separately below.

A live collision scenario for both editors and languages is in
[`variant-axis-collision.spec.ts`](../../../../apps/next-admin/tests/product-admin/variant-axis-collision.spec.ts).
Run it from `apps/next-admin`:

```sh
npm run test:e2e:product -- variant-axis-collision
```

Use a disposable PostgreSQL catalog and an authenticated operator. Seed the
same Product with optional Size and two saved variants Red/Small and Red/Large,
with localized labels. Set `RUSTOK_PRODUCT_AXES_COLLISION_SKU_IDS` to their two
variant UUIDs (comma-separated). Set `RUSTOK_PRODUCT_AXES_{EN,RU}_SIZE_LABEL` to
the fixture's exact localized Size labels. Supply the Playwright storage state
path for each host through `RUSTOK_PRODUCT_AXES_{NEXT,LEPTOS}_STORAGE_STATE`.
For each run set `RUSTOK_PRODUCT_AXES_{NEXT,LEPTOS}_{EN,RU}_EDITOR_URL` to the
mounted edit URL in that interface language; a host/language without an editor
URL is skipped. The test does not save: it checks keyboard focus, exact
conflict identities, disabled Apply and the dirty title before reload, then
checks the saved title and restored Size axis after reload.

**Mounted Next checkpoint.** Both language runs passed in Chromium against the
actual Next editor, Axum and a disposable PostgreSQL database. The operator
signed in through the normal credentials flow. The first live run found that
both GraphQL clients sent the wrong input type name; preview and apply now use
the existing schema name `SetVariantAxesInputObject`. The repeated Next
preview showed both conflicting variant UUIDs, left Apply disabled and kept
the unsaved title in the open editor. Reload restored the saved title and Size
axis. The owner readback confirmed unchanged Product revision, SKU identities and axes.
This run did not submit a valid axis change or test a lost reply in the browser.

To provision the Next fixture automatically, point
`RUSTOK_MIGRATION_SMOKE_ADMIN_URL` to an isolated PostgreSQL instance and
`RUSTOK_INSTANCE_ROOT` to an empty absolute directory. With Chromium installed:

```sh
RUST_MIN_STACK=8388608 RUSTOK_PRODUCT_AXES_NEXT_BROWSER=1 \
  cargo test --locked -p rustok-server --no-default-features \
  --features mod-commerce,embed-storefront --test product_search_pilot_host_postgres \
  -- --ignored --exact product_create_publication::create_and_publish_uses_variant_axis_values_without_root_duplicates
```

The same fixture selects Leptos with `RUSTOK_PRODUCT_AXES_LEPTOS_BROWSER=1`
and the additional `embed-admin` feature, using embedded Admin assets built
with `csr,ui-commerce` and the `/admin/` browser route base. For the static
embedded shell, the release build plan selects CSR: `hydrate` uses the native
server-function login transport instead of the browser cookie-session endpoint.
The earlier hydrate build compiled and Chromium rendered the sign-in form,
but it did not authenticate or reach the editor. With the embedded CSR build,
both Leptos Playwright cases passed in Chromium (English and Russian, 25.6 s
total) against the same Axum/PostgreSQL fixture. The browser signed in using
the normal cookie-session endpoint, navigated to the real editor, reported
both conflicting variants, blocked apply, and preserved the open title
draft. The owner readback confirmed unchanged Product revision, SKU
identities and axes.

The joint Chromium run passed all four Next/Leptos × English/Russian cases
against the same disposable PostgreSQL catalog after aligning Next's initial
editable language with the language of the effective form and attribute
values. An enabled interface locale is selected first, otherwise the enabled
site default. Next also seeds the draft values under the actual read locale,
not hardcoded English. Reload preserved the Russian axis label, and the
owner readback confirmed no change to the Product revision, SKU identities
or axes. Twenty focused Next locale and retry tests also passed.

**Mounted successful apply.** With the same isolated PostgreSQL fixture,
set `RUSTOK_PRODUCT_AXES_APPLY_BROWSER=1` in addition to the selected host
flags. The fixture supplies a separate Product with Red/Small and Blue/Large
for each host/language. All four cases passed: a keyboard preview followed by
explicit confirmation applied the Size removal, the dirty title remained in
the open editor, and reload showed the saved title and no Size axis. The
owner readback confirmed exactly one revision per Product, unchanged SKU
identities, price/inventory/image links and ordinary Size values. The collision
control Product was unchanged. The write scenario refuses non-loopback hosts.

**Mounted stale preview.** Add `RUSTOK_PRODUCT_AXES_STALE_BROWSER=1` to the
apply fixture. After the browser obtains and confirms its preview, the
fixture issues a real owner command that changes the vendor at the current
revision. All four Chromium cases rejected the obsolete apply, kept the
dirty title in the open editor, and left the restored axis locked after
reload until the operator explicitly opens a fresh editor. PostgreSQL
confirmed the vendor change was the only revision increment, both axes and
all SKU links remained, and no title draft was saved.

**Mounted lost reply.** Add `RUSTOK_PRODUCT_AXES_LOST_REPLY_BROWSER=1` to the
apply fixture instead of stale mode. Playwright forwards the actual write and
holds its successful HTTP response until an independent PostgreSQL read
confirms the revision and new axes. It then discards that response. After
reload, both editors restored the pending operation and only retried on an
explicit click. All four cases sent the same Product, locale, idempotency key,
proposal and preview token. The owner confirmed exactly one revision and
one Product update event for each case, unchanged SKU/price/inventory/image
links and Size selections, and no write of the dirty title.

**Mounted sparse creation fixture.** Set `RUSTOK_PRODUCT_AXES_CREATE_BROWSER=1`
with the same isolated database and selected host flags, without the apply
or recovery flags. The browser opens a real create screen, picks the Lamps
category, adds the optional Size axis, and chooses only Red/Small and
Blue/Large. On 2026-12-18, all four Chromium cases passed against a
disposable PostgreSQL 16 database (Next and Leptos, English and Russian).
PostgreSQL confirmed one localized draft per case, exactly the two selected
SKU tuples, no duplicate axis values at Product scope, and four create
events from the fixture operator. An earlier run stopped at Leptos sign-in
after an Auth clock fault. A later run passed the four editor cases and
PostgreSQL readback but logged an Auth clock fault at the end. The editor
result does not establish an Auth fix; the Auth implementation plan tracks
the unconfirmed clock-store commit separately. Option authoring still needs
separate evidence.

**Allowed-value subset checkpoint (2026-12-18).** Both mounted editors
in both languages showed tuples for a third eligible Size value in the
Lamps dictionary. Unchecking that value removed its tuples, without a
shared write. PostgreSQL confirmed that the four saved drafts each
allowed only Small and Large, kept exactly the two picked SKU tuples,
and left the third shared option active. This verifies product-local
restriction, not creation of a new dictionary option from the editor.

For in-editor option authoring, use the existing shared Product schema
write and require its permission; make the dictionary scope explicit
before the action. Creation must not automatically broaden the product's
selected subset. Preserve the dirty draft, use the same request key on
retry after an unknown outcome, and re-read the effective category form
before offering the new option. The current transports acknowledge
creation with a boolean, not the new option ID.

**Editor authoring checkpoint (2026-12-18).** The real Next create editor
passed the English control and a Russian Chromium scenario that added a
localized Size via the shared dictionary action. The refreshed category
form showed the new value unchecked, and the title and two selected
draft SKUs survived. PostgreSQL readback confirmed both saved drafts and
their exact allowed values and tuples. Unknown Next replies reuse the
same explicit key while the dialog remains open. The mounted Leptos create
editor also passed the English control and the Russian authoring scenario
on Chromium with PostgreSQL. The Russian case added a localized Size through
the shared dictionary action; the refreshed form offered it unchecked and
kept the draft title and two selected SKUs. PostgreSQL confirmed the saved
drafts, their allowed values, and the exact two SKU tuples per draft.
Neither browser result verifies recovery after a reload or a separate
low-privilege operator session.

**Shared option permission checkpoint (2026-12-18).** A PostgreSQL
regression test exercised the Product owner ports with `products:read`
and `products:create`, without `products:manage`. It saved a draft with
two SKUs and rejected option creation without inserting a dictionary row.
The same option request succeeded once the context included
`products:manage`. The follow-up Chromium run started from `52e133e605`
and passed all four signed-in Manager scenarios across Next and Leptos.
The English controls saved drafts; the Russian scenarios received the
explicit permission denial, then saved their drafts with the same titles
and two selected SKUs. PostgreSQL confirmed the exact allowed Size values
and SKU tuples on all four drafts and that the shared Size dictionary
still held exactly its three original options.

**Shared option reload checkpoint (2026-12-18).** Four Chromium cases on
`d1d253aa53` with the local fixture changes passed on Next and Leptos.
Both Russian cases let the owner commit an option, dropped the successful
reply to the editor, and reloaded the page. The fresh category form
showed exactly one instance of the saved option without re-sending
the write. PostgreSQL confirmed one localized option per host and the
exact two allowed SKU tuples in the drafts re-entered explicitly after
reload. Unsaved draft fields were not restored automatically; this
does not cover recovering a request that never reached the owner.

### 4. Bring mobile selection to parity (deferred)

Deferred by the maintainer on 2026-12-16. No Flutter changes or mobile parity
checks are required to complete the current Product/axis work. Keep the item
for a separate mobile initiative if it resumes.

- [ ] Extend the [Flutter catalog](../../../../rustok_mobile/packages/rustok_catalog_mobile/README.md)
      repository, host GraphQL selection and detail screen beyond the current list
      of variants. Reuse the web buyer cases for partial choices, missing combinations,
      unavailable stock, localized labels, compatible images and the default variant.
      Test that changing a choice invalidates the prior quote and Cart receives only
      the selected variant UUID. Cover repository, widget and mounted host behavior.

### 5. Decide when an option should be private to a product

- [ ] Compare a merchant's one-off choice with an existing allowed subset and
      category binding. If true isolation is needed, specify ownership, visibility,
      permissions, localization, reuse, archival and cleanup within the single
      dictionary. Test that editing product A cannot change product B or expose
      private choices in global discovery. Preserve existing order references.

**Product-local subset checkpoint (2026-12-19).** A server integration test
on `9dd2d437eb` with the local fixture change passed against PostgreSQL.
Reducing the allowed Size values of one product from Small/Large to Small
kept both of its SKUs and did not change the second product's revision,
configuration or Blue/Large SKU. The shared Large dictionary entry stayed
active. Use a product-local subset when only the selection differs; introduce
private option identity only for a concrete requirement to hide the value
itself. This check does not cover private discovery or order references.

### 6. Measure capacity before increasing limits

- [x] Distinguish the owner limits (32 axes, 256 choices per axis, 256 variants)
      from the [editor limits](variant-combinations.md#bounds-and-local-filters).
      Test 255, 256 and 257 variants. Compare 20 colors × 10 sizes × 3 materials
      with a sparse selection and with demand for all 600 variants. Record read
      sizes, latency and reconfiguration lock time. Check creation, preview,
      receipts, index replay, buyer selection and quote limits together.
      Never treat a partial page as complete membership or truncate a request.

**Buyer capacity checkpoint (2026-12-19).** On `9dd2d437eb` with local
tests, Leptos buyer core passed 7 tests and Next storefront buyer passed 52.
Both admitted 255 and 256 persisted tuples from a 20 × 10 × 3 option grid,
selected the final actual SKU, and did not invent the next unpersisted tuple.
Both refused projections with 257 or 600 SKUs. Leptos sent the full admitted
SKU list into the quote request and refused a 257-ID request. Next accepted a
complete quote and refused one missing or substituting a SKU. These are client
core checks, not mounted or PostgreSQL capacity measurements. Owner writes,
preview/receipts, replay, read sizes, latency and lock time remain open.

**Owner capacity checkpoint (2026-12-19).** On `9dd2d437eb` plus the
local fixture, real Product commands on disposable PostgreSQL 16.13 created
255 and 256 distinct SKUs from the same 600-combination grid. Preview
returned every persisted SKU. The receipt replay returned the same applied
configuration with a single Product revision increment and no SKU identity
changes. Appending SKU 257 left the Product unchanged; creates with 257 or
600 SKUs left the Product and Variant row counts unchanged. One unoptimized
local run measured create/preview/apply at 10348/27/14661 ms (255) and
3175/15/1027 ms (256); preview JSON was 198038 and 198814 bytes. The wide
variation is not a capacity curve or a lock-duration measurement.

**Lock diagnostic (2026-12-19).** A separate unoptimized PostgreSQL run
with statement timing passed. The shared schema lock and Product row lock
were held through commit for approximately 13.88 s at 255 SKUs and 0.85 s at
256. This estimates time held, not time waiting to acquire either lock.
The two auto-title label reads (before/after the reorder) took 6.65/6.67 s
in the slow case and 193/192 ms in the other; commit itself took 351/295 ms.
Both cases ran in fixed order on a fresh local database. These observations
identify the query to profile, not a 255-SKU limit or a production percentile.
A separate `auto_explain` run reproduced the slow path. For the before
and after title reads at 255 SKUs the planner estimated 2 rows, returned 765,
and performed 7.61 million option-assignment index probes with 16.0 million
shared buffer hits per call. The join expanded dictionary options against
variants before matching their actual assignments. At 256 SKUs, later in
the run, the same before/after reads used 89,856 probes with 334,790 hits.
This is evidence of a bad join order, not of a threshold at 255 SKUs.
**Title query change (2026-12-19).** Materialize the selected owner
assignments on PostgreSQL before joining dictionary labels. A separate
unoptimized, fresh-database run of the same fixed-order PostgreSQL scenario
passed: create/preview/apply was 2930/20/551 ms (255 SKUs) and
2849/35/742 ms (256 SKUs), versus 11085/30/15513 and 3162/16/1082 ms in
the instrumented baseline. Preview JSON was unchanged in size. Every SKU
retained its identity and had the expected reordered display title and
stored English title. One captured 765-row title read took 27.7 ms,
with 765 assignment-option index probes and 14,714 shared buffer hits,
versus 7.61 million probes and 16.0 million hits in the slow baseline.
This is one local comparison, not a production percentile. A SQLite
query comparison also preserved locale fallback, axis order and
owner/detached filtering. All 14 Rust projection tests passed with
`rustok-api/server`, including localized/default titles and preserving authored
names on reorder.

**Index replay checkpoint (2026-12-19).** PostgreSQL passed the native
Index source load for 255 and 256 SKUs before/after the reorder: every SKU
advanced its source revision without changing the indexed fields or canonical
axis terms. A cursor scan with 127-row pages returned the same full 256-SKU
membership and mutations as the targeted load. The PostgreSQL Index store
applied one representative predecessor and successor, recognized exact
redelivery of the successor, and ignored the predecessor under a new
delivery key. This verifies the in-process source and store, not transport
through an external event broker.

**Pricing capacity checkpoint (2026-12-19).** With real Pricing and
published Product read ports on disposable PostgreSQL, 255 and 256
published SKUs returned the exact same membership from both owners
after the reorder. Every price matched its SKU: USD 19 except
the last fixture SKU, USD 37. Pricing rejected 257 IDs before lookup and
rejected replacing one of the 256 IDs with a real SKU from another Product.
One local run took 7/6 ms in Pricing and 106/117 ms in the Product projection
(255/256). These are in-process port timings, not HTTP request latency.
**Mounted quote checkpoint (2026-12-19).** The production Axum router on
disposable PostgreSQL returned the same 256 SKU prices from
`storefrontPricingProduct` GraphQL and the native Leptos quote route.
Leptos refused incomplete (255), wrong-Product replacement (256), and
oversized (257) requests without returning a quote. The first run exposed
that Leptos required explicit tenant-module intent even when Commerce
was effectively enabled by deployment defaults. It now reads the same
Modules owner policy as GraphQL and still checks the live Channel.
The passing fixture asserts there is no explicit tenant enablement.
A separate run used the real Channel owner and its Outbox to disable
Commerce on the serving Channel. Both routes stopped returning quotes;
removing only that binding restored the same 256 prices on both routes,
without a tenant enablement override. This mounts both server transports,
not Chromium or their full browser UIs.

**Browser capacity checkpoint (2026-12-19).** Both Next and native Leptos
passed the same guest scenario in Chromium against the real server and
disposable PostgreSQL 16. The last of 256 real SKUs opened at USD 37;
switching to a compatible color showed USD 19; changing quantity to two
returned the exact 256-SKU quote again, with no Cart write. Leptos also
rendered the last SKU and its initial price with JavaScript disabled.
The Leptos document returned HTTP 200 in 347 ms in this local run, versus
the earlier 30-second timeout. The initial quote is resolved before
rendering the buyer island. The native quote client now permits this
public read for guests without changing server-side access policy.
These checks validate the existing limit, not a higher limit or production
latency. The Next dev server logged a separate favicon HTTP 500 in this
fixture; the Product document and quote checks passed.

### 7. Evaluate numeric choices and units

- [ ] Today axes require an active `select` attribute with variant or both scope.
      Compare predefined options against a real measurement use case requiring
      numeric ordering or conversion. If needed, define exact precision, units,
      equality, localized display and stable option identity before changing storage.
      Test equivalent units (1 L and 1000 mL), invalid conversions and duplicate
      combinations. Keep free-form personalization and paid services outside SKU axes.

### Verification for each step

Run focused tests through the affected owner and consumer entry points. For Product
Rust changes start with `cargo check -p rustok-product` and
`cargo test -p rustok-product --lib`, then exercise changed packages individually.
Use PostgreSQL for storage, concurrency and replay cases. Share expected examples
between Next and Leptos and verify mounted behavior for UI changes. If the deferred mobile step resumes,
run Flutter tests in the affected package and host. Record unexecuted checks explicitly.
Source guards alone cannot close a behavior or deployment requirement.

## Earlier implementation and verification

### Downstream owner continuation (2026-10-30; step 8 in progress)

A bounded source slice now shares checked UUID-based checkout stock demand and exact
Product/SKU/fulfillment/context correlation between direct and staged Commerce. Channel
completes saved selectors without page/default fallback; Inventory scopes only new identity
allocations while preserving exact receipt replay/release. No SKU or stored owner link is
retired and no historical migration is changed. See the
[Commerce plan](../../rustok-commerce/docs/implementation-plan.md#product-downstream-continuation-2026-10-30)
and [ADR contract](../../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md#10e-downstream-sku-contracts-2026-10-30).

Regression sources are unrun, and source checks are not Rust/database/mounted evidence.
Selected Product identity is now carried into Pricing in source: optional lean capability,
mandatory tenant-correlated responses before price IO, mandatory full-runtime factories and
actual Commerce/native/staged repricing roots. External capability failure refuses rather than
rebuild local Product; external SKU authoring is explicitly unsupported until its write protocol
exists. See the [Pricing plan](../../rustok-pricing/docs/implementation-plan.md). Real remote
execution, Cart quantity/tier mutations and the complete Order/Fulfillment/stock/outbox/Index/
selected-runtime chain remain open; step 8 is not complete.
The 2026-10-31 [Inventory adoption source handoff](../../rustok-commerce/docs/implementation-plan.md#inventory-owned-reservation-adoption-2026-10-31)
now keeps reservation binding mutation with Inventory and preserves UUID-based downstream lineage.
This removes one concrete direct-write leak; it does not close shipment/return/outbox/Index or runtime
verification, and adds no schema/history rewrite or new receipt.
The bounded [return-restock identity continuation](../../rustok-commerce/docs/implementation-plan.md#return-restock-identity-source-evidence)
now correlates saved Order SKU/quantity through the selected read port and scopes Inventory's
allocation/receipt replay. It adds no receipt/schema/history rewrite; 33 Rust/23 MJS definitions
remain unrun. The archived receiving-location correction preserves read-only replay while
refusing new stock at closed locations under the existing storage guard; no automatic
reactivation, relocation or key rotation occurs. Shipment/cancel/reopen tenant/allocation/history, lifecycle overlap and complete
outbox/Index/runtime convergence still remain open; this is not full return/step-8 completion.
Native physical stock now has I-owned canonical root outbox invalidations in the local
mutation transaction; [owner plan/evidence](../../rustok-inventory/docs/implementation-plan.md#native-stock-outbox-continuation-2026-11-01-source-only).
Preparation/exact replay/no movement do not publish; equal-availability shipment does.
The v1 quantities remain descriptive global availability, not stock movement deltas. Added
16 Rust/10 Node definitions are all unrun. Existing Search refetch wiring is traced, not
runtime delivery or generic Index/normal reservation convergence. No new schema/capability,
unpaid-return policy or inspection top-up is inferred; full step 8 remains open.

Step 9 remains consumer- and persisted-state-led, not a name-based deletion pass.

### Variant-axis continuation (2026-10-29)

This is ordinary feature work against base `16cb22206ca19de8218f47a1056d946105c7b09f`,
not execution or advancement of the reference/audit cursor.

**Saved source changes (not runtime-certified):**

- Schema/category binding inputs accept optional `variant_axis_policy` and
  `default_variant_axis` patches. Omission retains an existing binding; a new binding defaults
  to `forbidden`/`false`. The merged pair is validated, not only the supplied fields. Allowed
  and required axes require an unarchived `select` definition with `variant`/`both` scope.
- Canonical effective forms retain inheritance, reusable-schema, local overlay and independent
  clone-snapshot precedence. Unknown policy, invalid default hints and missing/malformed clone
  snapshots fail closed rather than masquerading as empty/forbidden forms. Product EAV inputs
  do not admit variant-only definitions.
- Policy-affecting binds, category mode changes and clone creation share a PostgreSQL tenant
  advisory transaction fence with Product/category/axis/EAV writes. Schema writers take the
  exclusive fence before before/after reads; Product writers take the shared fence before
  aggregate locks. SQLite reserves its writer before reads; unsupported engines fail closed.
  Changed effective categories (including inherited descendants) scan Products in pages of
  128 and refuse invalidation with at most eight UUID-only examples plus `has_more`.
  Refusal does not modify SKU identities, assignments, stock, prices or outbox state.
- Initial axes are installed inside the existing Product create transaction before selected
  SKU tuples are inserted. There is no intermediate default SKU for an axis-bearing Product
  and no Cartesian generation. Existing canonical command receipts remain the write boundary.
- Next and the routed Leptos editor expose eligible axes, allowed values and explicitly selected
  sparse tuples. Required/default suggestions seed the first untouched category draft; later
  category/value/axis changes retain rows and block invalid saves instead of silently pruning
  or rebasing them. Draft bounds are 32 axes, 256 values per axis and 128 initial SKUs; the SKU
  bound is a client draft bound, not a new owner-wide import limit.
- Both admin clients send assignments for standalone SKU creation. The shared Leptos SKU
  section is now mounted in `ui/product_editor.rs`; its projection reload merges only confirmed
  variants/axes and does not overwrite dirty document fields. Existing-axis saves are guarded
  during an unsaved category change. The newly mounted section does not expose deletion before
  a stock-safe owner retirement contract exists.
- The Next browser journal stores exact sparse create snapshots under the existing scoped
  recovery identity. Persisted pre-axis scalar create attempts remain readable and replay their
  original shape; they are durable pending requests, not a second canonical write model.

- Existing-axis reconfiguration now uses the selected command provider for preview and the
  existing receipt-bound command for atomic CAS application. Both admin clients expose full
  target tuple correction/confirmation and immutable, scope/locale-bound recovery. Configuration
  row IDs, Variant UUIDs and removed-axis EAV are retained. Native axes use JSON input; no
  transport/provider fallback follows an unknown response. Detailed semantics, bounds and
  outstanding gates live in the [owner contract](./variant-axis-reconfiguration.md).

- Bounded local combination browsing/picking is implemented in both admin clients, reusing
  existing atomic Product create and standalone SKU create. Configured-axis subsets are the
  candidate source; filters never change them. The picker checks complete saved membership
  (up to 256), refuses spaces above 4096 and generates only a 12-row page. Explicit picks add
  one initial draft or replace only the saved-SKU form's tuple; no price/stock is inferred.
  Saved assignments are visible in the SKU lists. Blank initial price is absent, explicit zero
  remains a price and orphan compare-at refuses. See the [workflow and source-only gates](./variant-combinations.md).
- Error-review corrections preserve a picked Leptos manual tuple through control mounting,
  clear and metadata refresh. Retained unavailable choices stay visible; filter resets no longer
  write through a reverse control effect. New-Product save ignores unused scalar inventory when
  explicit rows supply the actual values. Next validates assignments only for creation and binds
  the intended writer, refusing a missing callback instead of falling through to create or closing
  without a write. The price-save VM harness now supplies busy/disabled/localization bindings.
  Added regressions are source only and were not executed.

- Standalone SKU creation now has immutable full-request recovery in **both** clients through
  the existing owner command/receipt. Leptos shares the axes journal/browser mechanism and
  selects native JSON or metadata-preserving GraphQL before IO. Next extends its Product
  journal/action/recovery-only route with a distinct Variant acknowledgement, not a fabricated
  Product revision. Exact body/key/original locale survive reload, unavailable Product GET,
  unknown outcomes and explicit terminal correction. Missing storage, late acknowledgement
  CAS and terminal-only rotation fail closed. Stable root fences cover axes and SKU creation;
  stale auth/bootstrap/owner responses cannot retarget Leptos recovery. Both reference entry
  paths reuse the keyed routed editor for selected Products, not their old GET-dependent form.
  The obsolete memory-only standalone creator is removed, not retained as a second path. Details and bounds are in the
  [same owner recovery contract](./variant-axis-reconfiguration.md#standalone-sku-creation-and-recovery).
  Other Leptos CRUD outside the axes/SKU/definition journals remains memory-only/GraphQL-backed
  and is not certified durable.

- Attribute/option lifecycle now uses the selected schema ports and existing owner receipt
  ledger: presentation-only updates, reference-checked archive and same-ID non-cascading restore.
  Both admin clients persist full dictionary command/key/scope/original locale before IO, recover
  without dictionary GET and require explicit terminal Fresh. Shared `attribute_id`/`option_id`
  keys and retained missing targets prevent an implicit parent/first-option replacement. Defaults,
  immutable identity, EAV/SKU assignments and cross-owner links are not rewritten. Deferred stable
  code hints remain metadata, not applied assignments. Source tests include strict preparation,
  receipts/recovery, missing projections, SQL bounds and separate-connection reference creation
  versus archive; they were not run. The [bounded contract and unexecuted gates](../../../../DECISIONS/2026-09-18-unified-variant-axis-architecture.md#10c-attribute-and-option-definition-lifecycle)
  do not certify Rust, database or mounted execution. Storefront/downstream work remains open.

**Source/data inventory and retention decision:**

| Surface                                                                              | Current role / disposition                                                                                            |
| ------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------- |
| `product_attributes`, `product_attribute_options` and option translations            | Canonical dictionary and localization; retain. An option is not an obsolete independent Product option model.         |
| Product/Variant typed EAV values and option joins                                    | Current value/assignment storage; retain.                                                                             |
| `product_variant_axes`, allowed-value configuration and `combination_identity`       | Current SKU tuple identity/configuration; retain stable Variant UUIDs.                                                |
| Catalog variant prices/inventory fields                                              | Active compatibility/read snapshots; Pricing and Inventory remain authoritative. Migrate consumers before retirement. |
| Product graph/relation snapshots, tombstones, translation/change journals            | Active rebuild/replay and translation consumers; retain until owner/runtime evidence proves otherwise.                |
| Shipping-profile bindings, channel graph relations and inventory reservation records | Active cross-owner links; no cleanup inferred from names.                                                             |
| Browser pending Product attempts and server receipts                                 | Durable retry identity; do not rewrite an unknown request or invalidate its receipt framing.                          |
| Historical migrations and installed tables/rows/FKs                                  | Deployment inventory unavailable; no historical migrations changed and no destructive cleanup authorized.             |

Source tracing is not deployment inventory. No database rows, installed migration history,
external callers, production FKs or deployment configuration were inspected in this environment.
No canonical entity/table was retired in this change.

**Verification evidence:** tests were deliberately **not executed**, at the user's request.
Focused source scenarios were added for policy omission/eligibility, effective precedence,
bounded impact/rollback, the second Product page, sparse tuples, assignment errors, exact browser
replay and old pending scalar attempts. An ignored PostgreSQL test in
`apps/server/tests/product_variant_axis_policy_postgres.rs` uses a disposable database, real
migrations/outbox and separate connections for create versus policy withdrawal. The test is
source only, not proof that its assertions passed. Its reconfiguration continuation also covers
axis/value position swaps, complete tuple swaps, stable EAV/Inventory links, receipt replay and
explicit reassignment after an axis-removal collision. Owner/core/Next and shared GraphQL source
scenarios cover bounded planning, metadata/tuple preservation, closed refusals and exact replay.
Additional unrun combination scenarios cover mixed-radix pages, the exact 4096 bound, local
filters, full membership, stale/click-time refusals, single-row append and absent-versus-zero
prices. No test modules or runtime fixtures were executed. The latest expanded host check still
has 57 diagnostics and zero direct Product/detail/action diagnostics; that is not a green build.
The review's repository i18n parity gate accepts the Product catalogs but fails on existing
Messenger/Workflow plural messages; the i18n contract gate reports a missing Blog migration.
The remediation gate passes diff invariants but cannot complete architecture metadata checks
because Cargo is absent, even with its clippy step skipped. These gates are not reported as green.

Strict TypeScript checking passed for `api/types.ts`, `money.ts`, `schema-policy.ts`,
`variant-draft.ts`, `axis-reconfiguration.ts`, `combinations.ts`, `write-attempt.ts`,
`write-journal.ts`, `variant-create.ts` and transitive `attribute-lifecycle.ts`.
Source-only native TypeScript module linking passed; no test modules were imported. Rust
formatter/parser, JavaScript syntax, Fluent generation/syntax and diff checks are scoped source
checks, not execution evidence. Expanded UI/host typing includes the actual Product detail
route/actions and has no direct Product diagnostics, but is **not passing**: transient tooling
lacks form/richtext/UI dependencies and the graph also reports errors outside Product. Apollo
and the pinned Fluent package were restored to the transient tooling; no full app dependency
install or build was performed. Rust/Cargo and PostgreSQL CLIs remain unavailable. The
remediation gate's diff-invariant phase passed, but its architecture phase cannot invoke
`cargo metadata`; `--skip-cargo` does not bypass that dependency. `npm run verify:adrs` also
fails on pre-existing missing/unsorted registry entries, an unrelated Product image-status
mismatch and missing headings in other ADRs; it reports no unified-axis ADR mismatch.

The standalone-recovery continuation also adds unrun Next request/SDK/action/CAS scenarios,
Rust exact-price/retained-assignment/metadata/native-mapping/old-axes-envelope scenarios, and a
PostgreSQL stored-response scenario after later stock mutation. Current scoped checks parse and
format 27 affected Rust sources without compiling macros; strict core TS includes
`variant-create.ts`. The source reachability guard is synchronized with the selected adapters
and shared durable journal, not the removed in-memory retry chain. No tests were executed and
no database, migration, storefront or audit cursor was advanced.

The dictionary lifecycle continuation's final scoped static checks parsed/idempotently formatted
63 selected Rust sources, formatted 11 TS/TSX/MJS sources, passed strict core TypeScript and the
two read-only Product source-reachability guards, and checked JavaScript syntax without importing
test modules. Four Fluent catalogs parse with 44 paired lifecycle keys; generated types are current.
Expanded Product/UI/host typing still reports 57 diagnostics outside Product and is not green.
No tests, Rust compilation/macro expansion, database or mounted-client checks were executed.

**Remaining work / release blockers:**

1. Compile affected Rust owner/transport/admin crates, run the focused tests and PostgreSQL
   integration test, validate GraphQL/native parity, and exercise both mounted clients. The
   current source must not be represented as validated merely because formatting parsed it.
2. Continue the Taxonomy reparenting integration: in the co-located native composition,
   the Product schema fence uses the same tenant-scoped PostgreSQL advisory lock as Taxonomy
   hierarchy writers, and the SQLite Taxonomy writer reserves the database writer before hierarchy
   reads. Product effective-form inheritance, inherited group-label ancestry, and storefront/admin
   category subtree filters and facets now consume strict Taxonomy owner snapshots on all supported
   database engines; they no longer use Product path or the legacy `parent_id` compatibility column as canonical
   ancestry. Product category-directory reads now derive localized paths from strict Taxonomy
   owner snapshots, and child creation derives its parent path/level from the same transaction-
   bound hierarchy. A valid Taxonomy parent outside the live Product subset remains a visible-root
   boundary with its owner parent ID preserved; missing owner rows, missing hierarchy rows for
   selected Product categories, missing/foreign-scope Taxonomy parent terms, and cycles fail
   closed. Persisted Product `path`/`level` remain compatibility
   storage and are no longer read for navigation or child creation. Execute reparent/read/write
   concurrency scenarios and measure snapshot cost and lock contention.
   - Implemented source-side active-Product impact validation for effective category-schema
     requirement/scope tightening. Schema-attribute bindings, category-attribute bindings and
     category schema-mode changes snapshot effective requirements under the exclusive schema
     fence and revalidate affected active Products in the same transaction before commit. The
     scan is tenant-scoped and paged, reuses precomputed effective forms, and caps diagnostics;
     regression tests cover requirement-signature/tightening decisions. Database integration,
     compilation and execution remain maintainer verification gates.
3. Execute the new existing-axis planner/recovery scenarios and ignored PostgreSQL
   reconfiguration contract (position/tuple swaps, read-only preview, stable IDs/links,
   replay/stale refusal and axis-removal collisions). Measure maximum-bound transaction/lock
   costs and native/GraphQL host body limits. Source implementation is not a runtime sign-off.
4. Execute the new attribute/option lifecycle owner/impact/native/Next and ignored PostgreSQL
   contracts, including receipt replay, missing IDs, exact copy, bounds and reference-write races.
   Its update/archive/restore source implementation is not runtime certification. Stock-safe SKU
   retirement remains unfinished. Bounded sparse browsing/picking also needs mounted execution,
   including retained filters, duplicate membership and unpriced create/retry. Existing standalone
   deletion is not newly certified as stock-safe; no such action is exposed by the newly mounted
   Leptos section.
5. Verify the later [storefront buyer implementation](#buyer-source-implementation-and-handoff-2026-10-30)
   in both mounted clients, including missing versus unavailable combinations,
   authoritative Pricing, links, accessibility and localization.
6. Verify Pricing/Inventory/Channel/Index/Cart/Order/Media/Fulfillment effects with real receipts,
   outbox/projection replay and stable Variant links; no end-to-end cross-owner completion claim.
7. Verify localized axes/SKU recovery controls and browser storage/History/scope/late-response
   paths in both mounted clients, including missing Product GET and every shipped transport
   profile. Axes and standalone SKU now have durable browser recovery in source. Other Leptos
   lifecycle writers remain memory-only and need separate immutable snapshot cutovers; Product
   create and remaining CRUD still delegate to the lifecycle GraphQL gateway. Native standalone
   creation does not certify a general native CRUD cutover. Finish remaining initial/schema
   control localization. Execute the new Next/Rust regressions and the PostgreSQL stored-response
   scenario; never infer successful execution from syntax/source-marker checks.
8. Obtain deployment data/caller/migration inventory before any destructive legacy retirement;
   preserve potentially applied history and document deterministic data treatment.

Maintainer checks (not run here): scoped `cargo check`/`cargo test` for `rustok-product`,
`rustok-product-admin` and affected Commerce/Pricing contracts; the Product Next package test
script; and `cargo test -p rustok-server --test product_variant_axis_policy_postgres -- --ignored`
with `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` pointing to a disposable PostgreSQL admin environment.
The PostgreSQL test creates and drops its own uniquely named database, not the configured
application database. These commands still require the repository's normal feature/dependency
setup; this list is not successful execution evidence.

`rustok-product` owns the catalog, variants, category-bound attribute schemas,
typed attribute values, and product admin/storefront packages. Product UI uses
owner-owned core, transport, and Leptos adapter layers. Native server functions
use `HostRuntimeContext` and a typed event bus; GraphQL remains the parallel
selected path. The product packages contain no package-local framework or
framework-specific outbox adapter dependency.

`ProductCatalogReadPort` / `product.catalog_read` is implemented by
`CatalogService`. Its in-process profile has live PostgreSQL execution evidence.
The Product-owned `ProductCatalogReadRuntime` gives host composition one typed
profile selector for `embedded_native` or `external` execution. The server
preserves a runtime already installed in `HostRuntimeContext` or
`ServerRuntimeContext`, otherwise composes the embedded provider once. AI,
Marketplace Listing, Order storefront native checkout, Commerce HTTP checkout,
and mounted Commerce GraphQL checkout consume the host-selected port rather than
constructing parallel `CatalogService` instances. GraphQL schema data carries the
Product runtime into a resolver-scoped task-local; directly embedded schemas
retain an explicit in-process compatibility fallback. The checkout consumer source cutover is complete
for these entrypoints. Checkout pricing receives the selected runtime, and checkout
planning obtains the catalog read port from it.

`rustok-product-transport` supplies a concrete tonic gRPC client/server adapter
for catalog projections, the storefront variant projection used by Cart, and the two SKU identity operations.
Protobuf owns RPC identity and framing
while JSON preserves Product-owned request/response DTOs and `PortContext`. The
client maps context deadlines to tonic timeouts and restores structured
`PortError` details. The server requires interceptor-provided
`TrustedProductCatalogAuthority`, verifies tenant/operation authority, and
replaces untrusted actor/claims/roles before invoking the owner port. The loopback
conformance harness is intended to cover product projection, variant-first projection,
published list pagination, typed not-found, deadline-required semantics, and
trusted actor replacement.

The transport now has a concrete service-to-service bearer authentication
boundary. `ProductCatalogGrpcBearerToken` validates visible non-whitespace ASCII,
redacts its `Debug` representation, and compares the complete `Authorization`
metadata value in constant-time. Authenticated clients attach both
`authorization` and `x-rustok-tenant-id`; the server interceptor validates the
tenant UUID, installs a server-configured trusted service actor, and authorizes
only Product catalog read operations by default. The separate command service
requires a distinct credential and a provider-configured non-nil service actor UUID.
Authentication failures use one generic
message and never echo the credential. TLS protects the channel while bearer
authentication establishes caller identity; neither substitutes for the other.

The production host now owns explicit Product catalog deployment selection.
`RUSTOK_PRODUCT_DEPLOYMENT` defaults both capabilities to `embedded`.
`RUSTOK_PRODUCT_CATALOG_PROVIDER` and `RUSTOK_PRODUCT_COMMAND_PROVIDER` override
reads and commands respectively. Remote reads require both
`RUSTOK_PRODUCT_CATALOG_GRPC_ENDPOINT` and
`RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN`. Remote commands share the endpoint but
require their own `RUSTOK_PRODUCT_CATALOG_COMMAND_GRPC_BEARER_TOKEN`.
`GrpcProductCatalogReadConnectionConfig` requires HTTPS without
credentials/path/query/fragment, permits plaintext only for an explicitly
enabled loopback host, bounds connect timeout, and applies WebPKI TLS roots. The
server validates authentication before connecting, connects before
`bootstrap_app_runtime`, inserts `ProductCatalogReadRuntime::external(...)` into
`ServerRuntimeContext`, and lets all existing composition surfaces reuse that
same runtime. Both projection and SKU identity reads share that authenticated client.
When selected, commands use a separately authenticated `ProductCatalogCommandRuntime`.
Invalid remote configuration or connection failure aborts startup
and never silently falls back to embedded execution. Invalid authentication
configuration also aborts startup before the network connection is opened.
Remote variables are rejected when both providers are embedded.

The standalone Product catalog service host is source-complete in
`rustok-product-catalog-service`. It composes PostgreSQL, the canonical
`CatalogService`, the transactional publisher from the Events-owned native
`rustok-events-embedded` package (without linking the Events module runtime),
`ProductCatalogGrpcService`, and `ProductCatalogGrpcBearerInterceptor` without
reimplementing Product policy or persistence. The host can also expose the selected
command port through a separate interceptor. The binary does not run migrations or
an outbox relay. The host is TLS-by-default; plaintext
requires both an explicit opt-in and a loopback bind. Database URLs and bearer
credentials are debug-redacted, the trusted caller actor is configured
server-side, SQL logging is disabled, and tonic shutdown is coordinated with
Ctrl-C / `SIGTERM` plus platform telemetry shutdown. Provider schema migration
remains an external deployment precondition. The provider startup command is
`cargo run -p rustok-product --bin rustok-product-catalog-service --features service`; see the
[Product README](../README.md#standalone-catalog-profile) for prerequisites.

The provider schema preflight is source-complete. After the PostgreSQL pool
connects and before `CatalogService`, Events publisher composition, or tonic listener
creation, the host checks `products`, `product_variants`,
`product_attached_localized_values`, and `product_index_refresh_causes`. Events
checks `sys_events` for Outbox and the admitted journal for Iggy. A missing probed table, incompatible probed column, or
insufficient probe read permission aborts startup with a sanitized migration-precondition
error. The host never creates or repairs schema and never enters a partially ready
serving state.

Remote consumer behavior is now source-complete through executable loopback
harnesses. Commerce builds checkout plans with a real external gRPC runtime and
asserts that remote `Unavailable` and `Timeout` errors remain typed, retryable
`read_checkout_product_projection` boundary failures; it never substitutes the
cart line snapshot for current Product authority. AI uses the same real gRPC
adapter and asserts that both failures skip catalog enrichment while preserving
typed degraded metadata. The production handler still requires operator review
and performs no persistence.

On 2026-07-29 the repository maintainer-attested that the nine requested Product
gRPC verifier, service-host, authentication, loopback conformance, Commerce, and
AI commands passed. The exact maintainer-local Git revision was not independently
observed by the implementation agent and raw logs were not retained. The bounded
attestation is stored in
`crates/modules/rustok-product/contracts/evidence/product-catalog-grpc-maintainer-test-attestation.json`.
It closes the requested unit, loopback, and remote-consumer harness commands only;
it does not prove standalone PostgreSQL provider startup or authenticated
separate-process Commerce and AI execution.

The separate-process runtime capture contract is source-complete. The locked
local-loopback runner starts `rustok-product-catalog-service`, waits for schema
preflight and listener readiness, invokes all six catalog and SKU identity RPCs through
the authenticated transport example, starts `rustok-server` with the external
Product profile, and waits for remote-provider and HTTP host readiness before
bounded shutdown. Commands and readiness markers are allowlisted; arbitrary shell
commands and non-loopback plaintext are rejected. Retained output contains source
hashes, toolchain versions, marker sets, output hashes, and byte counts only.
The capture contract guarantees that raw database URLs, bearer credentials, tenant IDs, product IDs, variant IDs, and process logs are not retained.
A successful capture records provider startup, authenticated owner RPCs and consumer
remote-profile initialization. Mounted business requests have separate evidence.

Adapter and production-wiring source are complete. Consumer-behavior,
authentication, provider-host, and schema-preflight source are complete, and the
requested unit, authentication, loopback, Commerce, and AI harnesses are
maintainer-attested as passed. These commands were not independently run by the implementation agent, and raw
logs were not retained.
At the time of the maintainer attestation, Product remained at `boundary_ready`.
The attestation recorded these limits: configured remote-profile execution evidence remain open,
provider-host execution evidence remains open, Schema-preflight execution evidence remains open,
and standalone PostgreSQL schema-preflight runtime evidence remains open.
Product remains `boundary_ready` rather than being promoted prematurely. Product remains `boundary_ready` pending the combined deployment capture. The local
execution results below cover Commerce checkout and the AI attributes task. The
sanitized packet for the configured separate-process profile still needs to be retained.

The composed `rustok-ai` consumer has existing unavailable/deadline degraded-path
evidence. Commerce checkout treats Product as a hard dependency and must not
claim a cart-snapshot fallback that does not exist. The port resolves
variant-first consumer input to the owning product projection, so consumers do
not query product or variant entities. The compiled commerce checkout
channel-inventory regression executes the in-process product projection provider
before inventory preflight; it is bounded consumer evidence only and does not
close the external transport gate.

Product runtime contract, commerce transport, and module metadata remain synchronized.
The category-bound admin transport keeps native server functions as the
internal path and parallel GraphQL operations for the public/headless path.
The DB-level tenant consistency audit, `VARCHAR(32)` locale storage, catalog
search-option discovery, detached-value marker contract, and
no-compile schema guardrail are source-locked. The complete storefront/admin catalog-controls
contract carries snake_case `search`, `category_id`, `sort_by`,
`sort_direction`, and `attribute_filters` through typed UI state, native and
GraphQL adapters, Product-owned request models, and shared server-side
execution. Storefront and admin accept at most eight semicolon-separated
`code=value` attribute predicates. Product resolves each code against an active,
product-scoped, filterable definition and executes exact typed EAV equality for
localized/plain text, integer, decimal, boolean, date, datetime, select, and
multiselect storage while excluding detached values. JSON attributes are
explicitly rejected because this contract does not claim unindexed JSON
comparison semantics. The storefront facet panel renders the owner-counted buckets of the requested attribute codes:
each bucket links to the same catalog page with one `code=value` selection flipped, so selections
live in the URL, and facets whose domain is unbounded keep the free-form filter input. The facet
contract itself is shared (`rustok-grid`), while counting stays Product-owned.
Recheck on 2026-07-29.

Product write GraphQL derives tenant and actor exclusively from authenticated
contexts. Product-owned `map_product_public_error` is shared by GraphQL and
native admin/storefront transports; it keeps internal errors in structured logs
and exposes only a safe message, stable code, retryability, and correlation id.
Entity writes that publish product domain events use
`ProductWriteTransaction` to keep the outbox write and database commit in one transaction.
Admin and storefront product roots reject an explicit tenant that differs from the
host-provided `TenantContext` before accessing storage.

Product migrations enforce PostgreSQL-only execution, tenant-scoped
translation/SKU/tag identity, canonical primary categories, typed EAV option
relations, bounded JSON inputs, normalized/indexed channel visibility, and a
target schema without unused compatibility columns. The owner-local migration
fixture also verifies non-null Media-owned image identifiers and exact decimal
variant weights through `up/down/up`.
The isolated `product_postgres_migrations_support_up_down_up` fixture verifies
the complete Product migration lifecycle against PostgreSQL with owner
prerequisites and schema/constraint/index assertions.
The isolated `product_postgres_constraints_reject_invalid_and_racing_writes`
fixture proves concurrent tenant-scoped handle and SKU uniqueness as well as
database rejection of cross-tenant tags, corrupt typed EAV rows, legacy
primary-category assignments, duplicate root slugs, parent cycles, and closure
drift. Deferred database triggers validate the exact tree/closure projection at
transaction commit.
The pre-integrity `product_tenant_integrity_migration_rejects_dirty_data_and_maps_inventory`
fixture proves dirty handle, SKU, and root-slug data blocks migration and verifies
the legacy inventory-field backfill and physical column removal after cleanup.
The owner-local tenant-storage fixture rejects mixed-tenant product
translations, category parents, schema/category/attribute relations, EAV
values, and product-category joins, and verifies owner-derived translation
isolation for category, attribute, and schema copy.

`product_catalog_read_port_executes_against_postgres` exercises product,
variant-first, and published-list operations with live price/inventory
enrichment, tenant isolation, locale fallback, channel filtering, count, and
pagination. The gRPC loopback harness mirrors the same public owner operations
without taking ownership of Product persistence.
`storefront_queries_use_indexes_at_representative_scales` seeds ten tenants at
10k, 100k, and 1M total products and captures live
`EXPLAIN (ANALYZE, BUFFERS)` plans for storefront page and count SQL. The
specialized published/global-visibility index is used at all three page scales;
the count path uses it at 100k and 1M.

`CatalogService` is separated by responsibility across
`services/catalog/commands.rs`, `admin_queries.rs`, `attribute_filters.rs`,
`queries.rs`, `projection.rs`, and `tags.rs` while the public service contract
remains unchanged. Inventory state uses the owner-owned native
`rustok_inventory::BootstrapService` inside product's transaction for variant
initialization, cleanup, and available-quantity reads; this is a
documented bootstrap exception because no GraphQL/REST bootstrap contract exists
yet. Public inventory availability/reservation contracts remain inventory-owned;
the exception must be replaced if a public bootstrap transport is introduced.
Initial price creation, projection reads, and cleanup use the transaction-aware
`rustok_pricing_persistence::BootstrapService`, keeping pricing ORM ownership
outside Product without creating a `rustok-pricing -> rustok-product ->
rustok-pricing` dependency cycle.
`ProductCatalogSchemaService` is separated across `attributes.rs`,
`schemas.rs`, `categories.rs`, `values.rs`, `effective_forms.rs`, and
`virtual_categories.rs`; the parent retains shared records and validation.

## FFA/FBA status

- FFA status: `in_progress` — both owner UI surfaces exist and must preserve
  the core/transport/UI split and native/GraphQL parity. The mounted Leptos
  admin catalog now carries `page`/`per_page` through the selected native
  SSR/hydrate and GraphQL CSR transports; owner metadata drives server
  pagination and out-of-range deep links are normalized/retried. Quick search
  and table-column filters remain page-local. This source change is uncompiled
  and unexecuted; FFA remains in progress.
- FBA status: `boundary_ready` — the owner port, in-process profile, host runtime,
  declared consumer source cutovers, external gRPC adapter, validated connection
  policy, production client wiring, service-to-service authentication, standalone
  provider host, startup schema preflight, Commerce/AI remote behavior harnesses,
  and the separate-process runtime capture contract are source-complete. The
  requested unit, authentication, loopback, Commerce, and AI harnesses are
  maintainer-attested as passed without retained raw logs. Runtime capture
  execution and authenticated Commerce/AI business-request evidence remain open.
  This label covers the catalog-read track, not whole-module remote interchangeability;
  current-revision compilation and the capability gaps below remain open.
- Structural shape: `core_transport_ui`
- Evidence: `crates/modules/rustok-product/contracts/product-fba-registry.json`,
  `crates/modules/rustok-product/contracts/evidence/product-runtime-contract-smoke.json`,
  `crates/modules/rustok-product/contracts/evidence/product-runtime-fallback-smoke.json`,
  `crates/modules/rustok-product/contracts/evidence/product-catalog-grpc-maintainer-test-attestation.json`,
  `crates/modules/rustok-product/contracts/evidence/product-catalog-separate-process-runtime-contract.json`,
  `crates/modules/rustok-product-transport/tests/port_conformance.rs`,
  `crates/modules/rustok-product-transport/examples/product_catalog_runtime_probe.rs`,
  `crates/modules/rustok-product-catalog-service/src/main.rs`,
  `crates/modules/rustok-commerce/tests/product_remote_consumer_behavior.rs`,
  `crates/modules/rustok-ai/src/direct_product_attributes.rs`,
  `scripts/evidence/capture-product-catalog-separate-process-runtime.mjs`,
  `scripts/verify/verify-product-runtime-fallback-smoke.mjs`,
  `scripts/verify/verify-product-catalog-read-runtime-composition.mjs`,
  `scripts/verify/verify-product-native-checkout-catalog-runtime.mjs`,
  `scripts/verify/verify-product-http-checkout-catalog-runtime.mjs`,
  `scripts/verify/verify-product-graphql-checkout-catalog-runtime.mjs`,
  `scripts/verify/verify-product-catalog-grpc-transport.mjs`,
  `scripts/verify/verify-product-catalog-grpc-deployment.mjs`,
  `scripts/verify/verify-product-catalog-grpc-authentication.mjs`,
  `scripts/verify/verify-product-catalog-grpc-service-host.mjs`,
  `scripts/verify/verify-product-catalog-grpc-maintainer-test-attestation.mjs`,
  `scripts/verify/verify-product-catalog-separate-process-runtime-contract.mjs`,
  `scripts/verify/verify-product-remote-consumer-behavior.mjs`,
  `scripts/verify/verify-product-admin-boundary.mjs`,
  `scripts/verify/product-admin-catalog-route-state.test.mjs`,
  `scripts/verify/verify-product-admin-category-sort.mjs`,
  `scripts/verify/verify-product-storefront-boundary.mjs`,
  `scripts/verify/verify-product-storefront-category-sort.mjs`,
  `scripts/verify/verify-product-catalog-attribute-filters.mjs`,
  `scripts/verify/verify-product-catalog-controls-plan-sync.mjs`, and
  `scripts/verify/verify-ai-product-fba.mjs` for the AI consumer contract.

## FBA deployment scope review (2026-11-06)

This inventory tracks the current `boundary_ready` profile. The SKU identity
extension reuses the existing Product owner, provider host and authenticated connection.
The July 29 attestation is retained for its original projection and consumer harnesses.

| Boundary | Source truth and limitation |
|---|---|
| Provider selection | `apps/server/src/services/product_catalog_deployment.rs` installs the selected external read and/or command runtime before ordinary bootstrap. Invalid configuration or connection aborts startup. |
| Wire operations | `ReadProductProjection`, `ReadVariantProductProjection` and `ListPublishedProducts` cover base catalog projections. `ReadStorefrontVariantProductProjection` applies Product visibility rules when Cart resolves a SKU. `ReadVariantIdentities` and `ListProductVariantIdentities` cover `ProductVariantIdentityReadPort`. |
| Additional reads | Filtered lists, facets, storefront detail, the Commerce REST and GraphQL storefront lists, and Flex attached values have RPCs. Attached values require a dedicated grant. Schema and Index tag hydration handles remain absent from the default external runtime. |
| Mounted consumers | Pricing reads SKU identity from the selected Product provider. Commerce storefront REST list/detail and legacy GraphQL list use the selected Product port. Local Commerce HTTP checkout passed in both profiles. Some Product admin paths still access local catalog services or entities. AI attributes and `product_copy` use the host-selected read port. `product_copy` also requires the selected command port. |
| Commands | The opt-in gRPC service exposes 15 command-port operations including preview. The consumer must authorize delegation. Writes are attributed to a configured service UUID. The standalone owner lacks embedded Pricing, Shipping Profile and Media bindings. |
| Transactions | Product, Pricing and Inventory lifecycle/bootstrap operations share a local SQL transaction. Their transaction-participant interfaces cannot cross RPC. |
| Packaging | Published contracts and optional gRPC adapters are in `rustok-product-ports`. The owner package provides embedded and standalone composition. |

Product's packaging now implements the [canonical FBA layout](../../../../docs/backend/module-backend-implementation.md#remote-fba-module-layout):
- Published contracts, DTOs, protobuf definitions, and tonic gRPC adapters live in `rustok-product-ports` (`ports/`).
- The domain implementation, entities, migrations, and standalone service binary live in `rustok-product` (`src/bin/service.rs` behind feature `service`).
- Former separate crates `rustok-product-transport` and `rustok-product-catalog-service` are retired and consolidated into `rustok-product`.
- Product consumes the Flex contract from `flex-ports` and uses shared
  `rustok-core::field_schema` routines to decode schema and validate its own
  attached values. Product appends events and persists owner-operation receipts
  through `rustok-outbox-storage`. Strict FBA lint passes. Resolve the historical
  cross-owner migrations and remaining provider bypasses before claiming
  independently provisioned Product storage.

The modular host now binds the Commerce REST list port to the same gRPC
connection as the other Product catalog reads. The existing GraphQL
`storefrontProducts` port also delegates to the standalone owner. Both lists
retain their own page limits and projection rules. The standalone Product
process can select the Taxonomy gRPC binding to serve pages with tagged products.
Both RPCs report the existing typed unavailable error when the selected page
requires tag names and Taxonomy is unavailable. The [mounted Commerce fixture](#mounted-commerce-storefront-lists-2026-11-25)
verified those responses through both HTTP routes.

Product now reads term names through Taxonomy's published
`TaxonomyTermNamesReadPort`. The embedded provider uses Taxonomy's existing
tenant-scoped locale resolution. Product uses it for list, detail and Index tag
projections, with bounded requests and no fallback after a bound provider fails.
Product write responses still resolve names on the same native transaction as
the uncommitted tag links and terms. Distribution assembles this native provider
from Product's transaction contract and Taxonomy owner methods.
[Native Taxonomy composition](../../../../DECISIONS/2026-11-25-taxonomy-native-composition.md)

The PostgreSQL 16 `flex_schema_projection` fixture ran both lists against the
standalone binary and the embedded Product owner. It verified tenant and channel
filtering before pagination, locale fallback, and the distinct shipping profile
projections. It also exercised a denied read credential, a missing deadline,
and the REST page-size limit. With `RUSTOK_TAXONOMY_TEST_SERVICE_BIN` set, both
Product list RPCs resolved the tag through the Taxonomy process on a separate
PostgreSQL database. Both returned retryable `Unavailable` with the provider
absent and after its shutdown. The fixture calls the Product ports directly.

Historically, Flex GraphQL read and wrote Product attached fields through the
selected embedded or authenticated gRPC ports. The read credential grants
`ReadAttachedValues`. The write credential grants `UpdateAttachedValues` and
`DeleteAttachedValues`. Both profiles commit the exact command result with the
field values, revision and Product event in one transaction. GraphQL requires a
stable caller key for remote writes and exposes the owner code and retryability
on errors. Embedded GraphQL callers without a supplied key receive a fresh key.
Local verification exercised the dedicated grants over loopback gRPC. Tests
against the standalone Product process and disposable PostgreSQL verified a
localized read, the original update snapshot after a subsequent edit, conflict
on a changed payload, and delete replay after fields were restored. Replays did
not add Product revisions, outbox events or Index refresh records.
Attached update/delete now require transaction-bound Modules admission. The
embedded host supplies it; additionally, attached update forwards its exact
authoring locale to that callback, which checks the selected Tenant language
projection after the parent and Modules fences and before any owner row
effect. All-locales delete passes no authoring locale. Exact historical
receipt replay retains its existing semantics. The standalone daemon
returns unavailable even with a projected Flex schema because it cannot hold
the lifecycle fences. See [selected attached authoring locale](../../flex/docs/implementation-plan.md#selected-attached-authoring-locale-2027-01-01). Prior
remote write evidence is historical; remote owner admission and separate-process
GraphQL parity remain open.
The [storage cutover](../README.md#attached-value-storage-cutover) moves localized
Product values to `product_attached_localized_values`. Create, update, reads and
donor deletion all use the owner storage. Flex owns the field schema and policy
contracts. The modular host binds `FlexAttachedSchemaReadPort` to Product and
variant catalog projections. The Flex provider reads active definitions through
the existing registry, with tenant and donor scope on the response. A selected
provider failure propagates to the caller. Flex GraphQL uses the attached policy
port for classification and AI-export admission with explicit/default provenance.

The default shared profile uses `product_field_definitions` for transaction-bound
workflows. The optional projected profile loads complete Flex snapshots from the
Product database for catalog reads, commands and attached values. Create and
metadata updates capture the definitions once inside the write transaction.
Preparation and the committed response use that snapshot. A replay returns the
stored response even when the definitions have changed. Later reads use the
current definitions.

The embedded Flex versioned read provider uses a per-tenant revision installed
on the legacy definition store. `ProductFlexSchemaProjection::refresh` accepts
that provider over the portable read contract and writes only to Product's own
database. Product accepts newer versions atomically, recognizes exact replays and
rejects equal revisions with conflicting content. The standalone Flex service
publishes that read over authenticated gRPC. The standalone Product profile can
seed and periodically refresh explicitly configured tenants through the client.
The refresh runs outside catalog request transactions. The historical Product
migration preserves the shared Flex cache generation trigger without importing
the Flex runtime. Product's existing migrations reference Tenant and Taxonomy tables.
Replace cross-owner deletion and synchronization behavior before provisioning a
Product-only schema, and keep the existing installation upgrade path verifiable.
- The `flex_schema_projection` fixture passed on SQLite and disposable PostgreSQL
  with separate source and target databases. It checks the historical Product cache
  trigger on commit and rollback. SQLite also checks that deletes stop bumping the
  cache after trigger removal. The PostgreSQL fixture starts the standalone Product
  binary and verifies Flex schema refresh over gRPC. The current unrun fixture
  rejects remote attached update and delete without admission (including after a
  restart) and uses explicit test admission for embedded writes and receipt replay.
  The filtered
  catalog gRPC read returns the two published products for the requested tenant and
  channel, and returns an empty page for a query with no matches.
  Starting the Product binary with Index refresh publishing enabled drains the
  existing ledger backlog without a manual publish call. A concurrent PostgreSQL
  test verifies that one tenant cannot allocate a later sequence before its earlier
  insert commits and that a different tenant can write concurrently. The Outbox
  relay dispatches each typed Index request to a recording transport with the
  original Product event as its cause.
- Historical Taxonomy foreign keys and Flex cache-generation migration dependencies remain part of the platform upgrade path.
- Historical evidence files retain their original recorded paths and commands.

The bounded remote read profile is compatible with local commands. A shared database
supports process extraction with coordinated schema. For independent storage, first
route the remaining mounted consumers through Product ports. Decide whether to keep
Product, Pricing and Inventory transaction participants co-deployed or replace their
shared transaction with an explicit cross-owner workflow. Wire the outgoing providers
and outbox relay, then verify persisted writes, duplicate requests, provider restart and
lost responses against PostgreSQL. Selecting gRPC does not replicate Product data.

### Acceptance gates for the FBA service reference

- Strict FBA lint passes with the shared local storage library. Provision a clean
  Product database with the supported migrations and verify the upgrade from the
  existing shared database separately.
- Run the same scoped Product scenario from a real consumer in both embedded and
  gRPC profiles. The PostgreSQL fixture covers schema refresh, attached-value writes,
  restart replay, automatic publishing to the Product database and dispatch to a
  recording transport. A separate Outbox fixture exercises committed Product event
  envelopes from PostgreSQL through the standalone relay and a real Iggy broker.
  The ProductVariant [Distribution fixture](../../rustok-distribution/README.md#productvariant-replay-verification)
  passed on 2026-11-17 with a standalone Product process and two PostgreSQL databases.
  It persists variant creation, update, and deletion through the selected Index
  refresh handler with gRPC source reads. The fixture invokes the handler directly.
  The [Channel identity port](../../rustok-channel/ports/README.md) now supplies
  the generation and resolved IDs in one snapshot over gRPC. Product atomically
  commits membership, graph projection and a witness for the exact Product
  revision. The [standalone convergence worker](../README.md#standalone-channel-convergence)
  discovers work for configured tenants over gRPC and shares the embedded
  profile's executor and durable cursors. Localized replay also uses the Product
  port in both profiles. The standalone reader checks Channel after loading
  the Product graph snapshot. The separate-process PostgreSQL fixture passed
  with localized pagination, a denied catalog credential, a retryable stale
  witness, a live read after convergence, and a retained deletion while Channel
  was down. The localized replay response now supplies both the exact Product
  revision and the graph projection epoch from a single snapshot. Index checks
  refresh events against the Product revision and orders persisted mutations by
  the graph epoch. The separate Product and Channel processes verified both
  counters over gRPC, including Channel-only changes and retained deletion.
  The Index worker tests verified rejection of a behind owner revision with
  a newer graph epoch and successful persistence with the inverse ordering.
  The [server integration fixture](../../rustok-index/docs/m5-product-refresh-postgres-iggy-redelivery-evidence.md)
  passed against PostgreSQL 16 and Iggy 0.9.0, covering failed acknowledgement,
  redelivery, owner catch-up and a single applied inbox record per source mutation.
  The [standalone Product through the HTTP host fixture](../../rustok-index/docs/m5-product-refresh-postgres-iggy-redelivery-evidence.md#standalone-product-through-the-http-host)
  passed on 2026-11-17 with three PostgreSQL databases and Iggy 0.9.0. An authenticated
  Product command changed a localized title, its refresh went through the standalone relay,
  and the Axum consumer read the projection over gRPC, stored the canonical mutation in Index,
  and acknowledged the broker. The host database had no local row for the product.
  The separate Product/Channel PostgreSQL fixture passed again on 2026-11-22 with
  eleven localized entries containing 512 KiB descriptions. The gRPC adapter returned
  bounded pages, including continuation between two locales of one Product, and the
  scan returned every key once. Transport tests also passed for JSON escaping, empty
  terminal pages, owner continuations and a nonretryable oversized-entry refusal.
  Exact-key replay responses retain their unary size constraint. Remote absence and
  storefront admission remain open.
  Verify tenant and permissions checks, deadlines and trace propagation. Include
  Flex schema gRPC in the trace check: it currently forwards correlation and
  deadline but does not carry `traceparent`. Verify that the same gRPC client
  can address the Product adapter mounted in the modular host or the standalone
  owner process.
- Define allowed Flex projection age and the behavior of reads and writes when
  the schema is missing, stale, or the upstream is unavailable. A valid cached
  revision currently has no age limit. Test recovery after Flex becomes available
  and replay of an admitted Product write after a lost response without a second
  revision or event.
- Keep operations requiring a shared cross-owner transaction in the documented
  co-deployed profile until their replacement has passed recovery and consistency
  tests. Record what each verified profile supports before using Product as the
  runnable reference in scaffolding.

### Current revision and evidence limits

On 2026-12-02, the local standalone regression ran Product and Channel processes
against separate PostgreSQL 18 databases on base `a084c6203f`. The test verified
checkpoint recovery after a Product restart, a temporary Channel outage, and
multi-page localized replay under the gRPC message size limit. The read credential
was refused for the replay operation. This verifies that deployment slice. The
mounted storefront and cross-owner write paths have separate verification gates.

Set `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` to a disposable PostgreSQL admin connection.
Set `RUSTOK_PRODUCT_CHANNEL_TEST_CHANNEL_BINARY` to the built Channel executable.

```bash
cargo build --locked --offline -p rustok-channel --features service --bin rustok-channel-service
cargo test --locked --offline -p rustok-product --features service \
  --test channel_convergence_service_postgres -- --ignored --nocapture
```

The conformance fixture now supplies the required `ProductResponse.brands` field.
On 2026-11-07, the Product SKU identity implementation in `308e8e7207` passed 29 local
tests after the transport and host API documentation sections were restored:

```bash
cargo test --locked --offline -p rustok-product-transport -p rustok-product-catalog-service
```

The loopback harness exercises both SKU identity operations through the selected runtime
with bearer authentication and typed errors. Unit tests cover distinct operation grants
and nonretryable errors for an unsupported RPC. These tests use a test owner for loopback
and cover host configuration separately. The older maintainer attestation does not cover
the identity RPCs.

On 2026-11-07, the standalone provider from the same runtime revision passed a
separate local smoke check with PostgreSQL 16. The test applied platform migrations
to an isolated database and seeded an active Product and one SKU. The provider
passed schema preflight and the updated authenticated probe verified all five
RPCs, including the exact tenant, Product and variant identifiers in both SKU
reads. A probe with a different bearer token was rejected.

The storefront SKU projection added in `89427e6055` passed the same 29-test
transport and provider suite. Against the migrated PostgreSQL 16 fixture, the
standalone provider passed all six RPCs. The updated probe resolved the
published SKU and confirmed that the same storefront operation hides a draft
SKU. A request with the wrong bearer token was rejected.

### Mounted Commerce HTTP checkout (2026-11-07)

The API host was built with `cargo build --locked --offline -p rustok-server
--bin rustok-server --no-default-features --features mod-commerce`. It ran with
`RUSTOK_RUNTIME_HOST_MODE=api`, a module manifest matching the build, and one
isolated PostgreSQL 16 database. In the gRPC profile the HTTP host and Product
provider were separate loopback processes sharing that database. The same HTTP
scenario ran with the embedded Product profile and the manual payment provider.

- `POST /store/carts` created a guest cart and issued its access token.
- `POST /store/carts/{id}/line-items` refused the draft SKU with HTTP 404
  and added two units of the published SKU for USD 50.
- `POST /store/carts/{id}/complete` applied a price change from USD 25 to
  USD 31 per unit. The order was paid and payment captured for USD 62. Reusing
  the idempotency key returned the same order, payment and amount in both profiles.
- With Product stopped in the gRPC profile, a new checkout returned HTTP 503.
  The PostgreSQL order count was unchanged.

The first HTTP run exposed a PostgreSQL parameter binding error when Cart loaded
the tenant locale. Commit `8077c68a71` selects the correct parameter syntax for
PostgreSQL, and the successful runs used that fix. This evidence covers the
Commerce HTTP path for a digital SKU on shared storage.

### Mounted Commerce storefront lists (2026-11-25)

The `mod-commerce` [HTTP fixture](../../../../apps/server/tests/product_remote_storefront_http.rs)
mounted the production REST router, GraphQL schema, provider selection and
HTTP middleware on loopback. Its platform state was in a fresh SQLite database.
The Product and Taxonomy service binaries ran separately with distinct
PostgreSQL 16 databases. The returned catalog item existed only in Product.

- `GET /store/products` and GraphQL `storefrontProducts` returned the same
  fixture Product and its Taxonomy tag for `de` on page 2, with two total matches.
- With Taxonomy stopped and Product still running, REST returned HTTP `503`
  with `commerce_store_product_unavailable`. GraphQL returned HTTP `200` with
  `PRODUCT_TEMPORARILY_UNAVAILABLE` and a null `storefrontProducts` field.
  Both errors had `retryable: true`.
- The Product port tests cover both Tonic deadline statuses. Structured Product
  errors continue to take precedence over the transport status mapping.

Use the [host fixture instructions](../../../../apps/server/README.md#mounted-product-storefront-evidence)
to reproduce this scenario. Full `rustok-server` startup with a separate
PostgreSQL consumer database remains part of the combined deployment capture.
The full `mod-commerce,mod-ai` executable connected to the selected Product
provider on separate PostgreSQL 16 databases during the first-start regression.
Product passed schema preflight and the six authenticated read probes. The
consumer rejected a bootstrap manifest missing the baseline Social Graph entry
and left `platform_state` empty. Distribution explicitly selects the Social
Graph Index integration required by the owner manifest for the retry.

### Mounted storefront browser parity (2026-12-02)

The scoped test on `0e264123f4` with the storefront fixes ran the standalone
Product and Taxonomy binaries on separate PostgreSQL 18 databases. The mounted
Commerce gateway used a clean SQLite platform store and the compiled registry's
manifest selection. Chromium checked the Leptos SSR and Next.js catalogs against
the same gateway. Both displayed the remote Product, submitted search through
their own controls and displayed the empty state for a query with no matches.
The same run confirmed localized Commerce REST and GraphQL results and retryable
errors after Taxonomy stopped. The fixture also confirmed the Flex write, restart
replay and Product Outbox delivery to the recording transport.

The read profile leaves schema-backed features and Product detail subject to their
own provider availability. Failure in those reads leaves the published rows visible.
The [standalone Index chain](../../rustok-index/docs/m5-product-refresh-postgres-iggy-redelivery-evidence.md#standalone-product-through-the-http-host)
also passed on PostgreSQL 18.6 and Iggy 0.10.0. A localized Product gRPC update
reached the separately stored host Index through the standalone Outbox relay.
The run confirmed the exact inbox identity, owner revision, persisted title and
broker acknowledgement. The combined production deployment remains a separate gate.

### Mounted AI product attributes (2026-11-10)

The `mod-commerce,mod-ai` API host and standalone Product service were built from
`8aedf54fda` and ran as separate loopback processes. They used separate migrated
databases in an isolated PostgreSQL 16 cluster. The published test Product existed
only in the provider database. Inference used a deterministic local model fixture.

- An authenticated `runAiTaskJob` request to `/api/graphql` returned suggestions
  with `product_context.source=owner_port`. The model request contained the
  remote Product projection and the title submitted by the operator.
- A missing Product produced `not_found` with `retryable=false`. Stopping the
  provider produced `unavailable` with `retryable=true`. Both requests generated
  suggestions from the submitted prompt with catalog enrichment skipped.
- All three responses required operator review and reported `persistence=none`.
  The owner Product, translation, SKU, and attribute value rows matched their
  initial state. The consumer database still contained zero Product rows.

This is local execution evidence for the AI business request. The combined
deployment capture remains open.

### Standalone storefront SKU diagnostic (2026-12-19)

The Product service and independent gRPC probe built on `a7c5e3eece`.
The same running service passed schema preflight on disposable PostgreSQL
and all six probe reads for an active control Product without Product-level
attribute values. An active Product in the same fixture with a primary
category and one Product value passed the two ordinary projections, then
returned `product.dependency_unavailable` at the storefront SKU projection.

Storefront attribute visibility resolves the effective category form via
`ProductTaxonomyPort::load_scoped_categories`. The standalone host binds the
separate Taxonomy term-name and category-parent read ports, but does not bind
the embedded scoped-category capability used by this form resolver. The
read fails closed instead of returning attributes without their category
visibility rules.

**Follow-up (2026-12-19, local changes on `3fc25e59bb`).** The storefront
detail now uses the selected published Taxonomy category-parent port with
the same Product effective-form and attribute projection as the embedded
reader. PostgreSQL verified equal serialized attributes when reading by
ID or handle, including a category-level hidden Color, a visible attribute,
and refusal of incomplete hierarchy data without falling back locally.
With Product and Taxonomy running separately against two test databases,
the categorized Product passed all six authenticated gRPC probe reads.
Stopping Taxonomy reproduced the expected storefront SKU dependency
refusal. This is local read-path evidence, not the retained deployment
packet or a claim about write parity, pricing/stock or network latency.

### Buyer price and stock across Product profiles (2026-12-19)

On the same disposable PostgreSQL fixture, the canonical Pricing resolver
returned USD 19 both with embedded Product identities and with identities
from a separate authenticated Product process. The storefront Product
detail did not match: embedded reported 5 available units, in stock, and
one base price; standalone reported 0, out of stock, and no base price.
That zero is absence of the selected Inventory capability, not a proven
empty location. This was an owner-port/runtime comparison, not a mounted
checkout or an independently deployed Pricing or Inventory verification.

Close stock parity through an owner-scoped, bounded Inventory batch read for
the storefront's admitted tenant, channel, and SKUs. Keep a confirmed zero
distinct from a missing provider or incomplete reply. Do not query another
owner's tables, add per-SKU RPC fanout, or change reservation/write behavior
to make this read pass. Recheck the purchaser-facing step in both modes.

The Inventory batch owner was then checked with a real separate Product
identity provider and an isolated PostgreSQL Inventory database that did
not contain either Product table. It returned 5 for the admitted SKU and
refused an unknown SKU. Focused Inventory tests verified channel-specific
quantities and a confirmed zero separately from incomplete scope.

The buyer detail composition now selects this stock capability for an
external Product at the host. Native Leptos, the storefront GraphQL detail
used by Next, and Commerce REST detail use the same composed read.
Owner DTO reads, the price quote, checkout, and reservation writes keep
their existing paths. A missing stock capability fails the buyer detail
rather than inventing zero.

A local mounted HTTP run from `d122cbaf6b` used separate PostgreSQL databases
for the standalone Product gRPC owner and the host with embedded Inventory.
In channel `beta`, the GraphQL detail used by Next, native Leptos server
function, and Commerce REST each returned 5 for both SKUs. Setting one
SKU to a confirmed zero yielded 0/out of stock for that SKU and left the
other at 5. Removing the first Inventory item made all three routes fail
without returning partial stock or inventing a zero. The host fixture
retained local Product identity rows for the existing Inventory foreign key;
the separate Inventory owner-port test above is the evidence for reads
without Product tables. This is HTTP route evidence, not a browser run,
standalone Inventory deployment, or the retained release packet.

### Local embedded / separate Product load comparison (2026-12-19)

The mounted GraphQL load drill reused the same `d122cbaf6b` debug host
binary and the same two-SKU PostgreSQL data in both modes. The separate
Product served a cloned database over loopback gRPC; Pricing and Inventory
remained embedded in the consumer. Order: embedded, separate, separate,
embedded. For each of the four runs, each scenario/concurrency combination
used 64 timed journeys after warm-up over persistent HTTP connections.
Every response was checked: both SKU stocks were 5 and the quantity-two
quote was USD 19 per unit for the selected SKU. All 1,024 measured journeys
passed (1,536 GraphQL requests). Values below are ranges across the two
runs per mode:

| Journey | Concurrent clients | Embedded p95 (ms) | Separate p95 (ms) | Embedded journeys/s | Separate journeys/s |
| --- | ---: | ---: | ---: | ---: | ---: |
| Product detail | 1 | 29–40 | ≈169 | 31–42 | 7.1–7.3 |
| Product detail | 8 | 85–124 | 174–178 | 80–115 | 53–58 |
| Detail followed by effective quote | 1 | 57–175 | 254–288 | 12–20 | 3.9–4.3 |
| Detail followed by effective quote | 8 | 96–121 | 265–303 | 73–89 | 34–36 |

These are local debug results for a warmed Product, not a production
capacity estimate or a measurement of cross-host network latency. The
separate detail reaches Product for the projection and again for the
Inventory SKU identity proof. Profile those owner/RPC stages before
ascribing the observed gap to any one component.

Both profiles accepted two units in a guest cart at USD 19 each (USD 38),
rejected changing the same line to six when five were available, and kept
the original line after refusal. With a local zero-cost shipping option,
checkout completed in both profiles. Repeating the operation with the same
idempotency key returned the same order. Inventory still had five units on
hand and exactly two reserved in each isolated consumer database. No live
payment was exercised. A separate negative control without a chosen shipping
option failed before reservation; the owner validation was surfaced as a
generic HTTP 500 in both profiles, which remains an error-mapping issue.

#### Pre-bound gRPC listener: TCP_NODELAY experiment

Both Product service binaries used the same source baseline and debug
profile; the only change was passing the pre-bound listener through
`TcpIncoming::from(listener).with_nodelay(Some(true))`. The generic tonic
incoming path does not apply the default from its address-binding path.
The startup bind, TLS policy, authentication, deadlines, Inventory identity
proof and consumer binary were unchanged. The same loopback/PostgreSQL
fixture ran in order baseline, candidate, candidate, baseline. No Redis or
Query Graph participated in these two operations; no response caching was
added. All 1,024 timed journeys passed the stock and effective-quote checks.

| Journey | Concurrent clients | Baseline p50 / p95 (ms) | TCP_NODELAY p50 / p95 (ms) |
| --- | ---: | ---: | ---: |
| Product detail | 1 | 123–129 / 132–165 | 38–40 / 57–58 |
| Product detail | 8 | 83–92 / 123–126 | 73–75 / 87–91 |
| Detail followed by effective quote | 1 | 230 / 250–251 | 62–65 / 91–92 |
| Detail followed by effective quote | 8 | 118–145 / 210–223 | 113–124 / 176–185 |

These are ranges over the two runs per version, not cross-host TLS or
production capacity evidence. At eight clients, quote-journey throughput
rose from 48–57 to 61–62 journeys/s. The quote-journey median ranges at eight
clients overlap, so the repeatable gain here is in p95 and throughput.

Follow-up direct gRPC probes against the standalone Pricing and Taxonomy
hosts tested the same socket adjustment separately. Each used the same
database and request per service, preserving the selected Product fixture
for Pricing. Both a 64-call matrix and a longer 512-call matrix ran in
alternating baseline/candidate order at one and eight clients. All 9,216
timed calls returned the expected USD 19 card price or the expected term
name; invalid credentials were also rejected in every run.

The longer run did not reproduce a stable win at eight clients:
Taxonomy p95 was 4.33–6.50 ms before and 4.60–8.05 ms after, and Pricing
p95 was 11.50–13.26 ms before and 11.34–12.06 ms after, with overlapping
ranges and the shorter run varying in direction. The one-client longer
runs did not improve p95 for either service. The experimental Pricing and
Taxonomy socket changes were discarded; the measured Product change stays.
These were direct loopback RPC measurements, not end-to-end catalog
latency. Next isolate Product projection, SKU identity, and Inventory SQL
time on the same storefront request before changing their sequencing.

#### Mounted storefront detail stage profile

The local debug host at `966a2cfae3` plus opt-in instrumentation used the
optimized Product gRPC listener and a disposable two-SKU fixture. Four
128-request GraphQL runs checked both stock quantities on every response.
With profiling enabled, each timed request was matched to exactly four
sequential phase events via the existing HTTP trace span. Times are ms.

| Stage | 1 client p50 / p95 | 8 clients p50 / p95 |
| --- | ---: | ---: |
| Product projection through gRPC | 3.95 / 9.79 | 16.30 / 23.43 |
| Inventory module policy at the host | 13.92 / 18.43 | 27.70 / 44.48 |
| SKU identity through gRPC | 1.38 / 2.25 | 3.26 / 7.25 |
| Inventory stock transaction | 1.35 / 2.02 | 2.67 / 8.71 |
| Other HTTP/request work (per-request residual) | 17.67 / 22.89 | 35.30 / 52.25 |
| Complete HTTP request, profiling on | 40.23 / 49.47 | 83.53 / 122.00 |
| Complete HTTP request, profiling off | 38.69 / 48.15 | 86.19 / 120.77 |

Phase p95 values are not additive. The residual is not attributed to a
single component. The Inventory policy authority read, not the SKU identity
proof or Inventory transaction, was the largest measured phase in both
runs. It verifies active composition and tenant authority before and after
policy evaluation. Profile the repeated authority observations and the
unattributed HTTP/access work before changing that design; do not substitute
the presentation cache or drop an authority check to reduce this number.
The profile event fields contain only stage and elapsed time. The native
logs remain off by default. This is debug/loopback evidence, not release
capacity or an isolated estimate of network latency.

## Open results

1. Run the source guard before separate-process execution:
   - `node scripts/verify/verify-product-catalog-separate-process-runtime-contract.mjs`;
   - `node scripts/verify/verify-product-catalog-separate-process-runtime-contract.test.mjs`.
     Then execute `node scripts/evidence/capture-product-catalog-separate-process-runtime.mjs`
     from a clean commit with migrated provider and consumer PostgreSQL databases,
     matching loopback bind/endpoint values, one bearer credential, and existing
     tenant/product/variant fixtures. Set `RUSTOK_RUNTIME_HOST_MODE=api` and use
     `RUSTOK_MODULES_MANIFEST` with the modules compiled into that consumer profile.
     Use a fresh consumer database or one with the matching active composition.
     Commit the generated sanitized evidence packet.
2. Retain a mounted AI product-generation request and the Commerce checkout
   evidence for that captured deployment. Promote above `boundary_ready` after
   the required results and their sanitized logs or CI artifacts are retained.
3. Keep Product richtext adoption explicitly deferred until the owner approves
   a typed storage/API/index migration. `product_translations.description` and
   catalog attributes currently named `richtext` are scalar text, so replacing
   their textarea alone would create a false contract. When approved, use the
   shared [Richtext plan](../../../../docs/modules/rich-text-implementation-plan.md),
   assign an owner profile, migrate both transports, and keep short/meta
   descriptions plain text.

## Verification

- [x] Compose one host-selected `ProductCatalogReadRuntime` and reuse it for AI and Marketplace Listing.
- [x] Cut Order storefront native checkout over to the selected public Product read port.
- [x] Cut Commerce HTTP checkout over to the selected public Product read port.
- [x] Cut mounted Commerce GraphQL checkout over to the selected public Product read port.
- [x] Implement the concrete Product catalog gRPC adapter and loopback conformance harness.
- [x] Wire a fail-closed production external Product runtime profile.
- [x] Add service-to-service bearer authentication and trusted tenant metadata.
- [x] Add executable Commerce hard-dependency and AI degraded-behavior gRPC harnesses.
- [x] Implement a standalone Product catalog service host.
- [x] Fail closed on missing Product/outbox schema before owner composition or listener startup.
- [x] Execute the Product catalog service-host unit, authentication, and loopback conformance test suites.
- [x] Execute the Commerce and AI remote consumer behavior harnesses.
- [x] Lock a reproducible separate-process Product runtime evidence capture contract.
- [x] Verify mounted Commerce HTTP checkout locally with embedded and separate gRPC Product on PostgreSQL.
- [x] Verify mounted AI product attributes locally with separate gRPC Product and PostgreSQL databases.
- [ ] Execute the separate-process Product runtime capture and retain its sanitized evidence packet.
- [ ] Execute the standalone PostgreSQL schema preflight and retain runtime logs.
- [ ] Retain authenticated separate-process Commerce and AI end-to-end evidence.
- [x] Connect storefront/admin UI controls to optional catalog filters/sorts.
- [x] Connect storefront title search through typed UI state, native/GraphQL transports, and Product-owned server-side filtering.
- [x] Connect storefront category and deterministic date sorting through typed UI state, native/GraphQL transports, and Product-owned server-side execution.
- [x] Connect admin search/status/category and deterministic date sorting through typed UI state, native/GraphQL transports, and Product-owned server-side execution.
      The facade forwards one typed list input without unpacking the sort fields.
      The native adapter preserves their positional order, and the GraphQL adapter
      serializes them together with category and pagination. The source verifier
      exercises all three boundaries; it does not claim a mounted browser run.
- [x] Connect typed attribute_filters through storefront/admin UI state, native/GraphQL transports, filterable-definition validation, and Product-owned typed EAV execution.
- [x] Render storefront facet buckets from the Product owner contract: the shared `rustok-grid` facet contract, owner-counted `code=value` buckets, and URL-toggled selections in the storefront facet panel.
- `node scripts/verify/verify-product-catalog-read-runtime-composition.mjs`
- `node scripts/verify/verify-product-catalog-read-runtime-composition.test.mjs`
- `node scripts/verify/verify-product-native-checkout-catalog-runtime.mjs`
- `node scripts/verify/verify-product-native-checkout-catalog-runtime.test.mjs`
- `node scripts/verify/verify-product-http-checkout-catalog-runtime.mjs`
- `node scripts/verify/verify-product-http-checkout-catalog-runtime.test.mjs`
- `node scripts/verify/verify-product-graphql-checkout-catalog-runtime.mjs`
- `node scripts/verify/verify-product-graphql-checkout-catalog-runtime.test.mjs`
- `node scripts/verify/verify-product-catalog-grpc-transport.mjs`
- `node scripts/verify/verify-product-catalog-grpc-transport.test.mjs`
- `node scripts/verify/verify-product-catalog-grpc-deployment.mjs`
- `node scripts/verify/verify-product-catalog-grpc-deployment.test.mjs`
- `node scripts/verify/verify-product-catalog-grpc-authentication.mjs`
- `node scripts/verify/verify-product-catalog-grpc-authentication.test.mjs`
- `node scripts/verify/verify-product-catalog-grpc-service-host.mjs`
- `node scripts/verify/verify-product-catalog-grpc-service-host.test.mjs`
- `node scripts/verify/verify-product-catalog-grpc-maintainer-test-attestation.mjs`
- `node scripts/verify/verify-product-catalog-grpc-maintainer-test-attestation.test.mjs`
- `node scripts/verify/verify-product-catalog-separate-process-runtime-contract.mjs`
- `node scripts/verify/verify-product-catalog-separate-process-runtime-contract.test.mjs`
- `node scripts/evidence/capture-product-catalog-separate-process-runtime.mjs`
- `node scripts/verify/verify-product-remote-consumer-behavior.mjs`
- `node scripts/verify/verify-product-remote-consumer-behavior.test.mjs`
- `cargo test -p rustok-product --features service --bin rustok-product-catalog-service`
- `cargo test -p rustok-product-ports --features grpc-client,grpc-server --lib`
- `cargo test -p rustok-product --test port_conformance`
- `cargo test -p rustok-commerce --test product_remote_consumer_behavior`
- `cargo test -p rustok-ai --features server --lib remote_product_`
- `node scripts/verify/verify-product-catalog-attribute-filters.mjs`
- `node scripts/verify/verify-product-catalog-attribute-filters.test.mjs`
- `node scripts/verify/verify-product-admin-category-sort.mjs`
- `node scripts/verify/verify-product-admin-category-sort.test.mjs`
- `node scripts/verify/verify-product-storefront-category-sort.mjs`
- `node scripts/verify/verify-product-storefront-category-sort.test.mjs`
- `node scripts/verify/verify-product-catalog-controls-plan-sync.mjs`
- `node scripts/verify/verify-product-catalog-controls-plan-sync.test.mjs`
- `npm run verify:product:runtime-fallback-smoke`
- `npm run verify:product:admin-boundary`
- `npm run verify:product:storefront-boundary`
- `npm run verify:ecommerce:fba`
- `cargo test -p rustok-ai --features server --lib direct_product_attributes_`

## Boundaries

- Product owns catalog data, `ProductCatalogReadPort`, and
  `ProductCatalogReadRuntime` profile selection.
- The current transport lives in `rustok-product-ports`. It owns tonic/protobuf framing, validated client
  connection policy, deadline/status mapping, bearer metadata, constant-time
  credential comparison, and trusted-authority adaptation. It must not own
  Product policy, persistence, DTOs, locale/channel rules, fallback decisions,
  or deployment secret storage.
- The consumer server host owns deployment variables, endpoint/TLS selection,
  bearer credential injection, startup connection, and insertion of the selected
  runtime. It must fail closed for invalid authentication, invalid configuration,
  or an unavailable configured remote provider and must not silently select
  embedded execution.
- The standalone provider host owns only deployment composition: PostgreSQL pool,
  required-schema read probes, canonical `CatalogService`, `OutboxTransport`,
  tonic TLS/listener lifecycle, bearer interceptor configuration, telemetry, and
  graceful shutdown. It optionally mounts the existing command RPCs with separate
  credentials. It does not run migrations, issue DDL, relay outbox rows, or duplicate
  Product policy/persistence. A deployment without Inventory refuses SKU deletion
  with `product.inventory_deletion_state_unverified`. The host configures the
  trusted service actor server-side, verifies `products`, `product_variants`, and
  `sys_events` before serving, checks `owner_operation_receipts` when commands are
  enabled, and never trusts actor/claims/roles supplied in
  `PortContext`.
- The retained evidence runner owns orchestration only: fixed process commands,
  local-loopback validation, bounded readiness/shutdown, source/output hashing,
  secret-leak rejection, and atomic JSON output. It does not seed data, run
  migrations, persist raw logs, alter Product policy, or claim Commerce/AI
  business-request execution.
- Commerce owns hard-dependency checkout behavior: a Product timeout or
  unavailable result blocks planning and cannot be replaced by the cart snapshot.
- AI owns advisory degradation: Product transport failures skip enrichment,
  preserve typed degraded metadata, require operator review, and never persist
  generated suggestions automatically.
- The host selects and shares one Product read runtime; consumers receive the
  public port and must not construct parallel owner services.
- Order native checkout, Commerce HTTP checkout, mounted Commerce GraphQL
  checkout, Marketplace Listing, and AI consume Product's public read contract
  through host composition. Directly embedded GraphQL schemas retain an explicit
  in-process compatibility fallback. Pricing uses Product's public embedded
  service contract and does not claim a read-port fallback profile. None regain
  Product DTO, entity, or storage ownership.
- Hosts compose product UI packages and pass the effective locale and runtime
  context without adding a package-local locale or transport fallback.

## Source Layout: Port Responsibility Modularization

Product follows the [shared native module standard](../../../../docs/modules/module-authoring.md#reference-modules).
Its manifest identifies both existing Next.js packages, and the backend, admin
and storefront contract tests are mounted through `src/tests/mod.rs`. The
mounted Leptos admin selects its page in `core/route.rs` and renders it in
`ui/mod.rs`. Strict source-layout verification still reports oversized sources,
root-level owner adapters, persistence exposure and admin transport gaps.

Per `docs/backend/module-backend-implementation.md`, `src/ports/` is organized into canonical responsibility submodules bounded below 32 KiB:

- `ports/mod.rs`: Module facade, documentation, and public re-exports.
- `ports/types.rs`: Request and projection DTOs (`ProductProjectionRequest`, `PublishedProductsRequest`, etc.) and pagination bounds validation.
- `ports/diagnostics.rs`: Structured telemetry, bounded context/error facts, tenant parsing, and stable error mapping without consumer type coupling.
- `ports/catalog_read.rs`: `ProductCatalogReadPort` trait definition and `CatalogService` adapter implementation.

## Workflow remediation (2026-10-17)

Base: `bc1046c10f51fab070f7ad7c0417dca648a13e16`; implementation branch:
`arena/8161797f-rustok`. Status: **incomplete; not runtime certified**.

Implemented in this slice:

- Validate Product updates against the persisted candidate category/translations within the same
  transaction, including edits that remain Active; failed requirements roll back the document.
- Lock Product before reading category/form/definitions/options for typed product-value patches;
  validate Active completeness after writing patches and before committing.
- Make repeated dedicated lifecycle commands no-ops without moving revision or timestamps.
- Preserve all supplied translations, SEO, category, shipping profile, barcode, compare-at price,
  inventory policy, and explicit zero prices in the Next create adapter.
- Fence stale category/locale form responses and clear obsolete forms on selection/error.

Verification:

- Four executable Next create-adapter tests in `product-create.test.mjs` pass, using the actual
  adapter and its injected executor (not a reimplementation of the payload mapping).
- The existing lifecycle-event source guard and its seven mutation tests pass. These prove source
  contract wiring, not runtime transaction, event-count, or PostgreSQL concurrency behavior.
- `verify-product-next-data-table-host.mjs` passes. The separate
  `verify-commerce-product-command-port.mjs` fails two pre-existing exact-text assertions in the
  unchanged Commerce HTTP controller sources (create header documentation and a multiline
  `headers.get` lookup). This guard is **not green**; no controller or guard was altered to mask it.
- The remediation gate with `--skip-cargo` passed diff invariants but failed its architecture
  dependency step because that step still requires `cargo metadata`. The gate did not pass.
  Frontend formatting was run with the application's formatting options but without the unavailable
  Tailwind plugin. Full Next typechecking, mounted UI tests, Rust formatting/compilation and
  PostgreSQL tests remain unverified.
- Added `repeated_lifecycle_commands_preserve_revision_and_timestamps` and
  `category_change_validates_candidate_before_publishing_or_remaining_active` to the established
  Commerce catalog service fixture. They have **not** run: this sandbox has no Cargo/Rust compiler.
  Maintainer gate: `cargo test -p rustok-commerce --test catalog_service_test`, followed by the
  scoped Product checks and PostgreSQL concurrency coverage. No full-workspace suite was run.

Remaining before closing the original workflow audit:

1. Execute the source-implemented atomic catalog document/category/typed-value/publication command
   against the database and mounted clients (see the atomic editorial follow-up below).
2. Retain immutable Next logical-attempt keys through ambiguous outcomes; verify replay and revision
   refresh. The compensating-delete editor workflow has been removed, not treated as atomicity.
3. Review nullable Variant patch semantics across all writers/readers before adopting `Patch<T>`.
4. Implement Media durable retention only after resolving the Proposed Product-image ADR through
   its owner contract; include stable relation identity, receipt/retry behavior, release and reconciliation.
5. Remove unresolved catalog-price fallback from Next storefront in favor of Pricing-owned context
   resolution, with mounted unavailable/no-price behavior tests.
6. Exercise concurrent category/value/schema edits on PostgreSQL; the Product lock does not by
   itself serialize independent schema administration or provide a repeatable-read schema snapshot.

Audit correction: the optional owner-internal document revision is explicitly documented in
`dto/product.rs`; external document transport checks, not a blanket prohibition of internal
unconditional writes, own its admission. No change to that accepted boundary was made here.

### Deeper workflow follow-up

Additional source changes in the same unintegrated slice:

- Product detached-value clearing now resolves detachment after the Product write lock, not
  before it. A category change can no longer invalidate the preflight between validation/deletion.
- Variant patch and detached clear now lock Product then Variant before resolving the form,
  definitions, options or detachment. The helper rechecks observed Variant ownership and uses
  backend-aware locking so SQLite does not execute unsupported `FOR UPDATE`.
- Exact-locale Product/Variant attribute-value Translation apply paths previously locked the
  value first and touched its owner afterward, which conflicts with catalog/value commands.
  They now discover owner identity without using that read for validation, acquire Product
  (then Variant where applicable), and finally lock the value with owner-identity predicates.
  Snapshot/CAS checks still run after those locks, and receipt completion remains in the same
  transaction. PostgreSQL Translation-target execution remains required.
- The Next status action no longer passes a partial document to `saveProductAction` (which
  converted omitted vendor/seller/shipping fields to null). A dedicated callback submits only
  `{status, revision}` through the existing Product update API, with status acknowledged on
  success only. Unsaved document fields and dirty attribute patches are untouched by status actions.
- Same-status lifecycle-only `update_product` is a no-op after predecessor validation, matching
  dedicated publish/unpublish/archive commands.

Verification: `npm test --prefix apps/next-admin/packages/rustok-product` passes 11 tests (four
create adapter and seven lifecycle action/handler tests). These execute extracted production
functions with injected dependencies; they are not mounted React or real GraphQL execution.
The attribute-validation verifier passes, with 17 fixture/mutation tests including seven new
lock/read-order regressions. The lifecycle verifier and its seven fixture tests also pass.
Two additional Rust service regressions cover same-status predecessor validation and rejection
of clearing reattached Product/Variant values; all four new Rust tests remain unexecuted because
Cargo is absent. PostgreSQL concurrent interleavings and schema-administration races remain open.
`verify-product-catalog-schema.mjs` currently fails an exact-text assertion for
`publish_in_tx_with_envelope_id(&self.transaction` in unchanged `write_transaction.rs`; this is
not evidence of a passing storage gate and was not bypassed.

Further confirmed blockers:

- **Next money transport mismatch:** Commerce GraphQL `PriceInput.amount` and
  `compare_at_amount` are decimal `String` fields, and `GqlPrice` serializes Decimal with
  `to_string()`. Next create/variant inputs currently send numbers; the variant editor uses
  fixed two-decimal integer presentation (`* 100` / `/ 100`) while catalog responses are returned
  without an explicit boundary conversion. A displayed 12.50 becomes the number 1250 in a write
  payload instead of the required decimal string `"12.50"`; real GraphQL scalar validation must
  reject the numeric String input. Read-side strings can also fail numeric rendering. The four
  create mock tests certify field preservation only, not schema admission or money correctness.
  Fix this through one canonical decimal money contract and audit both directions, currency
  precision, compare-at values, pricing previews and zero/invalid values; do not add another
  implicit `/100` at a random caller.
- **Price replacement scope:** catalog `update_variant(prices: Some(...))` deletes all price
  rows for the Variant and bootstraps rows without price-list/region/quantity context. The Next
  editor preserves only currency/amount/compare-at in its mutation payload. Before allowing that
  path to edit an already context-priced Variant, define Pricing-owned replacement/upsert semantics
  so saving SKU with a price payload cannot erase channel/list-specific rows.
- **Lifecycle receipts:** the existing [write boundary](./write-boundary.md) explicitly records
  caller-key validation without durable lifecycle replay. Responses are projected after commit.
  Atomic editor save must resolve this pre-commit response/receipt gap and the intentionally
  separate EAV receipt boundary; wrapping the existing two services does not provide atomicity.
- **Both editors:** Leptos `admin/src/ui/leptos.rs` also saves the Product first and typed values
  afterward. Atomic-save remediation must migrate that path as well as Next, not create a Next-only
  owner contract. Current `reference-hardening-current.md` was synchronized with implemented
  Product patches/revisions without marking aggregate concurrency complete.

### Decimal money and catalog base-price scope follow-up

This source slice supersedes the money-mismatch/destructive-replacement findings above; backend
execution is still required before they can be considered runtime-certified.

- Next Admin create, Variant create/update, reads, drafts and host actions use decimal strings in
  major units. The Pricing adapter no longer coerces returned amounts through `parseFloat` or
  `*100`. Compare-at zero and null are distinct. `decimal.js-light` is a **direct** module dependency
  with its host lockfile record updated; the editor uses exact decimal arithmetic for draft
  discounts, validates supported Decimal range, and rejects invalid input rather than writing zero.
  It contains no currency exponent table or currency rounding policy.
- Variant editing starts with no price rows if the owner returned none, permits clearing the last
  base row, keeps the dialog/draft on owner errors, and validates integer inventory independently.
  The discarded price-list selector is removed rather than claiming unsupported scoped writes.
- Pricing persistence now owns a shared base-row predicate for catalog reads/replacement: all
  list/channel/channel-slug/region/quantity context columns must be null. Catalog replacement uses
  this predicate inside the existing owner transaction; full deletion remains for actual entity
  deletion. Scoped input on Variant update is a validation error. Catalog snapshots return only
  round-trippable base prices, not anonymous mixtures of contextual rows.
- Next Product and Pricing storefront amount **and discount-percent** DTOs agree with GraphQL
  strings. Product detail displays exact strings and trusts owner `onSale`; it no longer calls
  `.toFixed` on strings or compares decimal strings lexically. Nullable SKUs match GraphQL and are
  never overlay join keys. Pricing contributes only prices/effective-price by ID, never inventory.
  Missing/empty Pricing cannot fall back to catalog prices, and unavailable prices disable add.
  This is not proof of complete currency/region/quantity context selection or Cart money hardening.

Evidence for this follow-up:

- `npm test --prefix apps/next-admin/packages/rustok-product`: **22/22** (six create, seven lifecycle,
  three exact-money and six Variant dialog/Pricing adapter tests). Adapter/dialog tests execute
  production functions with injected dependencies; they are not mounted React tests.
- `node --test apps/next-frontend/packages/rustok-product/src/catalog/pricing.test.mjs`: **4/4**;
  runtime overlay tests plus a source rendering assertion, not mounted unavailable-state evidence.
- Targeted TypeScript checks pass for the money helper/Admin DTOs and storefront pricing merge/API
  DTO dependency closure. The latter uses a temporary standalone TS 5.9.3/Apollo 4.0.9 toolchain,
  not the application's locked full build. Full app/React typechecking remains open.
- Added two Rust persistence regressions for base replacement/clear, each of six independent
  contexts, another Variant, and refusal before deletion; added actual `PriceInput::parse` GraphQL
  scalar-admission regression. **None has run**: Cargo/rustc are absent. They do not certify
  PostgreSQL concurrency or physical schema/migration compatibility.

Required owner commands once a Rust toolchain is available:
`cargo test -p rustok-pricing-persistence`,
`cargo test -p rustok-commerce --lib price_input_requires_major_unit_decimal_strings_at_graphql_admission`,
and `cargo test -p rustok-commerce --test catalog_service_test`, followed by PostgreSQL/context
integration coverage. Pre-commit public projections, durable lifecycle replay and atomic editor
save across both frontends remain the next major implementation boundary, not completed work.

### Catalog pre-commit projection and receipt follow-up

This follow-up supersedes the earlier source-level lifecycle-receipt-gap findings, without claiming
runtime readiness or atomic editor save.

- Every concrete catalog mutation now records its actual public result before commit: Product,
  Variant, Image, axes, unit deletion/reorder results and all four same-status branches. Public
  Product/Variant projections accept the write connection; no response query runs after commit.
- Tag relations and localized Taxonomy names now use that connection too, so newly created terms
  are visible before commit without reading Taxonomy persistence from Product. The existing
  Taxonomy read method delegates to the same owner implementation on its ordinary connection.
  Image update projects localized alt text and translations from its transaction, including
  position-only edits, instead of presenting omitted input as the actual stored alt text.
- All fourteen `ProductCatalogCommandPort` operations admit tenant-scoped receipts under owner
  `product`. Request hashes bind actor/locale/IDs/input; successful and deterministic-error retries
  replay the stored result. Shared transaction completion/failure finalization is reused rather
  than implementing a second ledger or persisting success after commit. Product/Variant root
  create IDs use their operation UUID. Existing transport key derivation is unchanged.
- Media retention remains Proposed. The existing live Media validation decorator may reject an
  image attempt before it reaches owner replay; this is explicitly not receipt-aware Media
  workflow/retention certification. Its ordering must be settled with the accepted Media contract.
- Next logical-attempt key retention, preflight transport reads on replay, nullable Variant patches
  and database concurrency evidence remain. Atomic editorial source was subsequently cut over below.

Evidence: `verify:product:catalog-receipts` passes, with eleven source mutation tests. These check
wiring and ordering only. Added four Commerce Rust regressions for original-snapshot replay,
changed-request refusal, delete/error replay, image-localization snapshot and projection-failure rollback; added a Taxonomy
transaction/tenant/rollback regression. They have **not run**, because Cargo/rustc are absent.
Tree-sitter parses the changed Rust files without syntax errors; that is not compilation, type
checking, rustfmt or database execution. Maintainer commands:

- `cargo test -p rustok-commerce --test catalog_service_test catalog_`
- `cargo test -p rustok-taxonomy --test owner_read`
- `cargo test -p rustok-product --lib services::write_transaction`
- the existing Pricing/money regressions and scoped PostgreSQL tests.

## Atomic editorial follow-up (2026-10-17)

Canonical create/update DTOs now carry typed locale/patch batches. Catalog owner transactions apply
all batches after persisting the candidate document/category and before final Active validation,
receipt encoding and commit. Canonical duplicate locales, duplicate attributes in a batch, and
cross-locale edits of the same nonlocalized attribute are refused; there is no silent batch-order
last-write-wins. EAV-only catalog edits count as document edits and require a predecessor revision
at the command port. Standalone Product EAV save/clear and exact-locale Translation writes advance
that revision; the embedded writer does not create another receipt, transaction or revision.

Next sends one catalog command and never compensates a receipted create with deletion. Its create
selection now uses actual `GqlProduct` fields (`id`, `revision`), not list-only `title`/`handle` fields.
The mounted Leptos `ui/product_editor.rs` now binds typed fields to the document draft for both new
and existing products; its shared section no longer has an independent value-save button. The
non-mounted reference composition was migrated too. Both Rust lifecycle input mapping and the
standalone schema adapter share GraphQL enum normalization, including textual editor kinds.
The unreachable unkeyed lifecycle implementation in `graphql_adapter.rs` was deleted. Value
refreshes preserve dirty drafts until catalog acknowledgement. Redundant sequential status save
was removed; a rejected document save cannot proceed to Variant side effects.

This scope is **document/category/Product EAV/publication**, not every operation visible on the
screen. At that intermediate slice the mounted Leptos editor still saved its existing default
Variant in a second command and reported partial success. The explicit-action cutover below
supersedes that flow without claiming whole-screen atomicity. Mounted save/status/delete logical-attempt identity and typed Server Action outcomes were
subsequently implemented below; browser-journal recovery is implemented in the next follow-up,
while child mutation identity remains open. Media retention is Proposed.

Added five Commerce regressions for required-locale create/publish/replay, aggregate update with
one revision, late-batch rollback, invalid-create cleanup, and stale document refusal after an
independent value edit; two Admin Rust tests cover GraphQL enum normalization and dirty-state
refresh/acknowledgement. All seven are **unrun**: Cargo/rustc are absent. Source/mutation guards and
Node adapter tests do not replace them. Maintainer gates include:

- `cargo test -p rustok-commerce --test catalog_service_test atomic_editor`
- `cargo test -p rustok-commerce --test catalog_service_test standalone_attribute_write`
- `cargo test -p rustok-product-admin --lib`
- the existing scoped Product Translation PostgreSQL tests and failure/commit-ambiguity injection.

`verify:product:atomic-save` and its mutation tests pin the shared writer, final publication order,
revision participation and both mounted editor cutovers; they are source checks only. Targeted TS
checks cover actual Product API files and the create adapter extracted from its UI barrel with
real host/Apollo declarations; this is not a full application or mounted React build.

## Next editorial retry follow-up (2026-10-17)

Mounted Next save/status/delete now share a synchronous attempt lock. A retained request is cloned
and frozen with its caller UUID, tenant/actor scope, predecessor, translations, initial Variant and
EAV patches. Repeating an unknown request uses that same snapshot, never current control state.
An in-flight double click does no IO; an unresolved command cannot be replaced by another operation.
An acknowledged create/delete cannot execute again during delayed navigation. Native fields and
portal mutation callbacks are guarded while the editorial attempt is unresolved.

Canonical create/update/delete adapters forward the supplied key unchanged. Server Actions require
a valid caller UUID, compare captured scope with one live authenticated session, and return explicit
confirmed/rejected/unknown values. Unknown/redacted/network errors preserve the key. Failed cache
invalidation after owner acknowledgement does not undo success. Initial price/compare-at/inventory
scalar admission happens before the request is retained; dirty fields are not silently rebased to a
new predecessor merely because server props refresh.

Apollo 4 error handling now preserves `code`, `retryable` and `outcome` through its actual
`CombinedGraphQLErrors.errors` shape. The Commerce Product error mapper marks only bounded,
nonretryable, receipt-finalized domain codes as `outcome: rejected`. Context/admission failures can
map to the same public `PRODUCT_VALIDATION` code, so `retryable: false` alone never releases a key.
Other errors, auth refusals, missing metadata and receipt conflicts remain unknown. No legacy
`graphQLErrors` fallback or arbitrary exception-message classification remains in that executor.

Evidence: 56 Product Admin Node tests pass, including actual extracted save/status handlers,
canonical adapters and Server Action control flow with injected IO; 57 source/mutation guard tests
and four storefront tests pass. Targeted strict TS covers actual Product API/attempt/outcome files,
the create adapter extracted from its UI barrel, and real host/Apollo declarations. The actual
cached Apollo 4.0.9 executor was also checked with mocked HTTP for owner refusal metadata and
successful data. This is not a full host build, mounted React execution, actual manifest-version
runtime attestation, live backend commit-ambiguity test, or Rust compilation. A Commerce Rust unit
test for domain-vs-admission outcome classification was added but is **unrun** without Cargo/rustc.

The mounted-only limit of this intermediate slice is superseded by the browser-journal cutover
below. Child callback identity, preflight replay liveness, Leptos secondary Variant saves and the
Proposed Media ADR are not certified by this evidence.

## Next browser recovery follow-up (2026-10-17)

The canonical `write-journal.ts` persists a strictly validated Product request before owner IO,
scoped by tenant/actor/resource and the URL `editor_intent` UUID. `write-attempt.ts` restores that
snapshot, serializes duplicated URLs with Web Locks and settles them with a body-free tombstone.
There is no production in-memory fallback or automatic record expiry. Explicit recovery bypasses
current-field validation and uses the original operation, caller UUID, scope and predecessor.
Lost/corrupt live identity and storage/lock failures fail closed. Clearing/evicting browser data,
receipt expiry and cross-device recovery are outside this browser projection's guarantee.

The editor starts disabled until initialization, fences portal callbacks synchronously, displays
pending/settled/error recovery controls and deliberately starts a new intent only after a terminal
decision. A confirmed existing editor opens a fresh document rather than reusing stale fields.
A rejected draft can explicitly begin a new intent preserving its old predecessor and fields.
Missing Product reads with a valid intent mount a recovery-only screen so an uncertain delete
can still replay; no replacement draft or authority is inferred from the URL. Route mount keys
include scope/resource/intent, and native query changes cannot send an old mounted intent.

Evidence: 86 Product Admin Node tests cover canonical journal validation, persistence-before-send,
reload recovery for all three commands, duplicate-tab lock simulation, tombstone reuse refusal,
terminal-storage failure, scope/resource/intent corruption, invalid JSON coercion and browser
factory/URL admission (including the asynchronously acquired lock).
Extracted production editor handlers/initialization execute with injected IO; they are not mounted
React tests. The actual host route JSX also passed six new/existing/recovery-only/invalid-intent
cases in an injected-read smoke (not browser or backend execution). Scoped strict TypeScript
7.0.2 (the host manifest version) passes for the actual editor and its transitive UI dependencies,
plus the API/controller/outcome/host executor scope; cached Next is the declared 16.4.0 and Apollo
resolves within the manifest range to 4.3.4. This is not a whole-host build or live Apollo/backend
runtime attestation. Source/mutation guards and storefront pricing tests are separate evidence.

Remaining: real browser reload/history/duplicate-tab/disabled-storage execution against owner
receipts, backend failure injection and Rust/PostgreSQL verification; retained identities and
acknowledgements for Variant/Image/axes/Relation/Bundle/Pricing callbacks; preflight receipt-replay
liveness; Leptos pending-request recovery and nullable Variant patches. The secondary-Variant
Save behavior is superseded by the explicit-action cutover below. Media
retention ADR remains **Proposed**; neither module readiness nor the sequential audit cursor advances.

## Leptos explicit Variant action follow-up (2026-10-18)

Existing Product document Save no longer invokes `update_product_variant` or reports a partially
applied multi-command save. Price/SKU/barcode/stock controls have an independent operator action,
show the exact Variant ID hydrated into the controls and keep that target even when a Product
acknowledgement returns a reordered Variant list. Missing targets refuse sending rather than
silently editing a different first row. Ordinary edit Save uses selected status instead of
implicitly publishing every edit; creation Publish remains explicit.

Variant controls are captured before bootstrap/IO, with a synchronous shared busy guard and a
disabled editor fieldset. Each successful action updates its own confirmed snapshot rather than
triggering a full-editor reload over unrelated dirty document/EAV or Variant fields. Invalid
money/inventory scalars are refused locally; blank amount leaves prices untouched instead of
creating a free USD row. Unsupported nullable SKU/barcode clears are refused explicitly, not
reported as successful no-ops. Full nullable patch transport is still open. SKU/stock controls are visible in the same Variant
card for every product kind, and mounted initial creation now forwards its selected inventory policy
instead of hardcoding Deny.

Evidence: the atomic-save gate now has 22 source/mutation tests, including ten new regressions
for hidden Variant commands, dirty-field refetch, post-IO signal reads, retargeting, missing local
admission/action, lost document acknowledgement, forced publication and stale invalid inventory. The scoped combined
source/mutation suite has 67 passing tests. Product Admin Node (86) and storefront pricing (4)
remain separate evidence. Tree-sitter parses the four changed Rust sources, but Cargo/rustc/rustfmt
are absent: five new Rust tests, compilation, formatting and mounted/database behavior are
**unrun**, not replaced by source checks. Maintainer: `cargo test -p rustok-product-admin --lib` plus the scoped SSR/hydrate checks and mounted dirty-draft/action scenarios.

Replay trace: direct delete reaches owner admission without a live Product lookup. Confirmed
remaining barriers are Commerce GraphQL Product/Variant Shipping Profile preflight, REST Product
Shipping Profile preflight, and the Media validation decorator. Simply deleting checks or querying
owner receipt tables from foreign adapters is not a fix. Composed receipt-aware policy admission,
Leptos immutable retry snapshots and child-command browser recovery remain open. Media retention
ADR stays **Proposed**; module readiness and audit integration status do not advance.

## 2026-10-18: accepted Product image / Media retention implementation

This entry supersedes older `Media remains Proposed` / read-only-decorator statements in
historical slices above. The explicit implementation request accepts the Product-image ADR;
its implementation status remains **In progress**, not Completed or runtime certified.

Source changes:

- Removed the read-only outer command decorator and opaque image-write fallback. The
  Product-owned consumer port is installed inside `CatalogService` after owner admission;
  completed receipts replay without Media. Stable receipt operation UUIDs allocate image IDs
  before retain; direct trusted internal execution still generates its own ID.
- Host adapts Media's public read/write controls, using an atomic `MediaAssetPorts` pair
  from one owner instance. A remote read cannot be mixed with an embedded writer. Supported
  gRPC control-client composition has an independent `media-grpc` host feature, without
  requiring Profiles. No new remote Product command deployment is declared verified.
- Retain + current-hold confirmation precede the local Product transaction; parent existence
  is rechecked under the Product lock. Image, provisioning coverage, event and receipt commit
  together. Failure/unknown commit never compensates a hold.
- Image/Product deletion atomically stores exact committed release work with removal/event/
  receipt. A role-gated bounded worker uses stable keys, bounded fresh delivery deadlines,
  backoff, current-absence acknowledgement, restart-safe queue rows and StopHandle cancellation.
  Postcommit release failure never changes the committed Product response into an error.
- Additive transactional migration 000037 creates the release queue, FK-cascading per-image
  provisioning coverage and sealed per-tenant readiness. Legacy backfill preserves IDs;
  incomplete readiness is retryable/unavailable, not a terminal caller validation error.
  Steady-state admission uses a readiness point lookup. Rollback refuses undrained obligations.
- Privileged bounded owner maintenance ports and Commerce HTTP/OpenAPI expose diagnostic-only
  audit, explicit backfill and queue status. Status does not require live Media capability.
  Native operator permissions use effective Product permissions; HTTP rejects mismatched
  tenant/actor request context. REST now propagates authenticated claims and request correlation.
- Product remains independent of Media crates/persistence. Its new consumer registry declares
  both Media contracts, no fallback profiles, and `source_implemented_runtime_pending`.
  Media and Ecommerce FBA metadata source checks pass; no runtime attestation was fabricated.
- Existing lifecycle/source guards and fixtures no longer require the removed decorator. The
  historical category migration test now pins its intended migration by name, not moving head.

Executed in this workspace:

- Seven workflow guard/mutation suites: **134 PASS** (including **19** new retention cases).
- All seven corresponding standalone source guards plus six Admin source checks: **PASS**.
- Media, SEO and Ecommerce FBA metadata/source checks: **PASS**.
- Product Admin Node suite: **86 PASS**; storefront pricing suite: **4 PASS**.
- Two scoped TypeScript **7.0.2** configurations: **PASS** (Admin product transport/domain and
  reachable editor dependencies). These do not certify the whole host.
- **28** touched Rust files parsed with tree-sitter: **PASS**; source formatting through
  `@scalar/rust-fmt` **0.3.0** (WASM rustfmt) is idempotent. Neither is Rust typechecking or a
  repository-toolchain `cargo fmt --check` run.
- `git diff --check`: **PASS**.

Added **20 Rust tests**, all **unrun**: seven Catalog owner transaction/replay cases; four
owner context/permission/deadline/error cases; two real SQLite/PostgreSQL local protocol fixtures
(with a consumer-port fake, not Media GC proof); seven host/key/projection/composition cases
(including a feature-gated gRPC client pair construction check, not live RPC).

Open gates: Rust **1.96** compilation and supported feature matrices; execution of SQLite and
PostgreSQL fixtures; real Product→native/remote Media GC fences; ambiguous commit/lease reclaim;
process crash/restart and multi-replica queue delivery; authenticated mounted operator routes
and both admin image-command transports. `cargo`, `rustc`, PostgreSQL and mounted backend execution
are not available here. Do not promote the ADR/module readiness, advance the sequential audit
cursor, or treat source/mutation tests as runtime evidence.

The [workflow/cutover runbook](./media-reference-retention.md) records the mandatory legacy-writer
and Media-delete/cleanup maintenance window, bounded backfill/retry procedure, queue inspection,
rollback constraints, and maintainer execution commands. This slice does not fix the independent
Shipping Profile preflight, nullable Variant patch semantics, or child-editor durable retries.

### 2026-10-18 continuation: release replica race and real-owner integration sources

The release worker now conditionally updates failure metadata by image ID and original
attempt count. A stale failure cannot resurrect acknowledged work, overwrite a newer
retry/backoff, or abort delivery of the remainder of the batch. Two deterministic
SQLite queue regressions cover both interleavings; the isolated PostgreSQL protocol
fixture invokes both scenarios as well. Their Media port remains a controlled fake.

New server integration sources exercise actual MediaService, migrations and local PNG
storage against separate Product/Media databases, natively and via live loopback gRPC
with fixed trusted-tenant authority and an explicit operation allowlist. Scenarios cover
cross-tenant refusal, GC/delete fences, stale retain and release receipts after repair,
live-image release refusal, and eventual queue draining/final deletion. Product image
rows and deletion intents are fixture-seeded: this does **not** certify mounted Product
commands/receipt transactions, PostgreSQL Media, generic remote deployment, or crashes.
The fixture pins migration 000037 by name, rather than a moving migration head.

Freshly executed evidence for this continuation:

- Seven workflow source/mutation suites: **137 PASS**, including **22** retention cases;
  all seven corresponding standalone source guards pass.
- Additional gRPC authentication source/mutation suite: **8 PASS**.
- Catalog-schema verifier was found to pin pre-refactor category-only preflight,
  out-of-transaction projection and old transaction helper signatures. It now locks
  transaction-aware validation/projection/event/commit markers instead; the fixture
  suite passes, including four new removal mutations for these replacements.
- Four changed Rust sources formatted with WASM rustfmt, with an idempotence check;
  this is not typechecking. Changed JSON/TOML parse and `git diff --check` pass.

There are now **24 added Rust tests, all unrun** (previous 20 plus two queue race tests,
actual native Media owner and live loopback gRPC owner tests). The earlier 86 Admin,
four storefront, scoped TypeScript and 28-file parser results remain historical, not
reruns in this continuation. No cargo/rustc is available. ADR stays **Accepted / In progress**;
all runtime/feature-matrix/unknown-commit/restart/mounted-client gates above remain open.

### 2026-10-18 implementation continuation (maintainer executes tests later)

Source review identified and fixed further production wiring gaps:

- Delivery now calls `ProductCatalogCommandRuntime::process_media_releases`, using the
  exact embedded CatalogService snapshot for its database and Media capability. The
  worker no longer combines a host database and independently resolved shared port.
  External Product profiles fail closed rather than draining a local queue.
- Release delivery/lifecycle compiles with `mod-product` alone. It requires a composed
  neutral Media port at runtime, not an embedded `mod-media` feature. Missing capability
  skips delivery and preserves obligations; supplying a provider later is observed on
  subsequent ticks. This does not provision or certify a new remote deployment.
- Worker lifecycle is atomically reserved before spawn, replacing check-then-insert.
  No automatic owner handover, queue migration or fleet fence is claimed.
- Native maintenance permission denial now returns Forbidden before storage IO; HTTP
  preserves it as 403. OpenAPI advertises validation/authentication/authorization failures.
- Audit resolves each bounded Media hold page with one tenant-scoped Product query,
  removing its N+1 local database roundtrips without inventing a distributed snapshot.
- Restored the missing `PortError` import in the command runtime during source review.

Existing native/loopback scenario sources now exercise runtime-owned delivery and native
maintenance permission classification. Six new source-mutation cases lock the wiring
changes. No new Rust test functions were added: the 24 previously added tests remain
unrun. Per maintainer request, no test suite was executed in this continuation. Only
source guards, syntax/formatting and whitespace checks were run; the earlier 146 Node
passes are historical and do not certify these edits. Rust compilation, runtime/feature
matrix, database, restart, replica and mounted-client gates remain with the maintainer.

### 2026-10-18 Shipping Profile receipt-admission continuation

The confirmed transport-preflight gap now has a source implementation. Product consumes
its own read-only ProductShippingProfilePort; Commerce supplies an owner adapter. Four
CatalogService create/update Product/Variant methods validate explicit assignments before
transaction start, including all initial Variant overrides on Product create. Command
receipt admission/replay precedes service execution, so completed success/failure replay
never reads mutable profile state. Trusted internal service writes validate as well.

Normalization/deduplication, bounded selection and whole-read deadlines prevent unbounded
cross-owner IO. Missing provider, outage, authorization and uncertain outcomes remain
retryable; only nonretryable authoritative NotFound is finalized as Product validation.
Absent/clear/inherited fields require no provider lookup. No distributed active-at-commit
or permanent-reference guarantee is claimed. Existing nullable Variant patch semantics
are unchanged. See the updated write-boundary contract.

The metadata-only Product promotion now rechecks its preflight candidate after acquiring
the Product lock and checking the predecessor revision. If a concurrent typed-binding
clear makes an unadmitted metadata slug eligible for promotion, the owner refuses the
write with a retryable error instead of persisting it. Two focused regression tests and
a source guard cover the admission fence; compilation and tests remain unexecuted.

Composition is installed inside the selected embedded owner, preserves explicit providers
and external Product owners, and supports neutral provider injection without mod-commerce.
Commerce's embedded HTTP/GraphQL fallback runtimes also compose their native provider.
REST/GraphQL no longer perform mutable profile preflights; obsolete Product-specific
transport validators/mappers were removed. Permissions/module/tenant/actor checks stay.

Two added owner receipt test sources cover normalized initial Variant overrides,
completed replay during outage, fail-closed missing capability and finalized rejection
replay after provider recovery. Existing round-trip fixture now explicitly supplies its
policy fake. Total added tests in the broader slice: 26, all unrun. No test suites were
run in this continuation, as requested; no cargo/rustc is present.

Executed source checks: shipping admission, catalog receipts, catalog schema, Media
retention, atomic save, attribute validation and GraphQL lifecycle cutover guards pass.
Fifteen changed Rust sources pass WASM formatter/idempotence checks; this is not Rust
typechecking. Changed JSON/relative documentation links and git diff --check pass.
Historical diagnostic source guards for
GraphQL order helpers, HTTP route error-context and HTTP diagnostic safety still fail
on older owner/error/route assumptions outside this shipping cutover; they are not
reported as passing. Their shipping-preflight expectations were updated, not their
unrelated historical contracts. Old shipping-specific mapper verifier CLI entrypoints
now delegate to the replacement receipt-aware shipping guard; historical mutation
fixtures for those retired preflight contracts require maintainer migration.

Still required: compilation/feature matrices; all four real command/provider paths;
SQLite/PostgreSQL transaction/receipt execution; authenticated mounted transports;
provider outage/lease reclaim, unknown commit, restart and concurrent profile lifecycle
changes. No runtime certification or module-readiness advancement is asserted.

### 2026-10-18 diagnostic continuation superseding the three guard failures

The three historical HTTP diagnostic/route and GraphQL helper source guards reported
above now pass against current owner ports. This supersedes their failure status only,
not the unrun build/runtime gates. Review fixed real Shipping-option message/log detail
leaks, preserved Order Forbidden, and added authenticated Product/Order scope checks
before IO plus trusted request correlation propagation. See the Commerce plan and
current Product diagnostic contract for scope. Four new Rust unit scenario sources
remain unrun; no test suite was executed. Source checks/formatting are not runtime proof.

## Nullable Variant patches (2026-10-18)

The [nullable Variant update contract](./variant-nullable-patches.md) supersedes earlier notes
that Variant nullable updates still conflate missing and null. Product now owns Keep/Clear/Set
for all five nullable fields, with Set-only Shipping admission, GraphQL exact-decimal mapping,
Next command-shaped callback/action forwarding, separate Leptos create/update drafts and
complete-draft retry intent. The unused foundation update DTO is removed. Source verification
and WASM formatting are not compilation or runtime proof. Ten new Rust regression scenario
sources are unrun, existing editor validation sources are migrated, and no test suite was run.
Mounted transports, database/concurrency/rollback and actual UI gates remain open; this does not
close durable child-command retry or whole-screen Variant atomicity gaps or advance readiness.

## Flex/error/receipt boundary (2026-10-18)

Flex conversion is exhaustive and payload-safe; fixed Product entity registration rejection is
internal rather than client validation. Storage class is preserved. Catalog command and receipt
replay-decode diagnostics no longer render raw owner/serde errors. The shared catalog/schema/
Translation failure finalizer persists only non-retryable Validation/NotFound/Conflict; an invariant
or permission failure is not terminal merely because `retryable=false`. See the
[current diagnostic contract and open runtime gates](./product-public-error-diagnostic-safety.md#flex-and-receipt-failure-continuation-2026-10-18).
Six new Rust scenario sources are unrun; no test suite was executed. Broader Core/Taxonomy
classification, mounted runtime and lease-reclaim execution remain open. Readiness is unchanged.

## Taxonomy and Core error continuation (2026-10-18)

The [current error boundary](./product-public-error-diagnostic-safety.md#taxonomy-and-nested-core-continuation-2026-10-18)
now distinguishes Taxonomy write refusals from read-projection corruption and centrally classifies
nested Core failures across Product read/write/Translation and shared public/HTTP adapters.
Generic conflicts have an owner Conflict variant rather than Validation text. GraphQL definitive
outcomes require a known domain code and actual domain kind; the shared receipt allowlist and
existing stored receipts remain unchanged. The three category source guards now track current
same-ID/all-backend owner composition rather than retired donor/binding/closure compatibility.
Seven new Rust scenarios and strengthened existing hierarchy scenarios are unrun. Sixteen standalone
source guards and WASM formatting/idempotence of 27 Rust files pass; these do not prove compilation,
mounted behavior, rollback/replay/reclaim or privacy at runtime. No test suites or CI were run.

## Storefront/Pricing continuation (2026-10-29)

Pricing foundation source is extended in its owner before the axis-aware buyer UI:
Product exposes bounded identity-only batch/page reads; Pricing owns normalized
single/batch quotes, one Pricing snapshot/time, explicit unpriced items and source
provenance. Native and GraphQL effective-price paths use that port; the public Pricing
atlas no longer fabricates SKU/sale/currency coverage. Product contextual unpriced
previews do not fall back to raw rows, and missing Pricing is shown separately.

**Still open:** real sparse-tuple axis selection in Next and Leptos storefronts,
canonical SKU and quantity/context URL state, complete Product route/context refusal
rather than sanitizer defaulting, live quantity/context re-quotation, cart eligibility
and context handoff, accessibility/localization review and downstream owner verification.
Existing flat/first-variant selection and no-context base inspection do not complete
this block. No tests or Rust/database/mounted validation were executed for this work.
See the [Pricing owner plan](../../rustok-pricing/docs/implementation-plan.md).

## Buyer interaction continuation (2026-10-30)

Affected-contract inventory before implementation:

- Product's existing `ProductResponse.variant_axes`, `VariantResponse.axis_values`
  and `ProductCatalogReadPort.read_storefront_variant_product_projection` own
  identity/labels/public visibility. Next and native storefront transport models
  currently drop axes; their selected panels currently inspect the first SKU.
- Pricing already owns strict route quantity/context validation, bounded quotes,
  UUID joins and explicit unpriced results. Product must consume this contract,
  not calculate an effective price from compatibility rows.
- Next's Product route reads Pricing selectors but drops them at the buyer-panel
  boundary. Native Product sanitizers currently discard invalid explicit values.
- Cart owns persisted cart context and row-locked insertion. Next Cart query
  `adjustedAmount` and quantity mutation drift from the live Commerce schema;
  both actual adapters must use the real schema before wiring the buyer action.
- Commerce already owns cross-owner storefront/cart/checkout orchestration.
  Native/GraphQL buyer additions must share an owner workflow, selected Product
  port, Pricing and guarded Cart port; no UI-private product-table reader.
- Existing Cart guest-token claims/cookies and customer access remain authoritative.
  No historical migration, installed tuple, journal, stock or link is retired.

Work in progress: sparse selector, strict URL refusal, live quote binding and exact
cart-context handoff for Next/Leptos. Tests remain explicitly unexecuted at the
maintainer's request; Rust/database/mounted verification is not available here.

### Buyer source implementation and handoff (2026-10-30)

The inventory above describes the pre-change consumers, not the resulting implementation.
The step-7 buyer source is now implemented on Next and Leptos:

- Actual persisted sparse tuples, canonical non-nil UUIDs and a single no-axis default SKU;
  partial/missing tuples never select a different SKU. Projection bounds are 256 SKUs, 32 axes
  and 256 values per axis; malformed inventory booleans/i32 quantities and tuple mirrors refuse.
- URL-owned SKU/axes, quantity, Pricing context and Cart reference; duplicate/array-valued query
  selectors and oversized queries refuse. Links preserve unrelated scalar state and invalid
  quantity text while disabling purchase. Snapshot route/input disagreement and invalid tenant
  metadata refuse before mounting.
- SKU/quantity/input-cycle and auth/tenant/Cart-scope quote fencing, including A→B→A; selection
  survives auth changes, but stale money and added-state do not authorize another purchase.
  Full Product/SKU/context/RFC3339-time correlation precedes effective-price presentation.
- Commerce-owned exact SKU add, guarded Cart access and server-side repricing. The command never
  carries displayed money. Arbitrary list-scoped previews remain ineligible for ordinary Cart
  writes; immutable Cart currency/region/channel/exact locale must match, or the buyer must
  inspect/reset/use its context and quote again.
- Scoped Cart reference restoration and pending-before-IO warning hints on both clients. A known
  original-scope create ID is retained before checking the current actor; inactive/foreign/
  failed reads never silently clear a reference. Private Cart projections are hidden across
  actor changes. No unknown write is replayed automatically.
- Canonical auth/tenant metadata, bilingual notices and shared presentational controls. Native
  guest mounting binds a missing public tenant using the existing auth tenant key, never a
  foreign saved tenant or a fabricated session. Native declarations are shared with SSR-only
  handlers; GraphQL remains independently selected, never a native fallback.

**Evidence:** scoped strict Next typechecks, standalone source guards, Fluent generation and
syntax/format checks only. New/updated Rust and Node regression sources are intentionally unrun.
Cargo/rustc are unavailable. Lock entries for already-resolved local/workspace dependencies were
synchronized without changing registry versions/checksums; Cargo/npm installation is not certified.

**Release gates still open:** Rust default/SSR/hydrate and WASM builds; mounted Next/Leptos state,
URL history, keyboard/focus/screen-reader and locale behavior; actual auth refresh, guest HttpOnly
cookie/Set-Cookie forwarding and tenant middleware; backend/SQL concurrency and Pricing freshness;
remote selected capabilities, cancellation and full downstream-owner verification (step 8).
`apps/storefront/scripts/build-product-buyer-client.mjs` and the opt-in asset feature still need a
real build. Local pending hints are not receipts, locks, exactly-once execution or cancellation
proof. Opaque-token scope rotation does not infer principal continuity or merge another actor's
Cart. Pricing write CAS/receipts, list eligibility/invalidation/outbox work remain separate.

Maintainer commands (not run here):

```sh
cd apps/next-frontend && npm run test:storefront-buyer
cargo test -p rustok-product-storefront --lib
cargo test -p rustok-cart-storefront --lib
cargo test -p rustok-pricing-storefront --lib
cargo check -p rustok-product-storefront --features ssr
cargo check -p rustok-product-storefront --features hydrate
```

### Latest static handoff evidence

- Focused strict TypeScript check: zero diagnostics for Product pages (including the actual RSC
  detail route), buyer SDK/core/panel, Cart provider/core, Pricing and shared controls/auth wiring.
  Cached pinned tooling/one React declaration path was used; this is not a full app build or lint.
- Scalar Rust syntax/format idempotence: 62 scoped files; no Rust typechecking or compilation.
- Prettier idempotence: 43 scoped files; Node syntax-only parsing: 14 MJS files, including unrun
  regression sources. GraphQL syntax-only parsing: 14 actual SDK documents; no schema/runtime proof.
- Fluent syntax/duplicate-ID checks: six catalogs. Host type generation was refreshed earlier.
- Seven unique Product/Cart boundary/error-safety source guards pass. `git diff --check` passes.
- Selected Cargo/npm manifest↔lock dependency sets match structurally; existing registry versions
  and checksums were preserved, but no Cargo/npm resolver or application installation was run.

No test body, Cargo build/check/test, database, browser, mounted, WASM, CI or workflow verification
was executed. Temporary repository tooling links are removed before handoff. All release gates
above remain unpromoted.

### Step 8 — anonymous reservation prerequisite (2026-11-01; source only)

The reservation-notification continuation first corrects Inventory's unsafe quantity release:
proved anonymous pool only, original location, complete claim coverage, exact-one transactional
reductions and explicit refusal of Cart/Order/line selectors. Selected checkout continues using
durable identity. Numeric availability remains signed/global; a key is not an anonymous receipt.

See the [Inventory plan](../../rustok-inventory/docs/implementation-plan.md#anonymous-quantity-reservation-release-2026-11-01-source-only).
The prerequisite's 27 Rust/10 Node definitions remain uncompiled/unrun. The subsequent
reservation-fact continuation below wires the quantity-free Inventory family/current context and
explicit typed delivery/consumers in source. Existing `InventoryUpdated` v1 cannot represent
negative backorders; Product-owned revision/refresh-ledger facts cannot be counterfeit Inventory
publishers. Generic Index and end-to-end Search/relay/lag/restart evidence remain open. The
prerequisite itself added no schema/digest/migration/receipt or convergence claim.

### Step 8 — reservation fact/delivery continuation (2026-11-01; source only)

Inventory's quantity-free sealed fact/current-context transactional publisher, acknowledged
existing Core/Memory delivery, Iggy-first/local-ack fanout, artifact intake and explicit Search
refetch are source-wired. Identity and quantity responses use bounded checked signed arithmetic,
not saturation. Replay/zero/adoption remain publication-free; C/host/Product is not a publisher.
Search product writes/rebuilds/deletes serialize before fresh persisted-state reads, but this is
not generic Index's Inventory-owned source/revision/consumer or an owner-read/sellability API.

[Inventory plan](../../rustok-inventory/docs/implementation-plan.md#reservation-fact-delivery-continuation-2026-11-01-source-only)
and [source packet](../../rustok-inventory/contracts/evidence/reservation-events-source.json):
**34 additional Rust/10 Node definitions uncompiled/unrun**. Canonical Rust digest generation
(Cargo/rustc absent), actual SQL/relay/Iggy/cursor/restart/lag/concurrency, client/remote/deployment
and generic Index gates remain open. No Product revision/ledger refresh is fabricated.
**Step 8 is incomplete; source wiring is not runtime/readiness certification.**

### Step 8 — catalog deletion prerequisite (2026-11-01; source only)

Before an Inventory Index source can retain meaningful tombstones, canonical stock/history
must not be erased by Product deletion. Both real delete callers now use Inventory's bounded
concrete-transaction/current-tenant guard, with exact Product graph effects and existing
publication/default-SKU rules. Any reservation/shipment/return reference blocks, even zero,
deleted or terminal history; each stock counter must be zero. Missing item identity is not
absence. Root deletion refuses an empty corrupt graph or more than 256 children before cleanup.

The [owner collaboration contract](product-lifecycle-collaboration.md#catalog-deletion-retention-2026-11-01-source-only),
[Inventory plan](../../rustok-inventory/docs/implementation-plan.md#catalog-deletion-safety-2026-11-01-source-only)
and [source packet](../../rustok-inventory/contracts/evidence/catalog-deletion-source.json)
record the finite error policy, original locations/current locks, additive I026 indexes and
31 Rust/10 Node definitions, all uncompiled/unrun. HTTP/GraphQL presentation is not terminal
receipt authority: known nonretryable Validation/Conflict follows actual rollback/finalization,
whereas invariant/storage uncertainty remains unknown. Retry metadata alone cannot prove outcome.

Existing Next recovery requires real transport/browser evidence. Leptos remaining Product CRUD
continues through its generic GraphQL lifecycle gateway/redaction with non-durable retained
CRUD keys; actionable full-client recovery parity and a general retirement/disposal workflow
remain open. No destructive SKU UI was added. Inventory-owned revision, baseline, retained
tombstone, all-writer publication/source/bridge/worker and Product step 8 remain incomplete.

## Inventory quantity prerequisite (2026-11-01; source only)

The next Inventory Index trace exposed unsafe native set/adjust/bootstrap writes. Their shared
bounded quantity plan and the real Product caller are now source-wired before starting revisions.
See [collaboration](product-lifecycle-collaboration.md#quantity-writer-consolidation-2026-11-01-source-only)
and [source packet](../../rustok-inventory/contracts/evidence/quantity-writes-source.json).
Checked arithmetic/current identity-location proof/exact effects/canonical publication and typed
receipt/error preservation have 33 Rust/10 Node new focused definitions, **none executed**.
This is not a completed Inventory baseline/revision/tombstone/Index or step-8 gate; native stock
replay and full Next/Leptos actionable recovery remain open, with client code unchanged.

## Inventory source-history owner continuation (2026-11-01)

The fresh bootstrap now takes the concrete caller transaction; fresh creation, native/Product
quantity and history-preserving deletion share Inventory-owned source-history updates once an
explicit baseline is active. Missing source state is a nonterminal infrastructure/provenance
failure, never a fabricated deletion or terminal client validation. Building baseline fences
actual effects; replay/no-op/adoption/preparation do not advance. See the
[owner plan](../../rustok-inventory/docs/implementation-plan.md#inventory-source-history-continuation-2026-11-01-uncompiled).
18 Rust/8 Node definitions remain unrun. Canonical publication was pending at this handoff; the
continuation below adds that source slice. Selected Distribution bridge/current-authority generic
source, stale fence, persist-before-ACK and client recovery remain pending.

## Inventory canonical source delivery (2026-11-02; uncompiled)

Both fresh Bootstrap and both guarded deletion callers now forward current actor, not saved
metadata. Inventory changed/final-activation facts reuse retained change/baseline UUIDs on the
actual caller transaction; no Product revision proxy or second publisher. Required module
handling refuses unmatched broker-only acknowledgement while preserving Product remote-only
routes. [Owner plan](../../rustok-inventory/docs/implementation-plan.md#source-canonical-delivery-continuation-2026-11-02-uncompiled)
and [source evidence](../../rustok-inventory/contracts/evidence/source-delivery-source.json)
record 26 new Rust/10 Node definitions, all unrun. Selected authoritative Distribution source,
durable initial replay, exact min-version/stale fence/persist-before-ACK Index and full operator
client recovery remain pending. No live baseline before real handlers and operator recovery;
Cargo/digest/backend/runtime/Index/Product step-8 readiness stays unverified.

## Selected Inventory Index consumer (2026-11-02; source only)

Distribution now authors the actual native Inventory schema/source/sealed handler bridge and
Index owns durable min-version/stale-fenced persistence, original-ID initial enqueue and bounded
ModuleWork replay. Current authenticated service authority is independent of Product/event/
baseline actors; no Product revision or refresh proxy is introduced. Existing Product and remote
consumers remain selected separately. [Actual contract](../../rustok-distribution/docs/inventory-index.md)
and [source packet](../../rustok-inventory/contracts/evidence/source-index-consumer-source.json).

- [ ] Integrate failed-job retry and original-job operator recovery, then cross-client recovery.
- [ ] Compile/run focused definitions; validate current credentials/policy, SQL/concurrency/broker/
      restart/deployment and older-baseline cutover. No historical facts or checkpoint reset inferred.
- [ ] Admit full downstream Product step-8 evidence. Source/worker registration and initial pending
      enqueue are authored only; no test/build/runtime/readiness evidence is claimed here.

## Product channel visibility storage

Migration `m20261202_000050_enforce_product_channel_visibility` replaces database-side
normalization with admission of canonical metadata. Apply it in a maintenance window
before rolling out the runtime that calls its validator. The migration performs no
data rewrite. Review historical invalid or ambiguous unrestricted values against
authoritative business records. Repair confirmed restrictions through the Product
owner so the normal revision and convergence paths pick up the change. Roll runtime
code back before reverting the migration if rollback is needed.

## Historical Audit Remediation Contracts

The following remediations from the product module audit are codified in code and verified by automated guards:

- `PROD-VALID-001`: Runtime enforcement of attribute-level base rules and schema/category validation overrides across product and variant EAV writes. Verified by `scripts/verify/verify-product-attribute-validation-rules.mjs`.
- `PROD-EVENT-001`: Product lifecycle events emit typed domain events on mutation, including `ProductUnpublished` and `ProductArchived`. Verified by `scripts/verify/verify-product-lifecycle-events.mjs`.
- `PROD-IDEM-001`: Product relations and bundles operations preserve transaction boundaries and enforce idempotency. Verified by `scripts/verify/verify-product-relations-bundles-idempotency.mjs`.
- `PROD-PORT-001`: Cross-module product relations expose typed public ports without leaking private persistence entities. Verified by `scripts/verify/verify-product-relations-bundles-idempotency.mjs`.

### Product Schema Write Receipt Coverage
- all eleven mounted Product schema writes
- exact completed projection
- empty-target detached clear
- source-complete durable owner replay



- Category SEO metadata continuation: connected Product's exact-locale Category SEO copy to the shared Taxonomy SEO target via a host-registered typed reader in seo-targets. PostgreSQL reuses the existing Product owner snapshot read; SQLite has no writable SEO store. Nonblank fields independently replace the domain title/description fallback, including template inputs and Open Graph fallback, without rewriting canonical routes or domain JSON-LD. Explicit SEO overrides and generated templates retain existing precedence. Missing binding and database errors refuse rather than masquerading as cleared metadata. Source regressions cover registration and field merging; unrun. Remote provider, public lifecycle/channel admission, mounted effective metadata, media and sitemap remain open.

### Category image continuation (source only)

- Traced Product/Taxonomy/Media admission, exact tenant/owner lookup, pre-transaction public Media validation, locked Product membership recheck, and Taxonomy presentation CAS. Clear retains cover/icon/color and does not delete the Media asset. Read/replace/clear exist in the embedded owner path; mounted and remote verification remains open.
- Product Category SEO now resolves canonical cover then thumbnail via the existing selected public Media image provider, with one shared two-second budget, deduplication, exact tenant/locale/channel context and no untrusted URL fallback. Supplies Open Graph, image template fields and CollectionPage JSON-LD. Missing capability, inaccessible or invalid asset omits the image; other category scopes unchanged. Source regressions for selection and registration are unrun. Sitemap image projection remains open.
- Category image admission is not a durable Media reference hold. Unlike product_images, category presentation slots have no verified retain-before-commit/release-after-commit protocol on this path. A Media deletion between validation and write or later can leave a dangling reference. Do not claim retention coverage or automatically release unexplained holds. A separate Taxonomy-owned slot retention contract, reconciliation and tests remain necessary.

- Category Media retention boundary: published the proposed [Taxonomy Category retention ADR](../../../../DECISIONS/2026-12-15-taxonomy-category-media-retention.md) with separate assignment identities, retain/confirm-before-write, committed detachment, ABA fencing, all-writer cutover and reconciliation. No retention enforcement is activated. Shared Taxonomy Media validation now rejects nil UUIDs in either slot independently of the external validator; regression definition added, unrun. Existing image/cover references still require a retention implementation and legacy migration.

- Category retention schema preparation: additive Taxonomy migration introduces nullable image/cover assignment slots with non-nil, paired-asset and same-row distinctness checks. No backfill, active writer, hold acquisition, release event or retention claim. Rollback refuses to discard populated IDs. Existing UI and writers are unchanged; SQLite source regression exercises unpaired/nil/shared-ID rejection and separate slot IDs. PostgreSQL migration/rollback and the complete coordinated Media cutover remain unverified and pending.

- Category Media retention continuation: added the narrow Taxonomy confirmed-retain contract and Distribution adapter using one explicitly supplied MediaAssetPorts pair. Retain uses a stable assignment-scoped operation key; both returned receipt and fresh exact lookup must match tenant, asset, assignment and Taxonomy namespace. Missing, mismatched or duplicate confirmation refuses admission; errors never trigger release. Source tests cover exact confirmation and nil identity, unrun. No automatic host registration, active writer or hold acquisition on existing category commands; paired delivery admission, owner namespace authorization, transaction publication, detachment subscriber and backfill still pending.

- Category retention preparation: explicit deployment binding ties public delivery and paired asset ports; host publication requires identity equality with selected capabilities, without local fallback. No deployment seeds it automatically. A temporary Taxonomy storage fence blocks changes to populated assignment/asset pairs and deletion (including cascades), while legacy unprotected slots and unrelated metadata remain writable. The future coordinated detachment migration must replace the fence atomically with the actual writer/subscriber contract. Regression source extended; no tests or migration execution. No existing command acquires holds yet.


## Search owner-driver continuation (2026-12-16)

Product's Search source is now the only Product document writer. Search
materializes the registered `commerce` source through
`SearchProjectionDriver`; the direct Commerce SQL writer and ingestion
fallback have been removed. Product and Variant invalidation re-read current
owner facts, Product deletion is also a refetch, and Taxonomy category
create/update/delete events rebuild the Product owner scope. Product channel
repair uses the same registered source and driver. Entity deletion is serialized
with refresh/rebuild by the tenant/source transaction lock.

This is source-only progress. Cargo and PostgreSQL execution were unavailable,
so compilation, tests, existing-tenant coverage and event convergence remain
unverified. The Search query engine now reads Product category and attribute facets from
owner-projected `search_documents.facets`; clean-schema PostgreSQL verification
and tenant-wide coverage remain unproven. Do not serve the new Product facets until the bounded owner rebuild,
coverage checks and PostgreSQL query tests pass.

### Verify Product document identity before the Search cutover

Product enumerates the exact translations eligible for its current neutral
public corpus for coverage, for owner rebuild pages and before applying the
locale limit during entity refresh. Drafts,
archived or unpublished products, restricted/malformed channel visibility and
foreign translation rows do not satisfy that scope. This is deliberately not a
channel-specific rebuild or proof of all Product availability.

Search compares the current owner document key; a same-locale legacy row is
reported as orphaned and does not cover a missing current key. The coverage
fixture exercises both the merge-page boundary and replacement through the
neutral projection driver using a fixture source, without erasing other sources. This checks identity
coverage only, not fact freshness, channel admission, relay convergence or the
retired Index query paths. Base: `87ee19dae493aafbd912da0ad0664cf28199be30`.

Local verification on PostgreSQL 18.7: the Product corpus fixture passed
tenant/locale separation, pagination and withdrawal; the Search fixture passed
legacy-key replacement and preserved the other sources. The PostgreSQL Search
ranked-pagination fixture also passed. `cargo check --locked -p rustok-product -p rustok-search`
and both crate library suites passed (340 Product and 108 Search tests before
the separate three PostgreSQL tests). Also verified that the Product module
toggle addresses the `commerce` storage source but the Commerce module toggle
does not. The existing whole-tree Search UI source guard still flags frontend
markers outside this checkpoint. No mounted application or live relay/restart
test was run; tenant-wide deployment and query cutover remain open.

The current ranked Search attribute contract now excludes Variant axis terms
from Product-level filters, automatic facets and sorting. Projected axis terms
retain Variant UUID and remain available for the separately scoped same-SKU
query contract. The Search SQL guard rejects both retired Index tables.

On base `c4b17dbb4d`, the Distribution PostgreSQL 18.7 fixture exercised the
registered Product source with native Taxonomy, Pricing and Inventory. An
18-copy bounded rebuild (including more than one page for one Product) matched
the incremental refresh after reassigning an existing SKU. Repeated and
out-of-order notifications did not restore its old tuple; withdrawal removed
the document and delayed deletion after republication refetched it. Category
filtering, numeric range/sort, pagination and Product-level facets passed on
a schema without either retired Index table. The fixture uses direct listener
delivery and seeded catalog data, not production rows, a mounted host, a real
relay/restart or a deploy/backfill. A separate ranked same-SKU contract
and per-channel coverage remain open.

The existing Index same-Variant fixture separately verifies that a stale
linked SKU blocks even a matching current sibling from certifying a complete
result until replay restores full coverage. Local checks on this base:
340 Product and 112 Search unit tests, three opt-in PostgreSQL crate tests,
both Distribution PostgreSQL scenarios, and 17 Search boundary verifier tests.
The whole-repository UI source guard still reports pre-existing frontend
markers. No mounted UI or production database was exercised.

### Ranked Search same-SKU predicate

The internal PostgreSQL Search path now combines root attributes with a
separate Variant selection: OR within an axis, AND across axes on one
actual SKU. Product resolves the current dictionary and the eligible
primary categories in the same read snapshot used by Search. The neutral
corpus and admitted Product IDs are explicit; the query does not take
authority from projected labels. This does not activate any GraphQL,
native, REST or browser route. Axis facets (including self-exclusion),
per-channel admission, qualifying SKU price/stock and live-tuple freshness
remain outstanding integration gates.

Local PostgreSQL 18.7 evidence: Red/Small matched; Red/Large and an
unassigned Green did not. Red-or-Blue counted one Product before
pagination, including duplicate choices. The test also covers same-code
root color, typo fallback, denial and unsupported channel selection,
an unknown option, effective category withdrawal without reindex,
and duplicate/late Variant delivery. Passed 453 crate unit tests and
five separately run PostgreSQL tests. No public API or UI implementation
was enabled or verified in this checkpoint.

### Ranked Search axis facets

The embedded Search result computes each requested SKU facet separately from
Product fields, including when no fully filtered result matches. It drops
only that axis's choices and counts one Product for a bucket when an eligible
SKU supplies the bucket option and every retained axis. Product validates
current dictionary options and category rules in the ranked read snapshot;
the projection remains the source of the actual SKU tuples. Public
transports, channel-specific admission, tuple freshness on deployed tenants,
and SKU price and stock qualification remain open.

Verified locally on PostgreSQL 18.7: impossible Red/Large returns no
hits but independently offers Blue for Color and Small for Size. The
ordinary Product-color filter remains in force. Repeated SKU sizes
count the Product once even on an empty page, forbidden audience scopes
contribute nothing, and live category revocation removes only the
forbidden facet without a reindex. Passed 454 Product/Search unit tests,
five separately run PostgreSQL tests, and 17 Search UI boundary fixtures.
No production database or mounted UI was used.

### Ranked Search: current Product and SKU evidence

Before ranking a bounded authorized neutral cohort, compare each eligible
Product's exact-locale document, category and publication timestamps,
complete SKU membership/revisions, and actual assignments for the currently
eligible requested axes to the owner snapshot. Treat revoked visibility as
absence before counting and stale/missing evidence as an error, not zero
matches. This includes a category policy grant that does not increment SKU
revisions. Named-channel Product reads still require a host-admitted
channel; their stock and base-price facts are not ranked Search filters.
No public endpoints or deployed-tenant coverage are certified by this step.

Isolated PostgreSQL 18.7 evidence: a replaced SKU is rejected before
its refresh and usable after replay; a missing visible Product document
fails the request instead of lowering the count. Regranting an axis without
an SKU revision bump also requires the missing projected pair to be rebuilt.
A Product restricted to named channels is withdrawn from neutral Search
before any event. Real Product/Inventory owner reads return positive stock
on alpha and none on beta for the same SKU, and a later Product-level beta
withdrawal makes its beta witness absent. Ranked named-channel queries
remain unsupported; the test does not stand in for Channel audience
authorization, mounted transport parity or deployed inventory replay.

This pass ran 454 Product/Search unit tests, five PostgreSQL tests
(including the embedded Search and linked Index scenarios), and 17 Search
UI boundary fixtures. No mounted UI or production database was exercised.

### Ranked Search: Channel admission in the same snapshot

Channel now exposes an embedded public module read on a caller-owned PostgreSQL
transaction. It uses the existing owner rule: exact request ID/slug in the
tenant, an active Channel, and no explicit module denial. The caller still
supplies trusted request selectors, the effective tenant module policy, and a
bounded service context. A matching index identity or the Product allowlist
alone is not public admission.

The Distribution fixture pins a Product snapshot before a separate connection
withdraws Commerce on alpha. Channel and SKU stock observations in the pinned
snapshot remain consistent; a new snapshot sees the denial. Separate cases
cover an inactive Channel, mismatched ID/slug, foreign tenant, missing service
claim and no deadline. This does not add channel-scoped ranked documents,
enable a named-channel Search request, or change any public transport. Next:
prove channel/locale document identity, coverage and withdrawal, then qualify
stock and selected prices on the same SKU before counting or paging.

Local verification: 101 Channel unit tests, both focused Distribution tests on
isolated PostgreSQL 18.7, and 17 Search UI boundary verifier fixtures passed.
The fixture is embedded; no production data or mounted clients were used.

### Ranked Search: exact named-channel and locale copies

An embedded owner operation now builds one internal Search copy from the
admitted tenant, Product, active Channel UUID and exact canonical locale.
It checks the live Channel binding using the Product read snapshot and does
not substitute a different Channel or a fallback translation. The key
contains the tenant, Product, Channel UUID and locale; a Channel rename does
not change identity. Root content and per-SKU axis, Inventory and base Pricing
facts come from the existing Product-owned projection, with the named Channel
passed to the commerce owners. Provider failure is an error, not an absent copy.

These copies are deliberately non-public and are not returned by the registered
neutral rebuild or refresh source. The ordinary Search writer refuses them.
Bounded named-channel persistence, completeness across pages, invalidation and
revocation in storage, effective price/stock predicates, and public transport
parity still require separate evidence before activation.

Local PostgreSQL 18.7 evidence: alpha and beta each produced distinct English and
French copies of the same Product. The same SKU had stock and a USD 19 channel
base price on alpha, but no stock and the USD 25 neutral base-price fallback on
beta. An absent exact translation, withdrawn Channel binding, foreign tenant,
mismatched selectors and withdrawn Product visibility produced no named copy.
Neutral rebuild retained 18 expected documents and wrote no named ones. Passed
454 Product/Search unit tests, five PostgreSQL tests and 17 Search UI guard
fixtures. No mounted UI, persisted named corpus or production rows were tested.

### Ranked Search: embedded named cohort storage

The selected embedded Product and Channel providers can reindex an explicit
cohort of up to 16 unique Product IDs in one tenant, Channel UUID and language.
Search stores the copies in its own PostgreSQL-only tables, separate from
ordinary documents. No data migration infers channel coverage from the neutral
corpus. The host is still responsible for admitting the cohort, tenant policy,
exact Channel and locale; no remote-provider, event or public route is selected.

One repeatable-read transaction covers owner reads and the whole replacement.
The scope fence outlives the last copy: a concurrent stale writer must fail
serialization before loading the owner and retry from a new snapshot. A
definitive absence removes only the requested Product/Channel/locale/slug
copy. A stale slug cannot remove a copy written after a Channel rename, and a
dependency failure preserves the entire prior batch. The fence generation is
not a coverage watermark and must not be used to authorize serving.

This is bounded reindex and cleanup, not an automatic channel-wide rebuild or
absence certificate for Products not in the cohort. Durable event fanout,
enumerating a complete named corpus, reconciling old slugs, stock and effective
price qualification, and public delivery remain open.

Local PostgreSQL 18.7 evidence: four alpha/beta English/French copies persisted
independently. Replays did not duplicate copies; channel and Product withdrawals
removed only the reindexed copy. An obsolete slug preserved the copy written
with the current slug. An owner failure rolled back an earlier deletion in
the same batch. A contender waiting on the scope fence failed with PostgreSQL
serialization before reading the Product owner; a fresh retry succeeded.
A neutral rebuild left named storage intact and did not import its copies.
Passed 454 Product/Search unit tests, five PostgreSQL tests, 17 Search boundary
fixtures and the Search writer and multilingual source verifiers.

### Ranked Search: full named scope rebuild and event refresh

The embedded Distribution composition can atomically replace one authorized
tenant/Channel UUID/locale. Product enumerates active, published exact-locale
candidates by UUID in pages of 16. Channel admission is required before a
scope can be cleared, including an empty scope, and every projected copy
still uses live owner policy. A bad page or provider error rolls back the
replacement and enrollment. A successful rebuild enrolls this exact scope
for events; old bounded batches do not implicitly enroll it.

Search registers the optional listener only when the host explicitly supplies
the embedded Distribution binding. It pages through enrolled scopes and
refreshes from current owners on Product and Variant lifecycle events and
root price/inventory notifications. It does not trust old event payloads even
for deletion. Failure leaves the delivery unsuccessful for retry. Copies
remain private, and no existing serving route or default deployment changes.

First-enrollment catch-up under concurrent writes, durable relay/restart
evidence, tenant locale/channel and schema-wide invalidation, equivalence
for every sealed commerce contract and effective same-SKU price/stock
ranking remain open. A completed rebuild certifies its snapshot, not
current public authorization or continuous whole-corpus coverage.

Local PostgreSQL 18.7 evidence: a Beta/English rebuild persisted 19 Products
across two owner pages; a second-page failure kept all 19, and successful
rebuild removed a deleted exact translation. A wrongly scoped rebuild did
not replace the corpus. The selected Search listener refreshed enrolled
English/French copies and replayed update/deletion in both orders without
restoring a withdrawn Product. Unenrolled channel copies were untouched.
This was direct local listener delivery, not evidence from a production
relay or a mounted storefront.

### Ranked Search: durable Product withdrawal and republication

Local PostgreSQL evidence now runs the actual Product owner commands through
the durable Outbox and the selected acknowledged Search listener. A repeated
withdrawal writes one `product.unpublished` event. If the receiver is stopped,
the relay leaves that event pending, increments its retry count and schedules
another attempt; both stored copies stay intact. Ranked reads already exclude
the withdrawn Product using current owner state.

Fresh relay and listener instances deliver the same pending row and remove
the English and French copies. Republication writes one `product.published`
event even when retried; until delivery, ranked reads refuse missing coverage
instead of returning a partial result. Acknowledged delivery restores both
locales, and replaying the actual earlier withdrawal envelope does not remove
either current copy or repopulate the deleted Beta scope.

This covers local PostgreSQL delivery and runtime recreation for these two
Product lifecycle transitions. It does not establish broker or separate-process
crash recovery, schema/locale-wide invalidation, or readiness of public serving.

### Ranked Search: durable Inventory stock correction

The PostgreSQL regression now uses the Inventory owner's actual quantity
command and Outbox rather than a direct SQL change followed by manual
reindexing for the Alpha stockout. Setting the saved default level from
5 to 0 while the receiver is stopped records one `inventory.updated`
event even when the command is repeated. Product and SKU revisions do
not change. Both stored copies still show stock, but exact ranked reads
refuse those stale copies until the new listener and relay deliver the
pending row. Delivery updates both English and French copies; the
in-stock result and its SKU facet disappear, while the stock-independent
query still finds the product.

Restocking to 7 and replaying the original stockout envelope preserves
the live stock, exact ranked result, and facet. The deleted Beta corpus
stays empty. This is local PostgreSQL evidence for the root Inventory
quantity event and the opt-in named Search listener; reservation,
location-policy propagation, and broker restart are separate boundaries.

### Ranked Search: durable channel base-price correction

The PostgreSQL regression changes Alpha's base price through the actual
Pricing owner command while the Search receiver is stopped. A write with
unavailable publication leaves the previous price visible. A successful
USD 19 → 31 write leaves a pending `price.updated` event and old copies
in both locales; exact ranked reads reject them before counts or facets.
A recreated relay and listener deliver the event and update both copies.
The red in-stock SKU no longer qualifies for a USD 19 ceiling and cannot
borrow the unstocked blue SKU's lower price.

A second write lowers the red SKU to USD 17. Replaying the original
increase leaves the new price and matching result/facet intact. The
unscoped USD 25 price and Product/SKU revisions do not change; the deleted
Beta corpus stays empty. These are local Outbox and exact ranked-read
checks, not mounted storefront or external broker evidence.

### Ranked Search: durable SKU axis replacement

The PostgreSQL regression changes the stocked red SKU from Small to Large
through the Product owner command with its current Variant revision.
A write using the former revision is rejected. While the receiver is stopped,
both locale copies retain Small and exact ranked Search rejects their stale
coverage. A recreated local relay and listener acknowledge the pending
`variant.updated` row and replace the terms in both copies. The red/Small
filter then has no matches and the size facet offers Large; red/Large
finds the same priced and stocked SKU.

Changing the SKU back to Small and replaying the original move preserves
the current terms, result and facet. The deleted Beta scope stays empty.
This verifies local Outbox delivery for Variant axis updates, not schema-wide
reconfiguration, external broker recovery, or public serving.

### Ranked Search: Channel owner lifecycle deliveries

The opt-in Search listener consumes sealed SalesChannel refresh notifications.
For each previously enrolled exact locale of that tenant and Channel UUID,
it rechecks the live Channel or retained deletion at or above the committed
revision under the Search scope fence. A behind or absent owner observation
is retryable, never a reason to clear valid copies. An inactive, disallowed,
or deleted Channel with revision evidence clears the scope. Enrollment is
kept so later activation rebuilds it. On a current admitted route the same
snapshot rebuilds the scope and replaces old-slug copies. Product event
refresh rereads the enrolled slug while holding the same fence.

The slug remains immutable in public Channel commands. A stored-route repair
does not rewrite Product allowlists or Pricing and Inventory settings. This
handles the existing sealed Channel notification. The projection is still
private and opt-in. First enrollment catch-up,
schema/locale-wide invalidation and public ranked coverage remain separate.

Local PostgreSQL 18.7 evidence: real Channel commands wrote lifecycle events
to Outbox; acknowledged delivery cleared and rebuilt the private Beta corpus
through a recreated relay. An event above the committed revision was refused
without changing any copies. A stored-route correction rebuilt the eligible
copy under the current slug without changing Product allowlists. Deletion
cleared the scope, and late events did not restore it or affect Alpha.

### Ranked Search: Commerce binding admission

With the selected durable Channel writer, a change to the local Commerce allow/deny
policy advances the Channel revision and writes the existing sealed refresh in
the same transaction. An omitted binding and an enabled binding both defer to
the tenant; settings-only edits, repeated writes, and other module bindings do
not publish a refresh. The REST and native admin mutation adapters both use the
host-selected writer. A publish error rolls back the binding and revision.

The private listener rereads the committed policy and clears or rebuilds the
enrolled locale scopes for just that Channel. It does not infer eligibility from
event contents. Locale and schema-wide invalidation and public ranked delivery remain open.

Local PostgreSQL 18.7 evidence: disabling Commerce removed Beta's documents
without touching Alpha; removing the disabled binding rebuilt Beta after
recreating the relay. Replay reread current policy in both directions. Exact
replays, stale expectations, settings-only edits, an explicit enabled binding,
and unrelated bindings emitted no new refresh. Forced publisher failure
rolled back the disable and removal. The ordinary SalesChannel Index also
accepted the new revisions without deleting the Channel.

### Ranked Search: the first enrolled snapshot

For supported committed Product and Channel events, the Search-owned tenant
fence orders the fanout scan against an explicit full rebuild's PostgreSQL
snapshot. If the rebuild is first, the event waits for enrollment, then
refreshes that scope from current owners. If the event write wins after the
rebuild acquired an older snapshot, the rebuild fails serialization before
owner reads and must retry. A later fresh rebuild already includes the owner
change, even if the event fanout previously saw no enrolled scope.

The event releases the tenant fence before per-scope writes. Bounded batches
still do not enroll anything. This is a guarantee for available subscribed
deliveries, not a repair for missing notifications or a public freshness
certificate. No history is backfilled; schema-wide invalidation and public
ranking still require their own contracts.

Local PostgreSQL 18.7 evidence used separate connections and observed the actual
blocking backend in both orders. A Product withdrawal committed while its first
French copy was being rebuilt; delivery waited, then removed the stale copy.
When the event fence won instead, the older rebuild failed with SQLSTATE 40001
before projecting any Product, and a fresh authorized retry succeeded.

### Ranked Search: an exact, bounded named cohort

The embedded Distribution query requires an enrolled channel UUID/slug and
exact locale, host-admitted Product IDs (at most 16), and live Channel,
Product, Pricing and Inventory reads in the ranked PostgreSQL snapshot.
Search compares each still-eligible owner's complete named document with
its private indexed copy. Missing or stale owner facts fail the query
instead of undercounting, including a stock change with no Product revision.

The price filter is inclusive in one explicit currency's minor units and
uses channel-selected catalog base prices. Only one actual SKU can meet
all requested axes, the price interval and positive channel inventory.
Backorder is not in-stock. Axis facets remove only their own choices and
keep the other axes and SKU commerce filters. Counts precede pagination.
Ordinary Search, serving routes and clients remain unchanged.

There is no whole-channel serving certificate here. The next checkpoint
describes the separate contextual price mode; the base mode is unchanged.

Local PostgreSQL 18.7: Alpha's USD 19 red SKU qualified with stock; its USD
10 blue SKU did not borrow that stock. Beta used its own USD 25 fallback.
Two eligible SKUs still counted as one Product; pagination preserved totals
and facet buckets. An Inventory-only change refused stale ranked results
until refresh, and live Channel denial refused an otherwise present copy.
The pre-existing neutral same-SKU PostgreSQL scenario passed separately.

### Ranked Search: live contextual prices

The private named query can explicitly select effective prices instead of
base prices. Distribution requests one bounded, deadline-limited Pricing
owner batch in the same read-only PostgreSQL snapshot. It uses the same
quantity-tier, selected-list override and percentage-rule resolver as
ordinary quotes. The host must authorize any selected price list for the
audience; Pricing also checks the tenant, channel and active window.
Absent prices remain absent and invalid quotes fail; no implicit base-mode
fallback is allowed on error. The contextual amounts are not stored in
Search or returned as checkout quotes. Search only receives the SKU IDs
eligible by price and stock, then intersects those with the axes before
counts, facets and paging.

The embedded contract supports explicit currency, trusted Channel scope,
quantity, an optional authorized price list and an optional host-admitted
Region. Region ownership and currency are checked in the same snapshot;
Pricing may select a valid price row without Region scope. General promotion
stacking and public routes are not enabled here.

Local PostgreSQL 18.7 evidence: USD 19 became USD 9.50 under a 50% list;
the explicit quantity-three USD 7 override won without stacking. The
cheaper unstocked SKU did not borrow stock. A rule change was visible in
new ranked reads without reindexing and left a held snapshot unchanged.
The deadline, channel mismatch and expired-list refusals passed. The
neutral same-SKU PostgreSQL scenario and all 10 Pricing read-port tests
also passed.

Regional PostgreSQL evidence: named Search and the ordinary Pricing read
port both selected the USD 14 row for the requested Region instead of the
USD 19 channel price or the USD 3 row for another Region. Removing the
regional row immediately allowed the USD 19 unscoped row without dropping
the Region from the quote context or reindexing. The same-SKU stock and
axis checks and the pre-pagination facet count still held. A Region
currency change affected new reads but not a held repeatable-read snapshot;
missing, foreign-tenant and wrong-currency Regions were refused.

### Ranked Search: bounded complete-scope reads

The private complete-scope mode takes no Product IDs from the caller. It
walks Product's exact-locale candidate pages in the same repeatable-read
transaction as Channel admission, Search freshness checks and ranking.
It checks up to 100 Product witnesses at a time, verifies and releases
that batch's Search document bodies, then ranks once across the admitted
union. Counts, facets and paging are global, not merged from ranked pages.
Pricing quotes bounded SKU batches at the same transaction timestamp.
The 16-ID cohort mode is unchanged and only counts its own admitted IDs.

The whole request refuses scopes over 512 candidates (before visibility
filtering) or 4,096 admitted SKUs. Existing per-owner and quote limits and
the request deadline still apply. Missing or stale copies fail the whole
query, even after earlier batches were verified.

PostgreSQL 18.7 verified 115 admitted Products: 113 text matches across
the union, and a unique USD 3 SKU with a Red facet in the second witness
batch. A subsequent stale copy in that batch refused the entire query;
a 513-candidate scope likewise returned an error rather than a partial page.

Public serving and mounted storefront verification are still pending.
Owner validation still scales with the visible corpus, so this bounded
path is not the production latency proof for larger scopes.

#### Local load probe (2026-12-17)

The ignored Distribution test `named_product_search_local_load` uses the
actual named ranked path in an isolated PostgreSQL 18.7 database. It
enrolls 512 Products (one SKU for each load-filler Product), warms four
separate query connections, and checks 510 matches and the exact Red
facet on every measured request. It uses the local Cargo test profile,
text ranking and an axis facet, without an effective-price filter.

- One concurrent request, 3 samples: 2,430 / 2,443 / 2,512 ms
  (minimum / median / maximum; median is the upper middle sample).
- Four concurrent requests, 12 samples: 3,459 / 3,623 / 3,814 ms.
- Exactly 7 calls to the Channel public-module transaction port per
  request: one before enumeration and one for each of six Product
  batches. Product reuses the Channel decision only in the same
  snapshot and still verifies each Search copy against live owner facts.

Run only against a disposable database with
`RUSTOK_INDEX_TEST_DATABASE_URL` set:
`cargo test --locked -p rustok-distribution --features mod-product,mod-pricing,mod-inventory,mod-region --test product_linked_target_availability_equivalence_postgres named_product_search_local_load -- --ignored --nocapture`

#### Product freshness batching

The same Product projector now loads tenant-scoped published roots, exact
translations, configured axes, SKU rows and localized option assignments in
bounded batches. Per-Product axis and SKU limits still apply. Keep live
pricing, stock, category and document freshness checks in the same
repeatable-read transaction; the ranking path still rejects a stale
document rather than silently undercounting it.

Re-running the same local PostgreSQL probe on 512 Products gave
1,727 / 1,770 / 2,041 ms at concurrency 1 and
2,384 / 2,565 / 2,663 ms at concurrency 4 (minimum / median / maximum).
The query still returned 510 matches, the same exact facet and seven
Channel checks. The named lifecycle/staleness and neutral same-SKU
PostgreSQL regressions also passed. These are local test profile results
without an effective-price filter, not a production latency target.
Public routing stays disabled.

#### Channel inventory batching

Product reads the admitted SKU set through the existing Inventory owner
port in groups of up to 256, within the shared PostgreSQL snapshot. It
rejects foreign SKU responses and assigns each returned quantity only to
its SKU. Absent evidence stays absent, and stock cannot be borrowed from
another channel or SKU. The ranked path still checks the complete stored
document for freshness before counting or paging.

The PostgreSQL catalog scenario verified the only affordable in-stock
SKU in the second Product batch. When Beta stock went to zero while the
same SKU still had Alpha stock, Search refused the stale copy. After
refresh, the in-stock filter returned no matches; price-only still
returned one. The neutral axis regression also passed.

The same 512-Product local probe measured 1,111 / 1,156 / 1,219 ms for
one concurrent request and 1,447 / 1,635 / 1,754 ms for four concurrent
requests (minimum / median / maximum). It retained the same hit count,
facet and seven Channel reads. This is the test profile without an
effective-price filter; no production or mounted storefront guarantee.

#### Channel base prices and direct category batching

The Product projector now reads channel base prices through Pricing in groups
of up to 256 SKU/parent pairs. Pricing rechecks each pair in the same tenant
and transaction, resolves the channel once per group, and enforces its read
limits without letting one SKU borrow another's budget. Exact-channel rows
still shadow a neutral row only for the same SKU and currency. An unrelated
SKU, ambiguous selected price or failed owner read is not treated as absence.
Existing in-process providers can use the bounded single-Product fallback.
Effective price quotes remain a separate operation.

Product now loads direct categories for the entire admitted batch with the
existing per-Product limit + 1, then reuses the Taxonomy ancestor proof only
for identical direct category sets inside that same snapshot. Primary mirror,
virtual, hidden and foreign categories do not create direct membership.
Category overflow still refuses the batch. Neither public routing nor storefront
behavior is changed.

PostgreSQL evidence: a changed second-batch SKU price made the old copy
unusable. After refresh, Beta USD 4 replaced neutral USD 3, while neutral EUR 5
still matched. Pricing rejected a SKU paired with the wrong Product. Adding
one navigation assignment made only the intended Product join the category
results after refresh; the exact count was two. The neutral per-SKU axis
regression and all 17 Search UI boundary checks passed.

The same 512-Product local load probe retained 510 hits, the exact Red facet
and seven Channel checks. It measured 1,053 / 1,100 / 1,150 ms at concurrency 1
and 1,179 / 1,482 / 1,556 ms at concurrency 4 (minimum / median / maximum).
These are local test profile timings, not a production target and not a probe
with effective-price filtering.


#### Localized Product attribute batching

Search now reads live Product attribute rows in groups of up to 16 Products.
It loads facet labels, localized text and option labels by admitted identities
in bounded queries over the same snapshot. The existing limits (1,000 root
rows and 10,000 option rows) still apply independently to each Product; an
overflow refuses the read instead of returning a partial document. Storefront display and
variant axes keep their separate contracts. See the category form
optimization below for the current Search read path.

PostgreSQL evidence: two Products used one localized definition but retained
their own text and the shared facet label. Updating just one English
translation caused Search to refuse its stale copy until refreshed; the other
Product retained its value. The neutral same-SKU scenario, two boundary
verifiers and all 17 Search UI boundary checks also passed.

The same 512-Product, attribute-light local probe retained 510 hits, the Red
facet and seven Channel checks. It measured 1,019 / 1,118 / 1,169 ms at
concurrency 1 and 1,164 / 1,417 / 1,527 ms at concurrency 4 (minimum / median /
maximum). These timings are broadly comparable to the previous baseline and
do not characterize an attribute-heavy catalog, effective-price filtering or
production traffic. Public routing remains disabled.

#### Dense catalog and quantity-aware price probe

`named_product_search_dense_effective_price_load` runs on a disposable
PostgreSQL database with 512 candidates. It gives 493 Products 24 root
attributes each (12 translated text and 12 localized selects), including 64
Products with a primary category and effective form. It exercises the same
named Search serving code with two filters on the same fixture: base USD
price up to $25, and effective Beta price exactly $12 at quantity 3. Their
eligible Product IDs are deliberately identical. An Alpha-only tier at the
same price must not add Beta hits; quantity 1 must return no hits.

The probe checks 248 exact matches, the same first and last ranked pages,
a Red SKU facet count of one, and a localized Product facet with 124 and
123 hits in two buckets. Every measured request checks exact totals and
facets and makes seven live Channel calls. It warms four separate connections,
then takes 3 samples at concurrency 1 and 12 at concurrency 4 per filter.
It runs ANALYZE on the test tables after population and reports projection
rebuild separately, outside query timing. These are local test-profile
measurements, not a public service latency objective. No checkout, tax, or
external promotion stack is included.

With `RUSTOK_INDEX_TEST_DATABASE_URL` pointing to an isolated test database:

```sh
cargo test --locked -p rustok-distribution \
  --features mod-product,mod-pricing,mod-inventory,mod-region \
  --test product_linked_target_availability_equivalence_postgres \
  named_product_search_dense_effective_price_load -- --ignored --exact --nocapture
```

Measured after ANALYZE, in milliseconds (minimum / median / maximum):

| Filter | One request at a time | Four concurrent requests |
| --- | ---: | ---: |
| Channel base price | 1,851 / 1,872 / 1,982 | 2,860 / 3,535 / 3,849 |
| Effective Beta price, quantity 3 | 1,710 / 1,903 / 2,258 | 2,813 / 3,152 / 3,564 |

The full rebuild took 5,814 ms. The similar single-request medians do not
show a clear quote overhead in this sample, and the difference at four
concurrent requests is not evidence that quotes accelerate Search. The
next measurement should break out owner verification and PostgreSQL
ranking/facet work before choosing an optimization or enabling a public
route. Public serving stays off.

#### Where the dense search spends time

Reused the same fixture with per-request phase profiling. Median wall time
in milliseconds for the effective Beta filter:

| Phase | One request | Four concurrent requests |
| --- | ---: | ---: |
| End to end (within Search) | 2,570 | 4,471 |
| Live owner work | 1,285 | 2,415 |
| ↳ Product document projection | 1,205 | 2,256 |
| ↳ Effective Pricing quote | 31 | 47 |
| Stored-copy verification | 674 | 1,119 |
| Ranked SQL and result assembly | 459 | 651 |
| ↳ Count and result page | 118 | 191 |
| ↳ Entity/status/module and root attribute facets | 299 | 356 |
| ↳ SKU-axis facets | 37 | 47 |

The base-price control likewise spent 1,349 / 2,399 ms in Product projection
and 652 / 1,114 ms in stored-copy verification at concurrency 1 / 4. The
medians are independent and the nested stages must not be added to their
parents. The two totals are from this instrumented local run, not a speed
comparison to the previous uninstrumented sample.

Prioritize current Product document projection, starting with measuring
or removing repeated effective-form loading. Check the cost of transferring
and decoding stored copies next. Preserve exact document freshness and
transaction-bound owner reads; the measurements do not justify weakening
either invariant. Do not optimize the quote or enable public Search based
on this probe.


#### Reuse category forms within a Product witness batch

Search loads the Product schema and Taxonomy hierarchy inputs lazily, once
per bounded Product projection batch in the same read-only transaction.
It uses the canonical resolver and hydrates binding validation for distinct
primary categories, then reuses only the resolved category form across
attribute chunks. No form, category maps or decisions survive the caller's
snapshot. The owner still rejects invalid hierarchy, invalid rules, and
bindings that reference missing or archived attribute definitions.

The effective form's detached-value report depends on a Product's existing
values; Search does not read or reuse that report. Instead it applies the
category's live bindings to each Product's own bounded value rows and
localized value IDs. Unbound or disabled attributes cannot join the result
via a neighbor. The admin and storefront detail form still resolve for a
single Product, including its detached-value report.


PostgreSQL verified three separately localized values (Satin, Brushed and
Gloss) in one category and suppressed the unbound attribute found on only one
Product. Removing the category's filter permission invalidated the stored
copies. After refresh, none of those Products exposed the attribute or its
facet; the category retained its exact three results.

On the same profiled 512-Product fixture with the effective Beta filter,
the medians were 637 / 1,075 ms for Product projection and 1,511 / 2,373 ms
for the full request at concurrency 1 / 4. The previous profiled run measured
1,205 / 2,256 ms and 2,571 / 4,471 ms respectively. Unchanged phases also
ran faster in this sample, so the difference is not an isolated measure of
form resolution or a production guarantee. The dense load still returned
248 exact matches and the same localized and SKU facets. Public serving
stays disabled; stored-copy verification remains exact.

#### Exact stored-copy comparison without rebuilding JSON trees

Search consumes each owner witness and moves its existing JSON payload and
facets into the document used for full equality. Missing or mutated copies
still fail before any page or aggregate is returned; no read predicate,
persisted format, snapshot, or candidate limit changes.

In consecutive local PostgreSQL 18.7 runs of the 512-Product dense probe
with the effective price filter, the after/before comparison was:

| Median, ms | 1 request, before → after | 4 concurrent requests, before → after |
| --- | ---: | ---: |
| Copy retrieval | 91 → 70 | 187 → 149 |
| Rust decode, identity and comparison | 388 → 212 | 558 → 363 |
| Full freshness phase | 491 → 283 | 759 → 493 |
| Full request | 1,698 → 1,076 | 2,677 → 1,882 |

Both runs preserved the exact 248 eligible results, first and last pages,
localized root buckets and SKU facet. Unchanged phases also ran faster,
so the end-to-end difference is not attributed solely to this change and
does not certify production latency. Before public serving, the rollout
still needs an explicit policy for catalogs beyond the bounded read budget
and mounted Next and Leptos evidence.

#### Budget named Search by the visible Channel/locale scope

Product now applies its canonical Channel visibility predicate to the
published, exact-locale owner IDs **before** seek paging in a complete named
Search read. A large tenant catalog can still be searched exactly when its
selected Channel/locale has at most 512 visible Products. Products restricted
to other Channels no longer spend that budget. Rebuild and lifecycle maintenance
keep the unfiltered candidate walk and their existing per-copy checks.

Search requires every enumerated visible ID to have a live witness in the
same transaction, and still compares each stored copy before ranking. A newly
granted Product whose copy is absent causes a refresh error. A withdrawn
Product is excluded immediately, even if a former copy still exists. Cohorts
retain their separate semantics. A scope with more than 512 **visible**
Products still refuses the whole query; the 4,096-SKU limit and deadline
are unchanged. There is no public route or partial-count fallback.

PostgreSQL verified a 513-Product tenant with 494 Alpha-only Products:
Beta returned its exact match and Red facet. Granting one Product to Beta
failed until its missing copy was refreshed; the two matches then appeared on
separate pages with an unchanged global facet. Revocation hid it before
refresh. Making all 513 Products visible on Beta returned the budget error
rather than a partial result.

The dense 512-visible-Product probe still returned 248 exact effective-price
matches, including the first and last pages and both facet types. Local
medians were 1.57 s (one request) and 2.55 s (four concurrent requests).
Unchanged phases also took longer than in the preceding run; this was an
acceptance run for exact coverage, not a controlled latency comparison.

#### Opt-in extended exact scope

The trusted embedded caller can select `ExtendedCompleteScope` for up to
1,024 visible Products in one Channel/locale. The ordinary bounded mode
still refuses above 512; this is not a public query option or an automatic
fallback. The same 4,096-SKU limit, deadline, Channel checks, complete live
witness coverage, and exact document comparison apply in either mode.
Above the selected budget, the engine refuses before ranking and returns
no partial totals or facets.

Ranked owner enumeration now seeks up to 100 IDs per page rather than 16,
aligned with the existing witness batch. These pages carry only IDs; the
transaction, ordered seek, same-SKU predicates, single global ranking step,
and 16-ID maintenance page are unchanged.

The PostgreSQL regression exercised all 1,024 visible candidates:
1,006 text matches, a distinct first and last page, and an unchanged global
Red SKU facet. A quantity-three Beta price matched the only SKU in the last
witness batch; quantity one did not match. Removing that batch's last stored
copy made the entire query fail before ranking. Candidate 1,025 triggered
the budget error, including with earlier valid pages. The public serving and
release-profile load gates remain open.

The 512-Product dense effective-price control still found 248 exact matches.
Compared with the previous local debug run, median candidate enumeration
(including transaction start) was 12 / 14 ms instead of 53 / 68 ms, at
concurrency 1 / 4. Entire requests measured 1.47 / 2.57 s instead of
1.57 / 2.55 s, so the enumeration gain is not an end-to-end latency claim.

#### Release load evidence for the extended scope

The isolated PostgreSQL 18.7 probe
`named_product_search_extended_dense_effective_price_load` passed in the
optimized Cargo release profile on a local Intel Core i7-8750H. The
1,024-Product scope includes 1,005 fillers with 24 attributes each
(12 localized in English and French and 12 selects); 128 fillers use the
primary category form. The control uses base prices; the second query
uses the effective Beta price for quantity three. Both returned the
same 504 exact matches and first and last pages, with 252 / 251 in the
two localized option buckets and 1 in the Red SKU bucket. Quantity one
did not qualify for the tier. Every measured request validated the
result and made 12 Channel checks (one preflight plus 11 witness batches).

Local request latency (ms, 20 warmed samples per condition; median uses
the upper middle, p95 is nearest-rank):

| Price filter | Concurrent requests | p50 | p95 |
| --- | ---: | ---: | ---: |
| Base | 1 | 1,905 | 2,045 |
| Base | 4 | 3,255 | 3,467 |
| Effective, quantity 3 | 1 | 1,892 | 1,983 |
| Effective, quantity 3 | 4 | 3,179 | 3,298 |

The separate 512-Product dense control also passed in release, with 248
exact matches and effective-price medians of 886 ms (one request) and
1,617 ms (four). Its 3 / 12 samples do not establish a comparable p95.
On the 1,024-Product effective-price probe, median live owner work was
801 / 1,567 ms and freshness verification 520 / 888 ms, versus
553 / 672 ms for ranking and its counts/facets; the Pricing quote itself
was 19 / 31 ms within owner work. These are independently computed wall
time medians, not additive percentile components.

Both runs used the internal Distribution entry point, without HTTP,
browser or public-route traffic. They establish exactness for this local
fixture, not a production SLO. Before a public pilot, prioritize reducing
per-query reconstruction and full copy verification without losing current
owner authority or proving completeness from the index alone.

#### Avoid repeated dictionary reads and JSON conversions

Within a bounded owner projection batch, reuse resolved attribute and option
labels, including missing labels, across the 16-Product value chunks.
A fixed locale and fallback locale and the same PostgreSQL read snapshot
scope that reuse. Definitions or options exceeding the 1,000-ID retention
budget use the existing bounded reads. Typed values, localized value text,
effective form bindings, and per-Product option limits remain independent
of this reuse. Nothing is cached across owner batches or requests.

The canonical document builder moves existing JSON subtrees into the
document and clones only those required in both payload and facets.
Internal named ranking now filters on the typed SKU commerce facts used to
construct that same document instead of decoding the payload back into
Rust. It still checks exact SKU coverage and verifies the entire stored
copy against the current owner document before ranking. No wire shape,
writer ownership, channel check or public route changes.

PostgreSQL verified that relabeling a shared attribute without editing its
Products invalidates the previous documents; refreshing the three copies
updates each label without changing membership. The optimized
1,024-Product load probe still returned the same 504 exact matches, first
and last pages and both facet types at concurrency one and four.

On the repeated local release effective-price probe (20 samples each),
Product projection medians were 707 / 1,516 ms, versus the preceding
743 / 1,462 ms. Full request p50 / p95 was 1,999 / 2,056 ms serial and
3,464 / 3,596 ms at concurrency four, versus 1,892 / 1,983 ms and
3,179 / 3,298 ms. Unchanged freshness and ranking phases also took longer.
This refactor removes redundant work and preserves exactness, but this run
does not establish an end-to-end latency improvement. The public gate
remains open; the next performance check should isolate repeated owner
reads or compare matched runs before increasing scope.

#### Split live reads from document assembly

The opt-in `rustok_product::search_projection_profile` DEBUG target
breaks down the existing named projection timer without changing the
snapshot, owner calls or admission. It separates Product fact loading
from document JSON construction. Fact loading separately measures Product
roots/translations, SKU axes, live inventory/base-price reads, category
edges, root attributes and final fact assembly (which includes bounded
category ancestor lookup). Root attributes break down into value-row
fetch/decode, effective forms, dictionary, localized text and option
membership reads, and Rust grouping/selection/assembly.

All fields are numeric elapsed microseconds. Read intervals cover the
whole client-side operation (query, transfer and decode), not PostgreSQL
CPU time. Ancestor lookup is nested in final fact assembly, and all root
attribute phases are nested in the root-attribute total. No product,
tenant, locale, query or payload data is recorded. The dense load test
checks event counts and timing containment per request; with DEBUG off,
the timer does not read the clock.

The split passed on the 1,024-Product local PostgreSQL release fixture with
504 exact effective-price matches and the existing page/facet assertions.
Run with the established `named_product_search_extended_dense_effective_price_load`
Distribution integration test in the `--release` profile against an
isolated `RUSTOK_INDEX_TEST_DATABASE_URL`. Twenty warmed samples per
condition gave the following independently computed wall-time medians:

| Effective price, ms | 1 request | 4 concurrent requests |
| --- | ---: | ---: |
| Request p50 / p95 | 1,990 / 2,171 | 3,487 / 3,630 |
| Product projection | 701 | 1,456 |
| Owner facts | 589 | 1,263 |
| Root attribute operation | 524 | 1,137 |
| Selected option associations (inside root attributes) | 305 | 641 |
| Raw root value rows (inside root attributes) | 118 | 247 |
| Localized text values (inside root attributes) | 74 | 163 |
| Root value grouping/assembly (inside root attributes) | 15 | 30 |
| Document JSON construction | 115 | 216 |
| Stored-copy freshness | 582 | 1,088 |
| Ranking, pages and facets | 604 | 771 |

The dominant operation inside Product projection is attribute hydration,
not serialization; option associations are the largest part of attribute
hydration in this fixture. The separate exact comparison is also substantial.
Next, inspect the option membership query plan on the same rows, holding
its exact owner/attribute joins, ordering and limit-plus-one per Product
constant. This run does not isolate the server CPU cost of a query, assert
a speedup, or justify changing freshness, scope limits, or public routing.

#### Bound option memberships without an unnecessary inner order

On an isolated PostgreSQL 18.7 fixture with two tenants, 1,024 Products
per tenant, 24 values per Product and a matching select option for 12,
the old membership query did an indexed option-membership read, an indexed
owner value lookup and separate sorts for its window and final results.
Replacing an IN list with ANY by itself retained the same shape, and a
plain join to owner-supplied metadata increased the first sampled plan's
buffer hits from 903 to 2,315. Neither justified replacing the owner joins.

The bounded PostgreSQL path now binds one UUID array, keeping the statement
shape stable, and uses a limit-plus-one window partition with no order
inside the partition. Its rows are only overflow witnesses: any Product
with more than the limit fails the batch. Successful rows still sort by
value identity, position, code and option identity. The tenant, attribute
and active-option joins are unchanged. Storefront detail keeps its
existing unbounded statement path.

In a local, warmed release comparison (before, after, after, before) on
fresh 512-Product dense fixtures, all four runs verified 248 exact
effective-price matches, exact pages and the same facets. In ms, the
per-run median option-membership stage was 94–111 before and 43–51 after
for one request; 178–208 before and 95–121 after at concurrency four.
Whole-request medians were 813–918 vs 805–837 ms and 1,334–1,603 vs
1,248–1,600 ms respectively. The targeted phase improved consistently;
end-to-end ranges overlap. This was the embedded path, with only 3 / 12
samples per run and no claim about p95 or public storefront latency.

The focused PostgreSQL regression covers duplicate requested value IDs,
stable option ties, explicit owner/attribute and archived-option filtering,
and an independent per-Product limit across more than one attribute value.
The full named rebuild and staleness scenario also passed. Next isolate
the cost of full stored-copy decoding/comparison before proposing a change.


### Product named Search native read contract (2026-12-24)

The concrete Product CatalogService no longer crosses the named Product Search
composition boundary. ProductNamedSearchReadPort and its borrowed admitted
session are in Product ports; Search's ranked-axis scope/witness/admission DTOs
are data-only with embedded compatibility re-exports. Product's native adapter
retains its exact Channel/tenant/locale witness and refuses a mismatched scope
before owner I/O. Product still owns the underlying SQL and document facts.
Distribution selects the native read port and separately selected Product
variant pricing reference for effective-price filters. Missing reference
refuses effective pricing without manufacturing a native Product owner; the
base-price pilot does not need that reference. The selected Channel transaction
capability is explicit and optional withdrawal dominates legacy bare values.
The Search-owned document key/freshness and SKU-budget fences are unchanged;
Distribution additionally checks typed Channel identity and commerce facts
against the document before using them for ranking filters.

Native composition, not a new remote transaction contract. Flex is still used
only by an existing historical migration; Events module is still the explicit
standalone service publisher. Neither is a business-runtime bypass. Index
axis-filter comparison has a fixture-only caller and is not promoted to a new
serving endpoint. Product's cross-owner deletion/cascade lifecycle is documented
and independently verified in the following section (Bundles, Relations and collections).
Inventory remains 67 portable / 50 runtime pairs in the reviewed owners; the
host composition improvement does not delete a domain-owner dependency.
Verification (2026-12-24): 654 regular Rust tests and three actual isolated
PostgreSQL 16.13 scenarios passed (named rebuild/events/GraphQL/native serving
and effective-price proof, Product/Index axes in one snapshot, sparse load of
512 Products with concurrency 4; maximum seven Channel checks, preserving
one check per owner batch plus the initial check). The two stale fixture
expectations were updated to the independently registered Channel Index
admission and the Search/Commerce/Product module admission policy, not to a
weaker production path. 128 source-contract cases, architecture guard and
Cargo-derived FBA table pass; Product ports base, grpc-client and presentation
graphs contain no ORM/runtime. Default rustok-server (including its SSR
dependencies) and Distribution's minimal mod-product profile without Pricing
both cargo-check. Strict owner layout: 24/31 in the reviewed set.
Fresh CodeGraph exploration stalled; classification uses the previously
recorded CodeGraph inventory cross-checked against current source and Cargo
metadata, not a claim of a refreshed complete graph.


### Product dependent lifecycle and native Collection facts (2026-12-24)

The Product native public SQL projection owns the Collection candidate facts
(identity, category, type) and current-schema admission. Commerce composes
the declared read-only relation with its own manual/dynamic membership in
one statement; there is no foreign Product table/column mapping or new
serving endpoint in Commerce. Candidate completeness, tenant checks and
membership-specific Index cursor fences are unchanged. This is the same
native SQL-composition standard used for selected co-located Index sources.

Bundles have no derived Search/Index projection; native owner/component/SKU
cascades and historical receipts remain deliberately distinct. Relations
read live edges and dense ordinals; public recommendations obtain current
publication through the selected Product reader. A stale ADR sentence
claiming Relations event consumers was corrected to actual registry and
composition. Do not invent a revision or event for an absent materialized
consumer. The new opt-in PostgreSQL lifecycle regression drives the public
Product command port, selected Pricing/Inventory participants, Bundle and
Relations receipts, Collection membership, and rejection of a final Outbox
write. PostgreSQL 16.13 verified the complete scenario, the full federated
Commerce/Index comparison, four Bundle read snapshots and one Relations
candidate snapshot (7 real cases). 553 regular Rust cases passed, plus 188
source-contract cases; one pre-existing Commerce metadata fixture fails
unchanged (mandatory Customer set mismatch). Product ports base, grpc-client
and presentation graphs remain ORM/runtime-free. Strict FBA 24/31; reviewed
owner inventory 67 public / 50 runtime. Locked default server and native SSR
cargo-check passed (6m00s). The new lifecycle evidence complements
the original CodeGraph inventory; it does not claim a fresh complete graph.


### Marketplace Listing publication evidence (2026-12-24)

The saved Listing remains commercial history. Fresh activation and eligibility
select current Product publication, including exact SKU/parent/Channel identity,
and reject absent/unavailable or hidden Product. The Product-owned observation
is one native statement and uses the same visibility grammar as Product.
Unpublication/deletion changes fresh eligibility without manufacturing
Listing events, remote transaction guarantees or altering seller approval.
Owner-local Listing transitions now share the native row lock, and actual
competing publication commands committed once. The integrated PostgreSQL
16.13 Product deletion/withdrawal and Marketplace/Index comparison, plus
Listing owner buyer-scope regression, passed. 552 regular Rust + 3 actual
PostgreSQL cases, 207 source-contract checks and the FFA source guard;
locked opt-in Listing server and native SSR check passed. Pure Product ports
graphs and the Cargo inventory remain unchanged: 67 public / 50 runtime,
24/31 strict FBA. No gRPC publication method or external deployment proof
is claimed; the selected external profile without this capability fails
closed. Seller runtime dependency was subsequently removed through Seller ports.


### Selected Flex attached-schema reader (2027-01-01)

See the [Flex owner checkpoint](../../flex/docs/implementation-plan.md#selected-product-attached-schema-composition-2027-01-01).
Both host bootstrap paths consume one selected public Flex schema authority.
Contextual Product admin and public storefront detail use it rather than
reconstructing the historical SQL reader on explicit withdrawal. The
projection validates scope and is bounded by the selected caller budget;
owner-local transaction writes and seeded projected mode are unchanged.
The historical Flex migration link remains explicitly allowed under MP-05.

## Channel-owned SEO public route language selection (2027-01-01)

Scoped SEO single and batch target reads bind the exact shared publication
policy before queries; the lean four-query projection retains its batching.
Product metadata selects the first requested/configured/default candidate
actually present, not a base language or lexical fallback. Disabled
translation inventory and out-of-chain image alt text cannot reach SEO
metadata. Cover delivery remains selected Media authority with the exact
effective locale. The handle resolver shares one candidate executor with
independent reads; only independent scope may search unrelated locales.
Publication and channel visibility remain owner-enforced.

337 scoped Product cases passed (three ignored), including real SQLite scoped same-handle lookup, single/batch parity and selected image-alt projection.
