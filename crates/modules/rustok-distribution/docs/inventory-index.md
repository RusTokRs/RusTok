# Selected Inventory → generic Index consumption

Status: **isolated PostgreSQL evidence; live transport and serving readiness remain open**.

From the repository root, run prices and Inventory together:

```sh
bash scripts/verify/run-index-m8-evidence.sh
```

Add `--inventory` to run the Inventory owner and bridge checks only. The runner
starts temporary PostgreSQL (or uses an explicitly provided disposable
`RUSTOK_INDEX_TEST_DATABASE_URL`) and keeps a log per phase. A full run also
creates and drops two temporary databases for Product tag federation, so an
explicit stand role needs `CREATE DATABASE`. The PostgreSQL
lifecycle scenario uses native Inventory baseline/quantity/deletion operations
and original Outbox envelopes, the registered Index listener, the PostgreSQL
replay runtime and Index queries. It drives the saved job across a worker
restart, checks exact totals before/after changes, and verifies refused update
delivery while the test service grant is revoked. Repeated delivery cannot
duplicate a mutation or resurrect the deleted Variant. This drives saved
envelopes directly into the listener; it does not certify a live broker ACK or
real OAuth credential rotation.

The same scenario opts into embedded PostgreSQL stock admission for its
comparison queries. One statement checks the active Inventory baseline and
its final receipt, live owner revision and journal head, exact stored stock
payload, and current Product Variant ownership. A delayed update or deletion
does not affect stock filters, ordering, cursors or exact totals, even though
the old projection still exists. A valid zero is distinct from unavailable
stock. A lookalike table cannot substitute for the selected owner schema.
This uses disposable Product roots linked to real Inventory rows, not a
mounted relationship source or channel-specific sellable availability.

The combined price/stock phase additionally reads channel-local quantities
from Inventory's native bounded selection. It intersects SKU eligibility
with channel and currency in the same Variant price scope before computing
the minimum price and cursor. A stocked sibling cannot make a cheaper
out-of-channel SKU eligible. Changing only location visibility reruns the
owner read and changes Index ordering and exact membership without a price
update. This is a fixed, non-serving comparison of positive quantity; it
runs the Inventory lookup and admitted Index page/count in one embedded
read-only PostgreSQL snapshot. Product category/visibility selection still
precedes that snapshot. The comparison does not create a channel-specific
Index stock source, admit remote composition, or implement backorder policy.
Use `--scale` for the same run plus the generic 100k-row Index storage
benchmark on the runner's disposable cluster.

With Marketplace selected for the stand, the combined test also intersects
Listing's real buyer-seller match with the same in-stock Variant scope
before Index computes price order, the cursor, and exact counts. A stocked
competitor's cheaper Variant cannot count for the selected seller. This is
bounded pre-pagination matching, not seller enrichment applied to an
already paginated storefront response.

Inventory's native `set_location_channel_visibility` now updates the exact
tenant/location and records and publishes a fresh per-Variant source
revision for each affected SKU in the same PostgreSQL transaction, even
when all physical counters are unchanged. Delivery uses the existing
Events → Index listener and original facts; an old projection is
inadmissible until refreshed. The expected allowlist fences competing edits,
and a retry of the desired allowlist publishes nothing. Without an active
source baseline it cannot certify refreshed Index data. The command is
bounded to 1,024 affected Variants and 4,096 verified levels across the full
edit. Inventory verifies the native Product, item, location and level bindings
in pages of at most 128 Variants without committing a partial page. Overflow or
a failure in a later page rolls back the whole warehouse edit and all Events.
The broad runner exercises an edit at the Variant limit, refuses one SKU over,
and verifies current channel rows and replay after the native Events listener
runs. Work beyond those bounds still needs a separate staging workflow. This
adds no public command.

