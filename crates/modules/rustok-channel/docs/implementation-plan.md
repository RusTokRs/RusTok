# Implementation plan for `rustok-channel`

## Independent Channel language owner (2027-01-01)

The [replacement ADR](../../../../DECISIONS/2027-01-01-channel-owned-language-policy.md)
is implemented at the native policy boundary: exact scoped read, revision/CAS
replace, independent declared languages/default and acyclic in-set fallback.
No Tenant language provider or inheritance is used by the native command.
The owner migration materializes prior effective policies in one transaction
with a historical migration-order dependency only; fresh channels persist an
explicit revision-zero creation seed. Generic settings edits retain the
reserved policy, and existing translation rows are untouched. Delivery
negotiation uses Channel's policy and routing predicates consume normalized
request preferences. The Channel admin editor accepts canonical tags and
fallback pairs through its existing REST/SSR owner command.

The host now selects Channel before any delivery language-policy lookup and
revalidates its exact projection on deferred connections. Native policy
edits join the existing Channel resolution invalidation. Independent authoring,
Channel name display fallback and Cart/Order/Flex selection remain pending under the
[shared cutover plan](../../../../docs/research/fluid-backend-architecture-unified-plan.md#channel-language-ownership-cutover).
Scoped locked/offline verification: 112 Channel and 8 portable Rust tests
passed (including native independent-language/CAS, bootstrap, invalid fallback
and real SQLite migration/rollback). The server `mod-commerce,mod-flex`,
native Channel admin SSR and Tenant PostgreSQL concurrency fixture compiled.
The Channel FBA source guard and locked table passed. Host follow-up: 26 distinct scoped server Rust cases passed, including
mounted SQLite HTTP with the Tenant language authority explicitly withdrawn,
independent Channel selection, GraphQL proof reuse, and WebSocket owner
lease drift/invalidation regressions. The locked Commerce/Flex server
library and channel-cache architecture fixture compiled. Six cache source guards passed; the
separate pre-existing workflow trigger assertion is not runtime evidence.
No PostgreSQL execution, deployed acceptance or live WebSocket transport
connection was claimed.

## Channel language policy gap

The [accepted replacement decision](../../../../DECISIONS/2027-01-01-channel-owned-language-policy.md)
requires independent Channel language policy. Follow the [platform cutover](../../../../docs/research/fluid-backend-architecture-unified-plan.md#channel-language-ownership-cutover). The following is historical scope evidence for the superseded inherited/subset model, not the target acceptance gate.

Discovered during Flex/FBA dynamic language acceptance (2026-12-25).
The former mounted language selector returned all Tenant languages even with
a selected Channel context; middleware also read a concrete TenantService.

The [former owner decision](../../../../DECISIONS/2026-12-25-channel-language-policy.md)
is now implemented at the native contract boundary: Channel's revisioned
reserved policy settings member is either inherited or a selected subset with
its own default. The typed owner command uses a selected Tenant locale port,
exact scope and expected revision; generic settings edits cannot overwrite
the member. The host resolves Tenant locale for Channel predicates, then
narrows the delivery request without repeating Channel selection. HTTP and
WebSocket locale contexts and the publication GraphQL query consume selected
providers; the separate authoring query returns all Tenant languages.
Channel admin has a native/REST revisioned editor in the shared DataGrid Languages cell; the selected detail card retains existing advanced settings. Next admin has no dedicated Channel management workspace yet; when adding it, use the same table and owner command rather than another policy implementation. Existing URLs and
language-neutral identities are retained.
Scope evidence: 108 Channel and 4 portable Rust tests passed including actual
SQLite owner persistence with multiple Channel subsets and dynamic selected
Tenant policy. The isolated PostgreSQL test using real Tenant owner commands
and Channel migrations passed: five initial languages, one/two/three-language
channels, live `ga-IE` installation, Tenant default change, disable/re-enable,
explicit subset stability, CAS rejection and actual resolution-generation
invalidation. The portable Flex RuntimeLocale regression passed for
`sr-Latn-RS`, `ga-IE`, rejection of `und` and noncanonical authoring input.
The locked server library (Flex/Accounting/Digital Keys) and native tabular
Channel admin SSR compiled together (2m09s). Source FBA, admin boundary,
Channel lifecycle, multilingual, table and documentation guards passed.
The Channel → Events runtime edge is addressed by the shared receipt storage
cutover described below; embedded storage feature conformance remains separate.
Mounted browser/WS behavior, channel-specific content fallback throughout
all localized owners and a dedicated Next Channel management workspace have
not yet been certified.

Current transaction participant: `ChannelLocalePolicyTransactionPort<T>`
exposes a snapshot-only read and an active namespace/Channel shared admission
on the borrowed transaction. Exact authoring scope and membership are
verified via `authoring_locale_for`; the host-selected binding may be withdrawn
independently of the HTTP/WS read port. Cart/Order consumers still require
cutover; see the [canonical sequence and current evidence](../../../../docs/research/fluid-backend-architecture-unified-plan.md#channel-language-ownership-cutover).

Historical acceptance scenario (superseded): five Tenant locales; one-language website, two-language store,
three-language mobile Channel (including a script/region variant), all
authorized via selected Channel + Tenant FBA authorities and real mounted
GraphQL/client requests. Installing a previously unconfigured Tenant locale
does not widen explicit Channel sets. Test canonical script/region identities,
per-Channel default and fallback, denied unsupported locale, disable/re-enable
without data loss, tenant isolation, channel switch, cache invalidation, and
URL/locale-selector/hreflang behavior on supported clients. Keep old inherited
policies compatible and fail closed on a mismatched selected Channel.
See [dynamic language acceptance](../../flex/docs/implementation-plan.md#mandatory-dynamic-language-and-locale-lifecycle-acceptance).


## Homepage operator public read projections (pass 1)

On local base `a1bb74a9f5`, CodeGraph traced three `homepage_targets` callers
in Pages: directory, assignment workspace target admission, and Web-routing
workspace. The first two now use the portable
[`ChannelHomepageAdminReadPort`](../ports/src/homepage_admin.rs). The final
CodeGraph query after the first two read cutovers reported only the
Web-routing caller, one native implementation edge for each snapshot, and the
selected trait consumer and host references. The third operation now also
selects the same portable Web-routing workspace read, with exact Web target
admission. The refreshed CodeGraph reports its index up to date, the new native read
implementation, host and Pages consumer references, and two callers of the
common Web projection (selected read and native command result). Source search
confirms no surviving `homepage_targets` caller, and the obsolete raw target
model method is removed. The owner snapshots preserve active-only directory order and
existing attached-target order, and project assignment, inherited assignment
and shared revision from a single committed read transaction. No raw entity,
other target settings or foreign tenant storage is carried in the DTOs.

Reference patterns: Pricing admin read [selected Channel
options](../../rustok-pricing/admin/src/transport/native_server_adapter/operations.rs)
for authenticated context/dedicated claims and caller deadline; Tax
[request/result invariants](../../rustok-tax/ports/src/lib.rs) for shared
request and response validation; existing selected Shop routes host binding for
explicit optional absence. Workspace input is bounded and output must match
exact tenant/channel/target, ordered locale/section cohort and nonnegative
revision. The directory either returns all rows in the documented bound or
fails; no synthetic truncation. Existing storage models and rules are unchanged,
and the existing sections constant now has one portable owner identity.

The initial directory + assignment packet passed 109 Channel owner tests,
153 Pages unit tests (including a mounted GraphQL schema against an alternate
selected provider without Channel tables) and 19 public landing GraphQL SQLite
cases; the portable package passed too. The subsequent Web workspace projection compiles in the actual server
`--no-default-features --features mod-pages` profile, and the focused real
host `homepage_admin_provider_preserves_selected_and_withheld_bindings`
regression passed (one test, zero failures; locked/offline). The final locked/offline unit and targeted SQLite GraphQL packet for all
three read operations passed: 8 portable Channel tests, 109 native Channel
owner tests, 153 Pages unit tests and 19 public landing GraphQL SQLite cases
(289 total, zero failed), plus the separate real host test (290 total for this
packet). The owner regression exercises exact Web target, shared/override
inheritance, revision and rollback-preserved state for an unavailable target;
the Pages fixture executes all three GraphQL queries using a selected provider
without Channel storage and rejects substituted or unavailable providers. The Web response
projects explicit, inherited and effective route fields from Channel; the
Modules locale-prefix default and section-specific authorization remain in Pages.
Native command result uses the same owner projection, but the write still owns
its active-target and revision fence under the existing transaction. Do not
claim production host or PostgreSQL evidence. Assignment/Web write commands
remain open. For retriable writes follow the Product/Accounting owner receipt
reference, preserving CAS, publication admission, atomic mutation+receipt,
Outbox/invalidation, exact replay and known-rollback/unknown-outcome distinction.
Do not treat this new read port as a command capability.

Command seam requirements (implemented by the durable command boundary below):
- Trace the real Next Pages API (`apps/next-admin/packages/pages/src/api/homepages.ts`)
  and Leptos GraphQL adapter (`crates/modules/rustok-pages/admin/src/transport/graphql_adapter.rs`).
  Both now submit expected revision, edit fields and a caller-generated UUID,
  retaining it through unknown retries. Legacy GraphQL callers without an
  identity retain one-shot compatibility. Verify both client contracts.
- Follow the [shared receipt ADR](../../../../DECISIONS/2026-08-03-owner-operation-receipts.md),
  Channel's existing Translation receipt adapter and the Product/Accounting
  command references. Owner binds canonical request, tenant/actor, operation
  kind and stable key, with exact historical result on replay. Extract the
  native mutation participant so profile CAS, receipt completion and existing
  generation/invalidation side effects commit together; no synthetic success
  from a second unlocked read and no blind lease release after timeout.
- Pages retains authorization, available sections/languages and published
  page admission; Web routing additionally checks settings/modules authority.
  Exact completed replay must not be blocked by re-evaluating subsequently
  changed publication state. Establish a selected owner replay/admission
  boundary and keep any genuinely atomic publication participant explicitly
  native, as in Product/Inventory. Do not move the Pages artifact query into
  Channel or claim remote cross-database atomicity.
- Acceptance: identical key and payload replays the saved revision/result;
  different payload or actor conflicts; stale revision and foreign/removed
  target fail; concurrent edits advance once; known rollback releases only
  after rollback, ambiguous outcome preserves receipt fence. Test both
  authorized UI transports and the selected/withheld real host binding.

## Homepage operator durable command boundary (pass 1)

On base `a1bb74a9f5` plus the verified read cutover, the two Pages operator
commands now select the independent `ChannelHomepageAdminWritePort` in
[`homepage_write.rs`](../ports/src/homepage_write.rs), following the Pricing
`observe_receipt` pattern and Channel Translation receipt/admission/order.
The existing owner mutation methods share transaction participants: the
receipt is bound to tenant, actor, operation name and canonical stable intent;
lock the live receipt before the aggregate, commit the exact typed snapshot,
CAS, profile generation and selected Index event in the same transaction.
Known rollback precedes release/failure; unknown timeout/commit preserves the
fence. The historical projection correlates exact edit, tenant, target, cohort
and revision (including no-op). The write grant is separate from reads and
selected host withdrawal is authoritative. The legacy Starter native caller
shares the unchanged native transaction helper; it remains a separate consumer
migration, not a claim of receipt-bound Starter behavior.

Fresh Pages admission reads its selected active Channel identity and published
landing, enabled locales and sections before executing; observe the exact
receipt before any live publication read and re-observe after a failed fresh
admission to reconcile a concurrent completion. Web write permission is checked
before receipt observation; locale/section authority is admitted for fresh
writes. On Web replay display authorization/global defaults remain current,
while owner route projection and revision are historical. No cross-database
atomic publication proof or remote transaction is implied.

Both GraphQL mutation inputs accept an optional caller operation UUID. Next
admin uses a session-scoped pending journal, Leptos uses the existing Product
lifecycle retry identity pattern; identical unknown attempts reuse a key and
confirmed success clears only that key. Legacy clients omitting an identity
receive one-shot compatibility (no replay guarantee across requests). The
native SQLite receipt/CAS regression passes with an injected settings-write
rollback and exact immediate retry, previously committed exact replay,
changed actor/payload and stale revision conflicts. Final locked/offline
scoped unit / SQLite packet passes: 8 portable Channel, 110 native Channel,
155 Pages, 183 Leptos admin and 19 GraphQL SQLite tests = 475, zero failures.
Mounted GraphQL schema exercises both fresh selected commands and exact replay
without Channel tables/current publication; Next journal tests (2) and scoped
TypeScript check pass. Real server `--no-default-features --features mod-pages`
selected/withheld read/write slot regression passed (1 targeted test), so the
full packet is 476 Rust + 2 Next tests, zero failures. PostgreSQL and deployed
host/browser acceptance remain separate.

## Public Translation receipt boundary (pass 1)

On base `9a73848649`, CodeGraph traced the selected
`ChannelTranslationTargetProvider` through the host's
`materialize_prepared_runtime_extensions_with_host_providers`, the portable
Translation apply interface, and the SQLite/PostgreSQL owner fixture. The
only Channel runtime use of Events was a re-export of the canonical
[`rustok-outbox-storage` receipt primitive](../../../../DECISIONS/2026-08-03-owner-operation-receipts.md).
Depend on that primitive directly, not the Events owner runtime or workers.
The existing receipt namespace, keys, operation, schema and serialized result
are unchanged. Exact completed receipt replay requires the original actor;
a different authorized actor cannot claim it. After tenant admission, lock
the live receipt before owner aggregate locks; acknowledge success only with
the owner transaction. Release a retryable lease only after awaited rollback;
retain the existing fence when the commit or rollback outcome is unknown.
The source guard now admits only the canonical idempotency API, not concrete
Events transport or owner runtime. Focused SQLite and PostgreSQL fixture regressions cover authorized actor
substitution; SQLite additionally injects a failure after admission and
checks unchanged owner state plus immediate exact retry. The source guard
`verify-channel-lifecycle-invariants.mjs`, scoped `git diff --check` and
the strict remediation gate (architecture, diff invariants and Channel
clippy) passed. The first SQLite run was canceled below 2 GiB free; after the
maintainer-approved incremental-cache cleanup, the locked offline
`channel_translation_provider_round_trip_on_sqlite` test passed 1/1 (4m27s
build), including rejected actor substitution and the forced rollback/retry.
Normal/build dependency trees (default and `service`) select the shared
receipt primitive without a direct Events-module import. After interrupted
index resolution completed, CodeGraph status showed 11,578 files and
1,066,991 edges, without the unresolved-reference warning. Re-traced
`callers register_channel_translation_target_provider`, `callees
ChannelTranslationTargetProvider::apply_patch`, `callees
ChannelTranslationTargetProvider::apply`, and `impact
ChannelTranslationTargetProvider`; traced both paths through the owner,
Translation workflow and storage receipt implementation. `xtask module lint
channel --fba` now reaches the next real blocker, `sea-orm` in the optional
native contracts. PostgreSQL and standalone compiled runtime evidence and
full-owner convergence remain open.
The legacy admission fingerprint does not contain actor identity for pending
leases; the existing key/digest is preserved rather than silently changing
replay identity. Full contract convergence and embedded feature separation
remain open.

## Portable native Channel contracts (pass 1)

The strict layout check after `1b630db65b` identified `sea-orm` in the
native-feature ports package. CodeGraph `implementations` and `impact` on
`ChannelWriteReferencePort`, `ChannelReferenceReadPort`,
`ChannelActiveIdentityTransactionReadPort` and
`ChannelIndexIdentityTransactionReadPort` identified the owner and the actual
Blog, Pricing, Product, Distribution and server bindings. The existing
Taxonomy/Flex generic native transaction pattern is sufficient: parameterize
connection, transaction, and storage error types without introducing another
registry, provider or package. All concrete native participants continue to
select the exact same SeaORM handles at the owner/consumer composition
boundary; the borrowed reference view remains copyable independently of the
backend handle. Native error variants, tenant admission, lock/isolation,
transaction ownership, static PostgreSQL projection and gRPC behavior are
unchanged. Remove `sea-orm` from the portable package and its lock entry.

Focused evidence so far: 5/5 portable tests with both native features, 108/108
Channel unit tests and 20/20 SQLite lifecycle tests. Locked normal/build tree
with `embedded-read,embedded-write` contains neither ORM/storage drivers nor
owner runtime; FBA owner layout passes. Reference-contract guard now traces
the selected native active-selection adapter and excludes only actual inline
Blog test fixtures; 42/42 source mutation tests passed, including missing
native tenant/active enforcement and production private persistence access.
Channel retirement and Product Channel resolver guards passed. The strict
remediation gate passed scope, architecture and cargo clippy checks for the
Channel owner and Channel ports. On refreshed
CodeGraph (11,578 files, 1,067,230 edges, no outstanding reference warning),
`callers` re-traced the four native traits (20/13/4/8 references);
`implementations` returned zero after parameterization, a generic-implementation
index limitation. Source cross-check recovered all nine concrete implementations
(four Channel owner adapters and five Blog/Pricing/Distribution fixtures),
including two test implementations already missed by the earlier graph.
The host and consumer selections use the same concrete handles. The locked
`cargo check --offline -p rustok-server --lib --no-default-features --features mod-blog,mod-pricing`
passed after a first bounded attempt timed out and a cached continuation
finished in 3m41s. This compiled Blog, Pricing, Product, Distribution and the
actual host selection. Fourteen warnings in the pre-existing dirty Flex
host files are outside this boundary; none was suppressed.
`cargo check --locked --offline -p rustok-blog -p rustok-pricing --tests`
passed (2m37s), and the selected Distribution test target
`cargo check --locked --offline -p rustok-distribution --features mod-pricing
--test product_linked_target_availability_equivalence_postgres` also passed
(2m36s, two unrelated existing dead-code warnings). These are compile checks,
not executed Blog/Pricing/Distribution test cases. Post-commit evidence at
`3dc6146621`: the focused `channel_translation_provider_round_trip_on_postgres`
and `channel_write_reference_port_pins_identity_until_consumer_commit` tests
both passed (1/1 each) in a freshly initialized isolated PostgreSQL 16.13
cluster. This confirms selected native transaction pinning and authorized
receipt replay in PostgreSQL, not a remote or production deployment. The
cluster was stopped and its temporary data removed.

## Channel lifecycle and invariant hardening (2026-11-26)

Landed in code, **not compiled or executed** in the authoring sandbox (no Rust
toolchain), so every item below still needs `cargo`/PostgreSQL/SQLite/Redis
evidence before it can be called verified:

- **Lifecycle commands exist.** `ChannelService::{update_channel,
  set_channel_active, delete_channel, set_default_channel_for_tenant,
  ensure_channel_for_tenant}`; REST `PATCH /api/channels/{id}`,
  `POST /api/channels/{id}/active`, `DELETE /api/channels/{id}`; matching SSR
  server functions and admin card actions. Deactivating or deleting the tenant
  default promotes the oldest remaining active channel in the same transaction,
  and the PostgreSQL tombstone/index-revision triggers now fire from a real
  deletion instead of being unreachable code.
- **`channels.status` is gone.** `ChannelStatus` is the typed projection of
  `is_active`, and the index projection derives the `status` field in SQL, so the
  Sales Channel Index can no longer index a value that contradicts `is_active`.
- **Invariants are structural.** Migration `m20261126_000013` adds partial unique
  indexes for one default channel, one active policy set, one primary target and
  one web-host claim per tenant, plus a composite `(tenant_id, channel_id)` FK for
  targets and a denormalized `channel_targets.tenant_id`; conflicting legacy rows
  are repaired before the indexes are created. Writes use single-transaction
  promotion, `ON CONFLICT` upserts and unique-violation mapping to `409`.
- **Selector errors are client errors.** An unknown `X-Channel-ID` records a
  `Miss` and falls through like an unknown slug instead of returning `500`.
- **Admin transport has no fallback.** One selected transport per build, no
  `native -> REST` replay, no server-side API base URL and no loopback default.
- **A broken invalidation runtime degrades, it does not fail the replica.** The
  `channel resolution durable invalidation runtime` guardrail is `Degraded`, and
  the channel middleware stops serving resolution from the process cache while
  the durable listener is not ready (`channel_resolution_cache_bypassed`).
  The database read is bounded and the cache's last verified observation
  expires independently of worker liveness. A worker restart or lag requires
  a fresh observation; a reconciliation already in flight cannot undo a later
  failure. See `rustok-cache/docs/operations.md`.
- **Uncached resolution uses one committed snapshot.** PostgreSQL uses a
  read-only repeatable-read transaction; SQLite opens a read transaction.
  Runtime selection, policy evaluation and detail hydration use that same
  connection. Point reads through the Channel port use the same snapshot
  boundary. This does not change precedence or the cache invalidation
  window. The PostgreSQL regression pauses hydration across a concurrent
  commit; execution remains with the maintainer.
- **Detail reads are set-based.** `build_channel_details` assembles targets,
  module bindings and OAuth apps with three `IN (...)` queries per page instead
  of three per channel. `list_channel_options(tenant_id, include_inactive)`
  replaces the `list_channels(tenant, 1, 250)` idiom at every consumer
  (commerce storefront, pricing storefront and admin), which used to truncate
  silently and offered unusable channels.
- **Module gates are tenant-scoped.** Every request-path module check uses
  `is_module_enabled_for_tenant`; the unscoped `is_module_enabled` is
  owner-internal only. Manual SQL fixtures no longer seed `channels.status`.
- **The admin renders derived copy, never wire values.** `is_active` is the only
  fact: `core::channel_status_badge`, `core::channel_lifecycle_toggle`,
  `core::channel_rename_command` and `core::CHANNEL_DELETE_FEEDBACK` derive the
  badge label, the lifecycle command and its feedback, so the Leptos adapter binds
  values and keeps only view state. The admin DTOs carry no `status` field.
- **Concurrency outcomes are typed, not `500`.** Every write that can lose a race
  against the 000013 partial unique indexes (default promotion, policy-set
  activation, restoring a missing default after creation or reactivation)
  maps the unique violation to
  `ChannelError::Conflict`; the REST controller answers `409` and the Commerce
  GraphQL shim answers `CHANNEL_CONCURRENT_CONFLICT` with `retryable: true`.
- **Owner reads are set-based, including policy sets.** `build_channel_details`
  and `list_resolution_policy_sets` each issue one `IN (...)` query per child
  collection instead of one per parent row.
- **Lifecycle invariants are pinned, not just written.** Migration 000013 and
  the write ordering it depends on are asserted by
  `scripts/verify/verify-channel-lifecycle-invariants.mjs` (part of
  `verify:channel:fba`): the four partial unique indexes with their predicates on
  both backends, the composite `(tenant_id, channel_id)` FK, the
  repair-before-index order, the clear-before-set order of the default and
  policy-set pointers, the conflict mapping of every racy write, and the absence
  of any reader of the retired `channels.status`.
- **Policy-set activation takes row locks before the resolution generation.**
  Creating an active set locks the current one before the first write.
  Switching locks both existing rows, demotes before promoting, and returns
  the new state from the same transaction. Repeating an activation does not
  dirty its row or the generation. Name edits through either admin or the
  Translation provider acquire the resolution generation before the name
  journal clock, matching creation and deletion. Regression scenarios pin
  the PostgreSQL lock ordering and SQLite rollback and retry semantics;
  runtime execution remains with the maintainer.
- **Rule mutations read and write under shared lifecycle admission.** Create,
  patch, reorder and remove reuse the tenant fence taken by channel deletion.
  Partial patches merge into the live definition. The admin now submits only
  fields changed since opening the editor, so a stale form does not restore an
  old priority or overwrite another editor's changes to untouched fields.
  Each edited field carries its original value, checked under the same row
  lock. Competing edits to the same field conflict atomically; independent
  fields can still be saved from separate editors. Reorder locks all participating
  rows before the first generation-advancing write and compares the observed
  permutation against the locked order, rejecting both membership and priority
  changes that affect the order. The response is built before commit. Remove locks and deletes within the
  same policy set and still answers `NotFound` if the rule is gone. PostgreSQL
  regression scenarios cover concurrent partial patches and reorder after a
  channel cascade; SQLite covers a stale order after the last rule is removed.
  Runtime execution remains with the maintainer.
  Locale repair compares the exact observed catalog value: both transports
  preserve the original spelling, while the desired replacement passes normal
  validation. The Leptos core preserves the same observation. Regression
  sources cover a malformed stored locale, stale repair rejection and a
  successful atomic repair/re-enable through the shared DTO.
- **Policy rule tenant scope is structural.** Migration 000017 backfills the
  shared tenant only after checking existing policy/action references. Composite
  PostgreSQL FKs and equivalent SQLite guards reject cross-tenant rule inserts,
  updates and parent moves; existing delete cascades remain intact. Both
  database regression sources cover direct writes and rollback/reapply after
  inconsistent legacy data. Execution is pending. Migration 000021 closes the
  OAuth binding schema scope using both existing owner tenant keys on PostgreSQL
  and equivalent SQLite guards, with a reverse binding index for Auth cascades.
  It refuses invalid legacy bindings and preserves both original delete cascades;
  drain writers before deployment. PostgreSQL and SQLite regression sources cover
  rejection, rollback and repair, and cascade preservation; execution is pending.
- **Target writes share lifecycle admission.** PostgreSQL takes the tenant
  lifecycle lock before rechecking and locking the channel. Updates lock the
  candidate before demoting the old primary, since demotion also locks the
  durable resolution-generation row. SQLite begins the lifecycle transaction
  in immediate write mode. The PostgreSQL suite covers promotion against an
  edit and creation after parent deletion; SQLite covers rollback on a duplicate
  web-host claim. These scenarios require maintainer execution.
- **Target creation does not implicitly replace the primary.** The admin core
  suggests Primary only for the first attachment. Subsequent creations default
  to non-primary, and editing retains the stored flag. The card uses confirmed
  create/delete responses to keep its draft default current until the catalog
  reloads. Explicit primary promotion still uses the existing owner transaction.
  The admin sends the observed target state and primary identity in both
  transports. Under the lifecycle fence, stale edits and promotions fail
  with a reloadable conflict before any write or generation advance. A
  non-primary edit is not blocked by an unrelated primary change. Legacy
  requests without the optional precondition retain their existing semantics.
  Admin removal commands likewise compare the selected row's observed
  state under the owner fence. REST uses an explicit required-body POST
  `/remove` action instead of optional DELETE bodies; the old DELETE
  remains compatible. OAuth removal does not require an active Auth app.
  State comparisons do not detect identical ABA. SQLite/PostgreSQL and wire regression sources authored; execution
  and mounted browser verification are pending.
- **A target conflict is classified from state, not from the driver message.**
  `classify_target_conflict` decides between a real duplicate
  (tenant-wide web host or channel-local non-web identity → `TargetAlreadyExists`)
  and a lost primary slot (`uq_channel_targets_channel_primary` → retryable
  `Conflict`) by querying the appropriate scope after rollback
  (excluding the row being edited),
  because SQLite names columns while
  PostgreSQL names the index in its unique-violation message.
- **Non-web identity is channel-local.** Migration 000018 adds a partial
  unique index for (channel, type, value), preserving tenant-wide web-host
  claims and case-sensitive opaque identifiers. Duplicate legacy rows stop
  migration without deletion. SQLite and PostgreSQL regression sources cover
  rejection and down/refused-up/repair/up; SQLite owner coverage includes
  promotion rollback and cross-channel reuse. Execution is pending.
- **Binding writes recheck the channel under lifecycle admission.** Bind and
  unbind serialize with channel deletion; removals lock the row used in the
  response. Both upserts keep their read-back inside the write transaction.
  OAuth binding also stabilizes the existing Auth FK parent and admits only
  an active app in the channel's tenant. This is a persistence relationship
  check, not an OAuth app or token lifecycle; the transaction-aware Auth port
  remains follow-up work. PostgreSQL scenarios cover bind after a cascade and
  deactivation racing a bind; the SQLite owner test covers scope and role bounds.
  Individual OAuth unbinding now pins its selected Auth parent with KEY SHARE
  NOWAIT before locking the binding row, reusing Channel deletion's cascade
  admission. It returns a retryable conflict without touching the generation
  when Auth owns the parent, does not block on unrelated apps, and still
  removes inactive-app bindings without deleting Auth data. The PostgreSQL
  regression is authored, not executed.
  Exact module and OAuth binding replays now return the locked existing row
  without executing an UPSERT or advancing the durable resolution generation.
  Omitted module settings preserve the existing document; explicit equal
  settings are also a no-op. OAuth admission is still checked on every replay.
  Actual binding changes retain transactional invalidation. SQLite and
  PostgreSQL regression sources cover the replay behavior; execution remains
  with the maintainer.
- **Channel request facts cannot cross the admitted tenant boundary.** The
  host rejects a foreign Auth context or a mismatched authenticated HTTP
  admission before deriving the OAuth routing identity. The existing scoped
  client-ID lookup remains a host concern. Tests cover the authenticated and
  context-only paths; the obsolete OAuth fixture that bypassed the identity
  lookup was removed in favor of the real transport regression. The inactive
  channel fixture now uses the owner lifecycle command rather than violating
  the default-active database constraint. No Tenant or Auth owner changes.
- **Binding creation and editing use separate admin choices.** The core
  excludes already-bound identities from create forms, preserves the selected
  key during edits, and rejects empty or stale local selections before
  dispatch. Confirmed mutations update the local choice set until reload.
  Both transports carry the exact observed binding ID/state (or an explicit
  missing expectation) into the owner transaction. Stale creates, changed
  values and delete/recreate identities conflict before any DML; generation
  stays unchanged. Legacy callers without a precondition still upsert.
  SQLite/PostgreSQL and wire regressions are authored; execution is pending.
  Value comparisons do not detect an ABA that restores the identical state.
- **A foreign identifier answers `404` everywhere.** The controller's OAuth-app
  guard now matches the channel and policy-set guards: a `400` for "belongs to
  another tenant" told the caller that the app exists elsewhere.
- **Channel `settings` has a closed shape.** `create_channel` and `update_channel`
  reject anything that is not a JSON object, or that exceeds 64 KiB, with
  `ChannelError::Validation`. The content stays module-owned; only the shape the
  readers rely on is enforced at the write boundary.
  PostgreSQL-incompatible NUL characters are rejected in Channel text fields,
  nested settings keys/values and explicit saved selectors. HTTP percent-decoded
  NUL selectors return a bad request rather than reaching SQL. Regression
  sources cover storage validation, unchanged generation, literal escapes and
  the HTTP/port input boundary; execution is pending.

- **The PostgreSQL-only half of 000013 has its own opt-in suite.**
  `tests/lifecycle_invariants_postgres.rs` (ignored unless
  `RUSTOK_MIGRATION_SMOKE_ADMIN_URL` points at a disposable server) proves the
  `NOT NULL` tenant column, the composite `(tenant_id, channel_id)` FK, the
  host/primary/default indexes and the symmetric `down()`.
- **A storefront channel conflict is a retry.** The commerce storefront mapper
  answers `ChannelError::Conflict` with `503 commerce_store_channel_conflict`
  and `retryable: true` instead of the `500` catch-all; a `GET` never answers
  `409`.
- **The invariants have a runtime test, not only a text gate.**
  `tests/lifecycle_invariants_sqlite.rs` exercises the default/policy-set
  pointers, web-host claims, the single primary target, the closed `settings`
  shape and the `404` for an already-removed rule against in-memory SQLite with
  the real migrations, so `cargo test` is the first thing that must pass after
  this change. Its PostgreSQL-only parts (the composite `(tenant_id,
  channel_id)` FK and `SET NOT NULL`) are covered by the opt-in
  `tests/lifecycle_invariants_postgres.rs` suite described above, which has not
  been executed in this sandbox either.

Residual work is tracked in the audit report
(`channel-audit-report-2026-11-26.md`, section 10.6): UI-kit migration of the
admin cards, per-tenant invalidation generation, the `oauth_apps` Auth port,
`und` locale handling, Next.js parity, `channel_translations`, and the stale
forum route-transport contract test.

## Canonical Index identity slug correction (2026-12-13)

The owner SQL previously used locale-sensitive `lower(btrim(...))`, unlike Rust's Unicode edge trim and ASCII-only lowercase. Migration 000020 shares the corrected PostgreSQL normalizer between selection and the identity trigger, and advances live-tenant generations on both up and down so Product relation witnesses require reconciliation. It preserves inactive membership, does not rewrite Channel slugs or delete Pricing/Commerce history, and does not add a cross-owner FK. Drain old identity providers and Product relation writers during the migration and restart the matching release. The PostgreSQL regression covers Unicode whitespace, case-distinct identity, deletion, rename, and migration round-trip; runtime evidence remains pending.

## Channel identity snapshots for Product (2026-11-17)

The [Channel identity port](../ports/README.md) has an embedded reader and a
[standalone gRPC service](../README.md#standalone-index-identity-service).
The PostgreSQL fixture passed with the standalone process. It verified tenant
and credential checks, reader parity, generation and UUID consistency across
an uncommitted and then committed rename, a retained generation after deletion,
and the membership limit. Distribution compiles with the embedded resolver
using the Channel-owned snapshot query.

Product's standalone worker consumes Channel's gRPC port and commits the
witness with a revision check in its own database. Localized Index replay and
serving admission still need wiring across database boundaries.

## Selected commerce channel reads (2026-10-30; source work)

`ChannelReadPort::read_selected_channel` is implemented as a shared composition of the
provider's `read_channel`: explicit ID/slug selectors are completed and correlated against
one active tenant-owned non-nil Channel. Blank/nil, inconsistent, foreign, missing/inactive
and unavailable results refuse. No selectors returns `None` for global scope, without page,
host or default substitution. This is a saved-commerce selector read, not a replacement for
the request-routing `ChannelResolver` precedence below.

Pricing retains explicit trusted-context admission and delegates pair correlation to this
owner method. Commerce caps waiting for its saved-Cart read at two seconds and uses the
canonical slug for preflight/shipping and new reservation allocation. No new provider,
persistence or routing resolver is introduced; saved Cart/journal fields are not rewritten.
Regression source in `ports_tests.rs` covers completion, global scope, pair/provider mismatch,
tenancy/activity and failure admission. Source is parsed/formatted only; tests, Rust compilation,
database, cancellation and mounted/remote execution are unrun. This does not promote readiness.

## Current state

`rustok-channel` owns request-channel resolution, typed policies, and the
channel admin package. Resolution order is fixed and verified:
`explicit selectors -> built-in host slice -> typed policies -> explicit default
-> unresolved`. The built-in host slice remains a deliberate fast layer, not a
policy-only fallback.

The built-in host fast-path is retained: explicit selectors -> built-in host slice -> typed policies -> explicit default -> unresolved.

The cache key exhaustively covers server-admitted request facts, including the
surface, OAuth app, effective locale and name fallback locale. Unbounded text
is represented by fixed-size digests. Canonical host aliases share a key,
but rejected hosts retain exact diagnostic identity. Target fallback order
is primary first, then creation timestamp and UUID. The admin package keeps a Leptos-free core, owner transport
facade, native server adapter, and REST secondary adapter; it is host-neutral.

Channel Admin binds authenticated authority to the middleware-resolved tenant
before admitting `settings:manage` or `modules:manage`. All sixteen authenticated
native endpoints call one shared guard with the full `AuthContext` and resolved
tenant id. A mismatch returns the static public message `Channel admin access is
denied`; both tenant ids remain only in structured diagnostics with code
`channel.admin_tenant_scope_mismatch`. The retained source-contract test requires
every Auth/Tenant extractor pair to use the scoped guard and requires tenant
equality to precede permission admission.

The host channel cache is byte-weighted, uses bounded request facts, and has a
bounded monotonic tenant-generation registry with full-clear rollover and
fail-safe bypass on allocator exhaustion. Channel mutations advance
`channel_resolution_invalidation_state` through database triggers in the same
transaction as the changed channel row. Successful REST/native mutations clear
the local tenant token and publish the durable generation as a low-latency fast
path. Every serving replica owns supervised local/Redis/reconcile workers; the
five-second database reconciliation performs a safe namespace-wide local clear
when delivery was missed, the generation regressed, or a replica starts from an
unverified baseline. The worker runtime is a critical host guardrail.

PR #2469 stages database-owned fail-closed invariants found in cycle-001.
PostgreSQL and SQLite serialize default-channel, active-policy-set and
primary-target promotion; host target claims are rebuilt from authoritative
channel rows and uniquely scoped by tenant; OAuth bindings and policy actions
reject cross-tenant relations and incompatible parent tenant moves. Historical
duplicates or mismatches block the migration instead of being silently
rewritten. The draft remains open and is not part of `main`; its current SHA
`53ce761f7801d8893278744b84051325f2439ede` has no accepted same-SHA compile,
migration, PostgreSQL or Redis evidence.

The source now includes eleven durable-recovery evidence layers:

- SQLite reader tests prove that independent replica handles observe committed
  generations without PubSub, rolled-back changes do not advance the epoch, and
  missing generation state fails closed before recovery.
- A server runtime test starts two independent listener/cache runtimes on one
  database, proves both become not-ready when generation state disappears, and
  proves both recover after the durable state returns without Redis.
- An ignored PostgreSQL integration test, wired into the permanent cache
  workflow with ephemeral Postgres 17, covers statement triggers, an independent
  replica connection, commit/rollback, concurrent owner mutations and migration
  replay after state loss.
- An ignored live Redis server test publishes only from replica A and proves
  remote replicas consume validated invalidations before their five-second poll.
  Replica B covers fail-closed degradation, while a fresh replica C covers
  recovery so the result cannot be explained by the same worker's periodic tick.
- An ignored Axum integration test makes replica B cache the old default-channel
  name, commits a triggered update, publishes only from replica A, and requires
  B to return the new resolved channel name within three seconds. This protects
  actual resolved-value convergence rather than inferring correctness from
  worker readiness alone.
- A non-Redis Axum integration test confirms the old value remains cached after
  a direct committed mutation with no publication, then requires the persisted
  generation poll to replace it within the documented recovery window. This is
  the source contract for a completely missed fast-path event.
- A deterministic local-broadcast test exceeds the 256-message buffer, observes
  `RecvError::Lagged`, proves the runtime fails closed while durable state is
  absent, and recovers readiness only after database reconciliation succeeds.
- A combined serving-path lag test caches an old channel name, subscribes both
  the real worker and a probe at the same cursor, publishes 300 no-Redis events
  without a suspension point, confirms `RecvError::Lagged` with two subscribers,
  observes not-ready plus the stale Axum value, restores only durable state and
  requires both readiness and the resolved channel name to recover without a
  replacement fast-path publication.
- A resolved-value database-state-loss test commits a new channel value, removes
  the generation table before reconciliation, observes critical readiness
  degrade, restores the persisted generation and requires the Axum replica to
  return the new value.
- A resolved-value generation-regression test first applies a forward epoch,
  rewinds the persisted epoch, commits a new channel value and requires the next
  reconciliation to rebuild the namespace instead of retaining the old value.
- An ignored self-hosted Redis restart test starts two existing replicas, stops
  Redis, proves polling convergence during the outage, restarts Redis, waits for
  both original subscriptions to return through `PUBSUB NUMSUB`, and then
  requires a new resolved value to arrive within three seconds before the next
  database poll.

The durable cross-replica contract, normal delivery, missed publication, local
listener lag, database loss/recovery, generation regression and Redis
restart/reconnect scenarios are source-complete. The cache-owned live suite also
uses Redis 7 `CLIENT PAUSE` to protect the shared two-second operation timeout,
fast circuit-open rejection and half-open recovery contract. None of these are
compiled or live verified on the current revision until the permanent cache
workflow reports successful compiled, PostgreSQL and Redis jobs.

## FFA/FBA boundary

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`
- FBA provider contract: `ChannelReadPort` / `channel.read_projection` in
  `crates/modules/rustok-channel/contracts/channel-fba-registry.json`.
- Static and fallback evidence:
  `crates/modules/rustok-channel/contracts/evidence/channel-contract-test-static-matrix.json`
  and `crates/modules/rustok-channel/contracts/evidence/channel-runtime-fallback-smoke.json`.
- `scripts/verify/verify-channel-admin-boundary.mjs`,
  `npm run verify:channel:resolution-contract`, and
  `npm run verify:channel:proof-points` lock the UI boundary, canonical
  resolution order, and current consumer proof points.

Current proof points are `rustok-pages`, `rustok-blog`, `rustok-commerce`, and
`rustok-forum`; `verify:channel:proof-points` keeps their channel-aware
contracts documented and source-locked.

## Open results

1. **Execute localization verification.** The owner
   schema and module adapters use tenant-composite name translations.
   Existing text is retained under storage-only `und`; normal runtime reads
   never treat it as a locale fallback. REST and native admin author names in
   the request-effective locale. Run PostgreSQL/SQLite migration regressions,
   Index replay, and mounted admin checks before calling this runtime-verified.
   REST and native admin expose the legacy text only on the authorized cards
   being edited; copying it only pre-fills the draft. The Translation control-plane
   provider is registered for Channel names and policy set names. Run the exact-locale
   workflow, replay, cursor, progress, and mounted admin regressions before promotion.

2. **Verify the current tenant/concurrency invariants.** The lifecycle
   implementation in [#4826](https://github.com/RusTokRs/RusTok/pull/4826)
   is the baseline. The earlier [#2469](https://github.com/RusTokRs/RusTok/pull/2469)
   was closed without merging and is historical design evidence only. Run the
   lifecycle migrations and concurrent default, active-policy and target writes
   against current `main`; do not treat queued, cancelled or stale jobs as evidence.
   **Depends on:** the repository-pinned Rust toolchain, PostgreSQL and SQLite
   lifecycle jobs.
   **Done when:** both backends pass the lifecycle suites on the same revision.

3. **Execute the permanent durable cache gate.** Run the source-complete SQLite,
   server two-replica, lagged-listener resolved-value, PostgreSQL, Redis readiness,
   Redis restart and cache-owned latency/circuit scenarios on one reconciled
   `main` revision, then fix every format, compile, test or Clippy failure before
   recording the revision as verified.
   **Depends on:** GitHub Actions visibility or another Rust 1.96 build
   environment with ephemeral PostgreSQL, Redis 7 and `redis-server`.
   **Done when:** `compiled-contract`, `postgres-channel`, and `live-redis` pass
   on the same revision and the result is recorded without copying raw logs.

4. **Collect full runtime evidence for channel resolution.** Exercise
   `ChannelReadPort` and server middleware with real locale/OAuth facts, policy
   selection, inactive/degraded behavior, cache isolation, generation rollover,
   and the durable cross-replica behavior before promotion beyond
   `boundary_ready`.
   **Depends on:** a composed server runtime and representative request fixtures.
   **Done when:** targeted Rust middleware/port tests provide reproducible
   runtime evidence for every published read and fallback profile.

5. **Extend channel-aware proof points only with owner evidence.** New domain
   reads must use the already resolved `ChannelContext`, local tests, and local
   documentation; they must not introduce a second channel-selection mechanism.
   **Depends on:** the consuming module's public contract.
   **Done when:** the proof-point verifier and affected module docs identify the
   same resolved-channel source and visibility behavior.

6. **Defer richer target or connector taxonomy until pressure is concrete.**
   Do not add speculative target types or connector abstraction merely to expand
   the model.
   **Depends on:** a demonstrated runtime/product need.
   **Done when:** a new type has resolution semantics, migration ownership,
   operator UI implications, and focused contract tests.

## Admin catalog pagination

Native and REST bootstrap now call the same owner read. `channel_page` and
`policy_page` are independent one-based page numbers (20 rows each); an omitted
or zero page starts at one, and an out-of-range page clamps to the last page.
Optional `channel_id` and `policy_set_id` retain tenant-owned URL selections as
one additional row per list, without changing totals or fetching any foreign rows.
The rule editor separately reads the lightweight channel choices, without settings
or relations. Mounted browser verification for both transport profiles is pending.

## Verification

- `npm run verify:channel:admin-boundary`
- `npm run verify:channel:fba`
- `npm run verify:channel:resolution-contract`
- `npm run verify:channel:proof-points`
- `cargo test -p rustok-channel-admin --test tenant_scope_contract`
- `cargo check -p rustok-channel-admin --features ssr`
- `cargo check -p rustok-channel --lib`
- `cargo test -p rustok-channel --lib`
- `cargo test -p rustok-channel invalidation_generation --lib`
- `cargo test -p rustok-channel sqlite_triggers_advance_generation_and_replay_preserves_it --lib`
- `cargo test -p rustok-server channel_cache_invalidation --lib`
- `cargo test -p rustok-server --test channel_cache_architecture_guard`
- `cargo test -p rustok-server --test channel_cache_resolved_value`
- `RUSTOK_CHANNEL_TEST_POSTGRES_URL=postgres://... cargo test -p rustok-channel --test postgres_invalidation_generation -- --ignored --nocapture --test-threads=1`
- `RUSTOK_CACHE_REAL_REDIS_URL=redis://... RUSTOK_CACHE_REDIS_SERVER_BIN=/usr/bin/redis-server cargo test -p rustok-server --test channel_cache_resolved_value -- --ignored --nocapture --test-threads=1`
- `RUSTOK_CACHE_REAL_REDIS_URL=redis://... cargo test -p rustok-server redis_publication_drives_remote_replica_readiness_recovery --lib -- --ignored --nocapture --test-threads=1`
- `RUSTOK_CACHE_REAL_REDIS_URL=redis://... cargo test -p rustok-cache --test real_redis_hardening -- --ignored --nocapture --test-threads=1`
- `cargo clippy -p rustok-channel --lib -- -D warnings`
- `cargo xtask module validate channel`
- `cargo xtask module test channel`
- Targeted policy-lifecycle and migration-invariant tests.

## References

- [Host cache contract inventory](../../rustok-cache/docs/host-cache-inventory.md)
- [Cache operations and recovery runbook](../../rustok-cache/docs/operations.md)
- [Multilingual database contract audit](../../../../docs/architecture/database-multilingual-audit.md)

## Change rules

1. Keep resolution precedence and policy ownership in this module.
2. Keep durable generation allocation in the same database transaction as the
   channel mutation; PubSub must never become the source of truth.
3. Update local docs, `rustok-module.toml`, server middleware docs, and route
   selection documentation with a public contract change.
4. Update this status block and `docs/modules/registry.md` with an FFA/FBA
   boundary change.
5. Keep channel base rows language-neutral; tenant-visible display copy belongs
   to locale-attributed owner translations.

## Periodic release verification handoff

- Cycle: `cycle-001`
- Status: `blocked`
- Last verified at (UTC): `2026-07-31`
- Scope inspected: `channel ownership and transport boundaries; authenticated/resolved tenant equality across all Channel Admin native endpoints; tenant-scoped reads/writes; OAuth and policy relation integrity; default/active/primary selection concurrency; host claim uniqueness; durable invalidation and migration replay; cache dimensions; multilingual database contract`
- Findings: `P0=1, P1=5, P2=0, P3=1`
- Fixed in this pass: `merged PR #2671 / main commit dabb11a321ad02935e98dacbdcd7e59eef2cb65f so all sixteen authenticated Channel Admin native endpoints require AuthContext.tenant_id == TenantContext.id before settings:manage/modules:manage admission, return a static denial on mismatch and retain both ids only in structured diagnostics; added rustok-channel-admin tenant_scope_contract source regression; PR #2469 still stages DB-owned single-default, single-active-policy and single-primary promotion, tenant-scoped host claims, cross-tenant OAuth/policy guards, fail-fast historical preflights, replay-safe claim rebuild, SQLite transaction seal and cfg(test)-only legacy OAuth fixture normalization`
- Remaining risks or blockers: `P1 channel-display-name multilingual cutover remains open; draft PR #2469 is still based on old main, currently reports non-mergeable and has no accepted same-SHA format/compile/migration/PostgreSQL/Redis evidence; permanent channel cache and composed runtime evidence remain pending; local clone/build remains unavailable because github.com DNS resolution fails`
- Evidence: `PR #2671 exact two-file patch and source-contract test prove tenant equality precedes permission admission at every authenticated Channel Admin endpoint; owner service, REST/native adapters, ChannelReadPort, navigation consumer, resolution pipeline, all channel migrations, durable invalidation tests, SeaORM migration transaction behavior, cache workflow, migration workflow and multilingual database audit were inspected; draft PR #2469 remains source evidence only`
- Next action: `reconcile PR #2469 onto current main without weakening its fail-closed migrations, run channel-admin tenant-scope compile/test plus channel migration/cache gates on one SHA, fix every channel-specific failure, then implement channel translation ownership before closing-gate completion`
- Resume command: `cargo test -p rustok-channel-admin --test tenant_scope_contract && cargo check -p rustok-channel-admin --features ssr && cargo xtask module validate channel && cargo xtask module test channel && cargo test -p rustok-channel --lib`


## Co-located active identity adapter — 2026-12-24

The portable `ActiveChannelSelectionPort` has one
[owner-native reader](../embedded/README.md) for selected co-located
composition. The Channel runtime reuses it, and the read-only Pricing
standalone process selects it directly without Channel writes, migrations,
Events or the full Channel service. PostgreSQL uses the existing guarded
active-selector relation; SQLite supports the equivalent exact identity lookup.
The service claim, tenant, expiry budget, active status and normalized pair
are enforced; ambiguous stored identities are refused, never arbitrarily
selected. No new transport, schema or public contract was introduced.
 Verification: 106 owner library tests and two direct adapter tests (SQLite
and real PostgreSQL 16.13) passed. The PostgreSQL fixture also rejects a
temporary table shadow and verifies recovery after its removal. The standalone
Pricing process exercised the exact selected adapter before its Product RPC.
The existing Channel service test fixture had a missing selector import;
that pre-existing test-only compile error was repaired. Channel's other
owner-runtime and embedded transaction-contract layout blockers remain.