The separate `refresh_channel_stock_index` operation persists one explicit
Channel/Variant batch in the configured Index destination. In one native
PostgreSQL snapshot it binds the active Channel ID and slug and reads
Inventory's current revision and channel-visible quantity. The scope key
includes the Channel ID and slug; refresh retries reuse the same delivery
identity and retained deletions write tombstones. The opt-in query rule
withholds an old scope when its Inventory revision changes or its Channel
is disabled, even if the saved row still exists. A freshly observed zero
remains a row. This is a non-serving materialization primitive, not an
public sellability promise or durable cross-database worker.

`publish_channel_stock_to_separate_store` is the corresponding explicit
publication path for two PostgreSQL databases. It requires current Inventory
read authority and a selected Index storage UUID. While it reads a bounded
Channel page, it holds the native baseline, SKU revision and live identity
locks until the destination publishes the rows or tombstones with their
receipts in one transaction. The source transaction writes nothing. This
does not enable remote serving or acknowledge a delivery or backfill; a
timeout can be retried for the same page without duplicating an applied
revision.

## Ownership and selection

The actual Inventory module contributes `InventoryRuntimeSelected`. Only that selected marker
allows Distribution to register the nonlocalized `rustok-inventory/stock` schema, native
`inventory-stock-primary` source and `inventory.source.changed` refresh route. The existing
Index source-factory catalog contributes the real sealed `inventory_stock_index` listener
through `IndexModule::register_event_listeners`, after immutable capabilities exist.

Inventory owns baselines, positive per-Variant revisions, original change identities, live
records and retained tombstones. Auth owns current service contexts. Distribution composes
the native port, event adapter and owner-published comparison relations; it does not read
Inventory tables directly. Index
owns durable schema/inbox/record/job/checkpoint mutations and remains domain-neutral. The server
composes existing owner capabilities; it contains no Inventory source query or conversion.

## Current authenticated reads

The selected source resolves `WorkerServiceContextRuntime` afresh for each bounded source/fact
invocation. The server provider calls the canonical current access-token resolver, validates a
real tenant OAuth `client_credentials` service principal and filters current grants through
current module availability. Actor conversion delegates to canonical `AuthContext::port_actor()`:
OAuth service actors carry the genuine authenticated `client_id`, distinct from the application
UUID/JWT subject that authentication also verifies. This is intentional native-port semantics,
not an identity bug or a reason to invent another actor mapping. The source needs current
`inventory:read` (or an actually granted applicable owner permission), never an invented system
principal. Baseline creators, event actors, stored jobs, receipts, journals and worker invocation
labels grant no read authority. No service identity, token or claim set is serialized into jobs.

Deployment binds exact tenant/consumer pairs using `RUSTOK_WORKER_SERVICE_TOKENS_JSON`:

```json
[
  {
    "tenant_id": "11111111-1111-1111-1111-111111111111",
    "consumer": "inventory-stock-primary",
    "access_token": {
      "resolver": "env",
      "key": "RUSTOK_INVENTORY_INDEX_SERVICE_ACCESS_TOKEN"
    }
  }
]
```

The tenant is an illustrative UUID, not a provisioned account or permission grant. Issue/manage
the actual service through the existing Auth/OAuth owner; this integration does not mint tokens
or add grants. Inline tokens, duplicate bindings, nested unknown credential fields, cross-tenant
reference aliases and unbounded input refuse. Configuration is at most 256 KiB / 256 bindings;
a token is at most 16 KiB. `mounted_file` uses `RUSTOK_WORKER_SERVICE_SECRET_MOUNT_ROOT`; an
already composed canonical secret registry is reused instead of installing another one.
Each invocation uses canonical `resolve_fresh_for_tenant`: tenant policy is enforced, while the
registry cache is neither consulted nor populated. Invalidate-then-resolve alone would race a
concurrent stale cache fill. Effective authorization is also resolved afresh. This is not a
linearizable snapshot across an external secret rotation and a later owner read.
Missing/expired/revoked credentials, unavailable policy or denied reads withhold success rather
than falling back to an actor from the event or pretending stock is zero. Bindings change at
startup; rotate the credential through the referenced secret and existing OAuth lifecycle.

## Projection and bounded reads

The selected production source/replay worker requires PostgreSQL. SQLite appears only in
focused test fixtures for this bridge/job boundary; it is not a production fallback. Inventory's
separate native SQLite owner-baseline support does not certify this selected Index composition.

- Original Variant UUID is the entity key. No locale or inferred Product link is added.
- UUID fields: `id`, `product_id`, `inventory_item_id`, `baseline_id`.
- Signed integer fields: `stocked`, `reserved`, `incoming`, `available`.
- Availability is checked `stocked - reserved`; negative availability is preserved.
- The native owner must return a positive i64-bounded revision and original non-nil change UUID.
- A retained owner delete becomes a retained Index delete, not a missing-row/zero-stock inference.
- Reads use only `InventorySourceHistory::baseline_status/load/scan/changes`, at most 128 records
  per invocation and a 30-second total source-read budget.
- Live keyset continuation binds exact tenant, active baseline and last Variant. It is not a
  repeatable snapshot, complete absence certificate or globally ordered commit watermark.
  Canonical live facts cover writes occurring behind a replay cursor.

## Persistence and acknowledgement

Changed requires the original committed `(tenant, baseline, Variant, source_version, change UUID)`
journal identity and current active baseline. It persists the tenant schema and awaits generic
`persist_index_source_refresh`: exact registered key, authoritative load at least the event's
version, preserved current owner mutation UUID and durable inbox/upsert/tombstone. Only then does
the listener return success to the canonical module delivery gate. There is no dummy acknowledger.
An older redelivery loading a newer owner revision must not rebind that payload to its old envelope
UUID; the immutable inbox hash remains stable per owner change.

An embedded composition can insert `ChannelStockEventScopes` into
`ModuleRuntimeExtensions` before listener construction. Each entry binds one
tenant to an exact Index storage UUID and at most 16 distinct Channel UUID/slug
pairs. By default no tenant is enrolled. The standard server installs the
extension from [its channel-stock setting](../../../../docs/operations/configuration-reference.md#51-fba-provider-selectors).
For an enrolled tenant the same
`inventory.source.changed` listener loads the current owner revision and
commits all active scoped rows in one PostgreSQL snapshot before returning
success. An exact inactive Channel is skipped; a missing or renamed
configured scope fails closed. If one scoped write fails, none of that
event's scoped rows or receipts commit. The global write can already be
durable, but the listener returns failure; retrying the original envelope
does not create duplicates or replace the current owner mutation identity.
`BaselineActivated` still enqueues the global replay only.

For initial or re-enabled scopes, trusted in-process orchestration calls
`ChannelStockEventScopes::backfill_page` for one configured active channel,
using a current Inventory-authorized context bound to that tenant and slug
and the expected active baseline. It scans at most 128 SKU keys, including
retained deletions, and writes that page in the same PostgreSQL snapshot.
Persist the returned checkpoint only after success, leave a failed page's
previous checkpoint in place, and resume with the same tenant, baseline,
destination and Channel ID/slug. A missing next checkpoint marks the end of
the scan; it does not prove a live-delivery watermark. Replaying a page is
idempotent. Start with Events delivery configured so concurrent changes behind
the cursor still refresh the projection. Do not accept raw checkpoints from
HTTP or GraphQL clients.

A configured Channel may also declare an explicit non-nil `backfill_id`.
Only those entries register the `inventory_channel_stock_backfill` worker
with the canonical ModuleWork scheduler, on roles that run background
workers. It resolves fresh `inventory-stock-primary` authority and the
active baseline before each bounded page (at most 32 keys). The checkpoint
binds tenant, baseline, destination, exact Channel, and backfill ID.
One PostgreSQL transaction acquires the scope lock, writes the page and
advances or finishes its checkpoint. An interruption or rejected write
leaves the previous cursor intact. Overlapping workers do not process the
same scope concurrently, and a completed ID is not restarted. Keep the
ID on restart; explicitly choose a new one for a reconciliation pass after
re-enabling a channel or when intentionally rescanning the same baseline.
This worker does not infer a new baseline, replace Events catch-up, expose
a public endpoint, or enroll any channel automatically.

BaselineActivated additionally requires envelope UUID equal to the original baseline UUID. It
verifies the current owner baseline and commits a pending rebuild under that same original job
UUID before success, including empty baselines. Duplicate activation retains original job,
attempt/checkpoint and completed null-cursor proof; cancellation, failed state or identity drift
refuses. A two-row retained scope-history bound suffices to detect another original job identity.
A retained checkpoint without its original job also refuses a fresh enqueue; it must never let
an unrelated completed cursor certify a new initial replay. Already-complete acquisition checks
the exact durable checkpoint before returning success. No new UUID or checkpoint reset repairs
a refused original job.

The canonical Index replay materializer registers `index_replay` through the existing ModuleWork
lifecycle. A server role with background workers enabled discovers only selected source/schema
bindings and invokes the single `SharedIndexReplayRuntime`: 128 records/page, 8 pages/invocation,
300-second renewable lease and per-page heartbeat. Discovery's fresh invocation token is only a
worker/lease-owner label, not source authority; the canonical runner acquires/fences the exact
original durable job before mutations. Busy is held, a bounded yield is resumable, and completion
checks the retained job/checkpoint rather than adding an independent ACK ledger.

## Verified shadow reads with separate storage

`read_verified_channel_stock_from_separate_store` checks one selected Index
database against a complete, Product-admitted batch of up to 128 SKUs in one
active channel. It shares the native PostgreSQL fences used by publication:
exact tenant, active Inventory baseline, Channel UUID and slug, and live
Product/Variant bindings. The caller supplies the complete batch before any
stock filter, sort, page or exact count. For every SKU, including retained
deletions, the read verifies the current revision, stored payload or tombstone
and original receipt under one bounded call. A warehouse visibility change
invalidates the old quantity even if physical stock is unchanged.

`Some(0)` is live zero, `None` is a confirmed deletion, and a stale, missing
or unverifiable record rejects the whole batch. This read never publishes or
repairs records. It does not establish a joint Commerce snapshot, serving
admission, automatic delivery or a storefront change.

## Known Limitations / Pending Implementation

- **Failed-job recovery is not covered by the Inventory evidence.** The scenario
  resumes a bounded yield under the same original job; it does not prove
  recovery from a crashed process or exhausted retry attempts.
- Do not start an unrelated manual Full replay for this new scope before its original activation
  job is enqueued: an independently created job identity conflicts and must not be substituted.
- Missing/corrupt retained selected job metadata fails closed and needs explicit owner recovery;
  it is not silently skipped, acknowledged or reset. Removed/unselected source jobs stay retained
  and are excluded from this deployment's discovery so they cannot starve selected sources.
- Test Product identities and the service-context provider are fixtures. They
  do not establish real OAuth/secret rotation, cross-process locking or
  transport ACK behavior.
- Full native/HTTP/GraphQL/Next/Leptos operator recovery remains pending. No new transport/UI
  capability or storefront/public-stock readiness is exposed by this source slice.
- Older active baselines may lack canonical facts. No historical publication/backfill/reset is
  inferred from status or the journal. Explicit installation/digest/schema/credential/worker/
  backlog/recovery preflight is required before a live baseline or consumer cutover.
- Product and other existing source/remote-only consumers remain separate. Generic Index, source
  registry presence and initial replay enqueue are not Product step-8 completion.

Tracking: [Inventory plan](../../rustok-inventory/docs/implementation-plan.md),
[Index plan](../../rustok-index/docs/implementation-plan.md),
[source evidence](../../rustok-inventory/contracts/evidence/source-index-consumer-source.json).
