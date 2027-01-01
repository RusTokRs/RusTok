---
id: doc://crates/modules/rustok-events-module/docs/implementation-plan.md
kind: module_plan
language: en
status: in_progress
last_reviewed: 2026-08-05
---

# Events runtime adapter implementation plan

## Scope

Keep the `events` module registration, manifest, and module-owned admin package
boundary cycle-free while the canonical event and delivery implementation
evolves in its owning crates.

## Current State

- `EventsModule` registers the required delivery capability. Events owns the
  deployment-wide profile and publisher resolver; the host composes and
  supervises the admitted implementation. Outbox and Iggy are alternatives
  behind Events, not independent event entry points.
- Events owns publisher route admission and readiness verification, including
  initial Iggy stream checks, journal configuration and reverse-cutover proof
  construction. The host supplies the connector, runtime worker authority and
  consumer composition, and owns task/connector lifecycle. Events has no
  migrations of its own. Iggy publisher and module delivery supervisors,
  Outbox relay, Outbox and owner receipt retention workers now live in Events.
  The physical DLQ observer also lives in Events under `iggy-worker`; the host
  retains registration, stop and join ownership and the health projection.
  The historical `outbox_iggy` route alone admits physical scans.
  Events owns the local SQL delivery target, its error accounting and relay
  runtime configuration/readiness/metrics access. Root events carried in a
  contract envelope use acknowledged delivery, not the memory broadcast path.
  Outbox operator listing and audited replay now delegate to the Outbox owner
  through Events; the server retains route admission, authentication, and HTTP
  projection. Events supervises Iggy module cursors for both the standalone
  journal and historical Outbox drain routes; the owner consumers retain
  durable completion and exact cursor ACK. Both routes stop admission during
  idle receive, recheck stop before starting effects, and finish admitted
  effects before cursor close. Source regressions for historical-route receive
  admission are authored, not executed. Product refresh and Social Graph
  Index now use the same Events receive/stop admission helper; it preserves
  idle and receive failure results and never cancels admitted owner work.
  Forum Search and Social Graph delegate the neutral receipt lookup, claim,
  one physical publication and confirmed-send settlement to Events. The host
  supplies the connector-owned store and policy. Events derives neutral identity
  from the actual admitted consumer group and verifies a published receipt before
  ACK, shares the bounded acknowledgement-only retry loop, and settles post-ACK
  bookkeeping best-effort. Social Graph supplies its owner preparation callback.
  The domain processor retains
  semantic DLQ receipts, owner-specific ACK preparation and terminal
  decisions. Forum Search checks the exact physical poison receipt before
  re-entering typed owner ingress. Published/acknowledged receipts recover by
  ACK only, while reserved/publishing receipts remain on their original
  poison path even when owner validation later changes. Social Graph also
  consults neutral physical receipts before typed projection, so decoder or
  schema changes cannot switch a prior neutral choice to Index or owner DLQ
  work. A newly validated envelope supplies the owner Outbox retention
  preparation before Events ACK; unresolved sends still require reconciliation.
  Conversely, Social Graph checks owner DLQ receipts by exact physical source
  before selecting a neutral result on raw redelivery. Terminal owner receipts
  recover ACK only; reserved requires compatible decoding, publishing waits or
  requires reconciliation. Owner/neutral conflicts fail closed. Canonical
  PostgreSQL owner and guarded-neutral reservation paths now share a
  transaction-scoped physical-source fence and check the competing store on
  the reservation transaction. No broker I/O occurs under the fence. Mixed
  old/new workers and direct unguarded writers are not covered; stop old
  workers for deployment. Added an independent PostgreSQL concurrency fixture
  (owner wins, neutral wins, concurrent claim) and SQLite exact-source
  settlement/ACK regression. Broker-delivered Index admission also takes the
  fence, commits its positive physical completion with Index and Outbox, and
  both poison stores reject it. A PostgreSQL fixture holds a positive
  completion transaction on a separate connection, checks the neutral claim
  cannot finish before commit, then checks both poison stores reject it.
  Actual broker projection concurrency evidence remains open.
  Historical logical inbox rows cannot be safely mapped to physical sources.
  Raw positive-result ACK recovery now checks exact coordinates and SHA-256
  before neutral poison selection, prepares owner retention, and uses Events
  ACK without projecting or publishing again. Recovery execution evidence and
  source-incarnation-bound replay floor/compaction remain open. Social Graph
  server startup pins the physical receipt namespace to the verified Events
  route before opening a cursor. Fresh groups bind once; different routes and
  legacy unbound physical history fail closed. The owner now provides an
  offline attested adoption command with durable evidence digest and
  transaction-local receipt write exclusion. Automated historical provenance
  verification, route transition and live PostgreSQL verification remain
  pending. Durable CAS pause/resume and worker generation checks now close
  new intake on the bound route; already admitted work may settle. A pause
  is not a drain proof, and resume cannot reauthorize an older generation.
  The Events facade now exposes a strict read-only paused group drain
  observation: zero members, complete retained history, exact tail ACKs,
  repeated identity/offset checks and persisted message/offset policy.
  The owner now records generation-bound coordinated observations through
  the offline Events observer, combining broker tails, receipt coordinate coverage,
  owner/neutral settlement and canonical Outbox or closed journal WAL checks.
  The owner CLI now records/shows/revalidates the exact observation without
  starting or modifying the broker. The record is historical, not a cutover
  capability; commit-time revalidation and external quiescence remain necessary.
  Retain positive completions without TTL until a replay boundary is proven.
  Events settles the three specialized cursor close results without
  losing an earlier terminal failure; ACK, retry and DLQ policy remain intact.
  Events admits cursor opening against shutdown for all three consumers and
  owns the sealed cursor factory. The server completes Social Graph owner
  retention preparation, then keeps the opaque cursor handle in its worker;
  the Social Graph processor contains no cursor, receive, shutdown or physical
  send operation. It invokes Events-supplied ACK and poison callbacks only
  after durable receipt checks. Forum Search, Product Index and Social Graph
  all open through `EventRuntime`. The host event factory installs a private
  `IggyConsumerRuntime` into that value; raw Iggy handles are no longer
  published in `ServerRuntimeContext`.
  Notifications now receives its SQL event source through a shared port;
  Events owns the source entity, page selection, row locking and consumer
  acknowledgement adapter. The host still composes the historical SQL intake
  worker and its decoder. The standalone Iggy path is unchanged.
  `outbox-worker` and `iggy-worker` expose the independent worker implementations;
  both reuse `receipt-retention`, which uses existing owner receipt storage
  and clock fences without linking the full SQL relay for Iggy. The shared
  storage dependency and existing receipt schema names remain intentional.
  `profile-control` enables both plus historical cross-backend cutover.
  `profile-read` exposes persisted profile lookup without either backend. The host registers their handles, supplies the stop
  watch and joins them before connector shutdown. Shared stop admission
  remains in `rustok-runtime`. Events also owns the retry/DLQ/retention
  policy types and resolves their execution configuration, while the host
  retains its existing serialized configuration envelope. Events owns the
  runtime value, journal transport and module-route construction, and local
  and historical broker-only relay construction. The standalone route
  constructors are exposed under their respective publisher/worker features;
  `EventRuntime` is available with either worker feature and rejects
  readiness for unsupported profiles. Only historical routes and cross-backend
  profile changes require `profile-control`. The existing server still uses
  the combined feature; independent server composition is not complete.
  Events opens the configured Iggy connector and compensates unpublished
  startup failures under a bounded cleanup grace. It checks stop before
  connection and after setup settles; cancellation is not a fallback. Module
  listener dispatch and durable completion receipts are Events-owned; the
  transport crate no longer invokes the business EventBus. The host
  resolves configuration, checks stop again after journal admission, publishes
  the graph under its registration fence and drains the registered connector.
  Source regressions cover stopped/closed admission and invalid configuration;
  runtime verification remains pending.
- Canonical schemas and validation remain in `rustok-events`. Outbox owns its
  transactional queue and Iggy owns its PostgreSQL logical journal.
- Leptos and Next admin packages are present, while live transport parity and
  production Iggy evidence remain in progress under the canonical Events plan.
- The Next package exposes a client-safe registration entrypoint separately
  from its server page and API exports. The package declares its host i18n
  dependency, while server translations are resolved by the host route and
  passed into the package boundary.

## Neutral poison identity cutover

- Source implementation: the connector migration scopes the receipt primary
  key and UUID lookup to the consumer group. Events derives a group-scoped
  broker publication UUID for neutral poison, and the receipt stores that
  identity before a send. Existing receipts retain their original publication
  UUID and state; the migration does not authorize replay.
- Preserve the physical delivery UUID and exact bytes. Scope receipt identity
  and all receipt lookup, claim, settlement and inspection authority to the
  consumer group. Retain the source-coordinate uniqueness fence within each
  group. Do not turn an identity conflict into a retry or successful ACK.
- Define a stable, separately identifiable DLQ publication per group. Preserve
  the actual publication identity of existing receipts, including unresolved
  publishing claims; a new identity or lease expiry must never authorize
  replay of a previously attempted send. Migrate without dropping or
  resetting durable results.
- The connector and Events boundary are source-wired. Direct lower-level
  broker proof fixtures and retained evidence require reconciliation with the
  group-scoped runtime before they can prove the replacement design.
- Required evidence: two independent groups terminalize the same physical
  malformed delivery without interfering; each group still rejects UUID or
  byte conflicts; existing receipts survive upgrade; confirmed-send
  settlement failures and ambiguous sends retain their no-republish
  guarantees; PostgreSQL and the supported broker profile exercise restart
  and acknowledgement for both groups. This cutover remains open.

## Single-transport native builds

Events is required; one durable delivery transport is sufficient. Outbox and
Iggy are deployment choices, not tenant modules to toggle or stages of the
same steady-state pipeline. Keep transaction-coupled publication and reject
a configured transport that the binary does not support. Historical work
must drain on its pinned route; it must not trigger a fallback.

The target dependency direction is from platform owners, server, installer,
and storefront to the transport-neutral Events capability only. Future
implementations (e.g. RabbitMQ) must preserve atomic publication,
acknowledgement, retry/replay, readiness and cutover. No additional broker is
currently implemented or selectable. Outbox and Iggy are supplied at deployment
through the Events contract, not exposed as platform dependencies. Removing
a direct import does not prove that the linked transport is gone: inspect
transitive dependencies and the native installation path as well.

Runtime selection already separates the two active paths, and Outbox admin
queries require an admitted Outbox writer. The Events database adapter now
offers independent `outbox-publisher` and `iggy-publisher` build features,
independent worker features, and a backend-free profile reader. Current server
still enables the combined `profile-control` feature. Full server
separation remains open: the shipped manifest still requires the Outbox
module. Remove that requirement together with the native installer and
migration closure, rather than only hiding a module in the UI. Verify both single-transport builds and their clean
installations: Outbox without an Iggy process or journal, and Iggy without
Outbox queue tables or workers. Check the normal Cargo dependency graph for
both builds as well as startup, rollback, and durable delivery after restart.

## Released-successor retirement destination

The shared settlement coordinator now delegates target execution-policy
admission, local resume verification and profile selection to a closed
internal target contract. Outbox is the sole implemented destination.
The original source, owner, neutral receipt, profile and broker/WAL fences
and the atomic retirement/profile write remain in the same order and
transaction. This refactor does not add a selectable transport, change the
operator command, migrate independent Module Build consumption away from
Iggy, or certify the cutover.

Remaining work: complete the selected backend lifecycle, explicitly admit
and restore required subscriptions for any additional destination, verify
delivery continuation after restart, and remove combined host/installer
dependencies only when each supported profile has execution evidence.
Do not introduce placeholder backend variants or automatic fallback.
Source change only; scoped compile and full multi-owner PostgreSQL/broker
verification remain pending.

## Same-route delivery recovery

Events now shares the stop-aware reopen admission between the WAL publisher
and host module-topic workers. The resource is reopened on its existing
admitted route and group. An opening operation is not cancelled mid-flight;
after it settles, a stopped or closed watch refuses the replacement and
closes it without resuming delivery. A previous publisher run/close failure
or cursor close failure is superseded only by a successfully admitted
replacement, not by a shutdown signal. Failed late cleanup retains both
diagnostics. Durable replay identity, offsets and WAL checkpoints are
unchanged. Source regressions are authored but unrun; live reconnect and
restart evidence and cross-backend subscription restoration remain open.

### Subscription restoration admission

The Iggy connector observes the physical group around SDK cursor
initialization and rejects a known group that changes or disappears during
the join. Running successor-boundary verification uses the physical topic
ID for offset reads, then revalidates the saved group and partition identity.
Concurrent ordinary progress is allowed; neither check seeds or resets
offsets. Generation 2 still uses the immutable released inventory, and
generation 1 retains its deployment-owned first-join contract. Durable
generation-1 identity after a lost group, metadata-preserving broker
restores, and cross-backend subscription restoration are not solved by
these observations. Source regressions are authored but unrun.

The connector now retains a connection-local pin for the admitted physical
group ID across cursor reopen attempts and verifies it before exposing
delivery and before ACK. A known missing or changed group is refused
rather than recreated. Concurrent successful joins must agree on the pin.
An explicit connector reconnect or process restart loses this in-memory
pin; it is not the generation-1 durable registry.

The accepted [subscription identity contract](../../../../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md#subscription-identity-and-recovery)
requires durable generation-1 admission and controlled historical adoption.
The Iggy journal now has an immutable singleton first-generation inventory,
an explicit offline fresh enrollment command, and runtime/settlement
verification of enrolled groups. The command refuses nonempty publication
or completion history and requires a stopped, drained journal plus pristine
physical groups observed twice. Existing unregistered installations retain
their deployment-owned startup contract during this staged rollout.
Completion rows alone cannot establish group identity or prove that pending
offsets survived.

Historical adoption is now implemented in the supported server composition
as a distinct immutable admission kind. Events requires exact non-host group
coverage, checks Forum Search owner heads, Module Build settlement and the
paused Social Graph receipt/drain observation, verifies all neutral receipts
and exact host/WAL settlement, then re-observes the same broker before
recording the existing physical groups and acknowledged tails. No target
route, successor reservation or offset write is necessary. The stored
historical tails become minimum offsets for future admission and settlement.
Unknown owner groups and incomplete history refuse adoption. This records
a new settled baseline; it does not prove an unrecorded original group ID.

Initial subscription preparation now precedes the first publisher binding:
the offline command seals pristine groups on an untouched unbound
checkpoint; identical pre-binding retry rechecks the original operator,
route and inventory. Events startup verifies the configured groups without
joining them; the publisher checks the complete physical inventory before
and after acquiring the slot and binds at the exact initial WAL floor.
New first bindings cannot bypass this preparation.

The installer now explicitly selects Outbox or Iggy in its typed plan. The
shared persistence adapter verifies the requested migration inventory and
Events database writer before schema/session mutation and again before
seed. Iggy requires a pre-admitted journal with open writer admission and
generation-appropriate durable subscription evidence. This is a database
admission gate, not a broker readiness check or automatic provisioning.

Next: wire explicit broker topology/group provisioning, checkpoint
preparation and publisher admission into the existing installer executor
and host adapters. Then enforce the durable binding for already bound
generation-1 startup after supported adoption. Generation-2 release
evidence remains its own authority. Compile, migration, restart and live
multi-owner evidence remain open.

## Host-global authority boundary

Events delivery and Iggy connector controls are host-global. They must never
infer authority from a routed tenant, tenant `SETTINGS_*` permission, OAuth
application or wildcard, built-in tenant role, default tenant, or magic UUID.

The source contract now separates authority and issuance from tenant identity:

- `rustok_api::HostAuthorityContext` is a typed request context with explicit
  `Read` and `Manage` levels and a required non-nil operator actor;
- the server authenticates a dedicated high-entropy
  `X-RusTok-Host-Token` against SHA-256 digests in host-owned
  `RUSTOK_HOST_AUTHORITY_CREDENTIALS` configuration;
- tenant OAuth applications, scopes, metadata, roles and permissions do not
  participate in that credential policy;
- Axum middleware removes the raw header on success and denial before
  downstream dispatch;
- native `#[server]` requests receive only the typed request extension;
- HTTP GraphQL consumes the same already authenticated typed authority from a
  request-task-local scope and never re-reads the header or host configuration;
- GraphQL WebSocket upgrade tasks inherit no host authority and fail closed;
- `event_delivery_configuration_native` requires host read authority before
  resolving `SharedEventDeliveryControl`;
- `update_event_delivery_profile_native` requires host manage authority and
  writes the configured operator actor to the update audit path;
- the separate Iggy native configuration read requires host `Read` rather than
  tenant `SETTINGS_READ`;
- the separate Iggy native configuration mutation requires host `Manage`, uses
  the configured host actor for audit, and independently binds authenticated
  tenant id to the routed tenant before accessing tenant-owned secrets;
- matching host-global System and Settings GraphQL operations use the same
  authority levels and tenant-secret ownership rule;
- `scripts/verify/verify-host-global-authority-boundary.mjs` locks credential
  ownership, one-shot removal, typed transport scope and guard-before-resource
  ordering across Events native, Iggy native, System GraphQL and Settings
  GraphQL.

The operational format, token-generation guidance and overlap rotation procedure
are documented in `apps/server/docs/host-authority.md`. PR #2735 merged the
source implementation as
`1ce83819b077ef6e0df009fd5675f556315ef63a`; superseded PR #2726 is historical
staging only. Issue #2680 remains open until same-SHA compile/unit/source
evidence and live denial/admission, rotation, revocation and replica-parity
evidence are retained.

## FFA/FBA status

- FFA status: `in_progress`
- FBA status: `in_progress`
- Structural shape: `core_transport_ui`
- Evidence:
  - module registration and manifest boundary are cycle-free;
  - module-owned Leptos and Next packages are colocated with the adapter;
  - the Next host imports only the client-safe registration entrypoint during
    shell composition, so server-only page exports cannot enter the client
    module graph;
  - canonical event/runtime verification remains tracked by `rustok-events`;
  - Events UI exposes the two target profiles (`outbox` and `iggy`). The
    connector and journal must be ready to save Iggy. Installations draining
    `outbox_iggy` can still see that profile in their status;
  - source inspection proves host-global Events and Iggy controls require a
    separate host-owned credential and typed authority context.
- Last verified at (UTC): 2026-08-05
- Owner: Events module maintainers

## Milestones

1. **Retain host-operator execution evidence.** Run the source guard, server/API
   unit tests, server/events/Iggy-admin compile checks and live HTTP/native
   denial/admission, rotation, revocation, audit-actor and multi-replica probes
   for issue #2680.
2. Keep adapter metadata and module-owned UI placement synchronized with the
   canonical Events capability.
3. Complete native/GraphQL/Next transport parity in the canonical Events plan.
4. Replace delegated health with composed live readiness only when host runtime
   context can be injected without reversing dependencies.

## Delivery diagnostics

For the [platform roadmap](../../../../docs/roadmaps/platform-delivery.md#diagnostics),
start with one existing Outbox consumer. Prove the same observations
separately for an admitted Iggy route before claiming parity.

- [ ] Correlate the owner commit, durable capture, delivery attempts,
  registered listener, match, consumer effect and acknowledgement through
  existing envelope and receipt identities. Show the last confirmed step
  and any unknown or expired evidence. Keep host-global reads behind
  host authority and tenant-owned observations scoped to their caller.
- [ ] Exercise successful processing, no applicable consumer, policy skip,
  missing required binding, retry pending, terminal failure, dead letter
  and successful replay. Inject a crash between effect and acknowledgement.
  Check the owner effect once after redelivery. Transport success alone
  cannot establish an updated projection.
- [ ] Use [Blog to Search](../../rustok-search/docs/implementation-plan.md#blog-delivery-diagnostics)
  as the projection case. Keep payloads out of reports and correlation
  identifiers out of metric labels. Reuse the existing registries.

## Native database publisher contract separation (2026-12-25)

On base `c729990154`, CodeGraph reported 17 database publisher caller links
and 87 affected symbols for `DatabaseEventWriter`. The Product standalone
service and Modules owner transaction infrastructure linked the entire Events
runtime to use the same database resolver. Their existing CLI/owner APIs and
selected database delivery profiles do not need a separate Events module
runtime. Extract the canonical resolver, transport creation and transaction
writer unchanged into `rustok-events-embedded`. The Events owner keeps its
profile admission, host selection and worker lifecycle, and re-exports the
same native types/functions for host compatibility. Product/Modules consume
the native support package directly under their original feature profiles.

All resolver/transport and writer bodies were independently compared against
the original source (whitespace-normalized equality); no admission or
fallback logic was rewritten. Both Outbox/Iggy features and the transaction
fence remain intact. Locked normal/build trees for Product service and
Modules no longer contain `rustok-events-module`; strict Product layout and
the Events host storage / Product Index relay source guards pass. The fresh
CodeGraph resolves `database_publisher` (9 direct caller links) and
`database_transport` (7); source cross-check is essential because re-exports
reduce reverse visibility (`DatabaseEventWriter` impact 21 instead of 87).
Native two-feature SQLite tests passed 2/2, including a missing Outbox schema
failure and owner transaction rollback/commit:
`cargo test --locked --offline -p rustok-events-embedded --features
outbox-publisher,iggy-publisher --lib`. Retained Events publisher tests also
passed 5/5 (`cargo test --locked --offline -p rustok-events-module --features
outbox-publisher,iggy-publisher --lib publisher::tests`), including connector
admission and Iggy-to-Outbox fallback rejection. The unchanged standalone
Product binary compiled (`cargo check --locked --offline -p rustok-product
--features service --bin rustok-product-catalog-service`). Native all-targets,
all-features Clippy passed with `-D warnings`. Modules' build passed with
`cargo check --locked --offline -p rustok-modules --features iggy-publisher --lib`.
The Iggy-only regression passed 1/1 (`--no-default-features --features
iggy-publisher --lib`), confirming no uncompiled Outbox fallback. The separate
Outbox-only tests passed 2/2 (`--no-default-features --features
outbox-publisher --lib`). Ten focused Rust tests passed across the three
native profiles and the retained Events runtime profile tests. No real broker
or PostgreSQL profile cutover was exercised in this slice. No independent broker/production deployment or new
Events owner admission is claimed.

## Verification

- `node scripts/verify/verify-host-global-authority-boundary.mjs`
- `cargo test -p rustok-api host_authority -- --nocapture`
- `cargo test -p rustok-server host_authority --lib -- --nocapture`
- `cargo check -p rustok-events-module`
- `cargo test -p rustok-events-module`
- `cargo check -p rustok-iggy-connector-admin --features ssr`
- `cargo check -p rustok-server --lib`
- `cargo xtask module validate events`
- `cargo xtask validate-manifest`
- Live native/HTTP GraphQL regressions: no header, wrong token and ordinary
  tenant admin denied; `read` admitted only for reads; `manage` admitted for
  reads/writes with the configured audit actor; Iggy mutation requires matching
  tenant authentication; WebSocket denied.
- Rotation/revocation regressions: old/new overlap succeeds during rollout and
  the removed token fails on every replica after rollout.

## Update Rules

- Do not move canonical event schemas into this adapter.
- Do not move outbox or Iggy delivery persistence into this adapter.
- Do not infer host-global authority from a default tenant, magic tenant UUID,
  tenant `SETTINGS_*`/`LOGS_*` permission, built-in tenant role, OAuth app,
  scope, metadata or wildcard.
- Do not store raw host tokens in repository files, application settings, tenant
  rows, logs, URLs, browser storage or issue comments.
- Remove the raw host credential before downstream handlers and expose only the
  typed authority context after admission.
- Keep GraphQL WebSocket host authority deny-by-default unless a separately
  reviewed revocation-safe handshake/revalidation contract is added.
- Keep local FFA/FBA status synchronized with the central readiness board.
- Track event-contract and delivery milestones in the canonical
  `rustok-events` plan rather than duplicating them here.

## Periodic release verification handoff

- Cycle: `cycle-001`
- Status: `blocked`
- Last verified at (UTC): `2026-07-31`
- Scope inspected: `Events Admin native delivery-profile configuration/update authority; separate Iggy Connector Admin native configuration/update authority; SharedEventDeliveryControl and SharedIggyConnectorControl ownership; host-global System and Settings HTTP GraphQL operations; tenant OAuth app administration and secret rotation; middleware and GraphQL WebSocket composition`
- Findings: `P0=2, P1=1, P2=0, P3=0`
- Fixed in this pass: `retained the typed host read/manage context; replaced the unsafe tenant-OAuth-client allowlist design before merge with a server-owned opaque credential whose raw token is supplied only in X-RusTok-Host-Token and whose SHA-256 digest, non-nil audit actor and level live only in RUSTOK_HOST_AUTHORITY_CREDENTIALS; added constant-time comparison, bounded parsing, duplicate-hash rejection, overlap rotation, native/HTTP GraphQL composition and WebSocket denial; manual review then removed the raw host header before downstream dispatch and replaced GraphQL credential revalidation with request-scoped typed authority; the final surface sweep moved the separate Iggy native read/write adapter from tenant SETTINGS_* admission to host Read/Manage, used the host actor for audit, and retained authenticated/resolved tenant equality for tenant-owned secret access; PR #2735 merged these source fixes as 1ce83819b077ef6e0df009fd5675f556315ef63a`
- Remaining risks or blockers: `same-SHA formatting, compile, unit and source-verifier evidence are pending; live ordinary-tenant denial, explicit read/manage admission, audit actor, rotation/revocation and multi-replica parity are not retained; issue #2680 remains open until those gates pass`
- Evidence: `source files, unit regressions, the boundary verifier and operator runbook are merged at 1ce83819b077ef6e0df009fd5675f556315ef63a; PR #2735 exact-head jobs were queued at merge and are not claimed as passed; Rust-host smoke remained in its pre-build migration phase; no pull-request workflow runs are currently returned for the merge commit; connector-only local execution remains unavailable because github.com DNS resolution fails; superseded PR #2726 is not merge-SHA evidence`
- Next action: `collect any completed PR #2735 exact-head result without treating queued jobs as evidence, then retain live HTTP/native admission, denial, rotation, revocation, audit and replica evidence before closing issue #2680`
- Resume command: `node scripts/verify/verify-host-global-authority-boundary.mjs && cargo test -p rustok-api host_authority -- --nocapture && cargo test -p rustok-server host_authority --lib -- --nocapture && cargo check -p rustok-events-module && cargo test -p rustok-events-module && cargo check -p rustok-iggy-connector-admin --features ssr && cargo check -p rustok-server --lib`

- Social Graph physical cursor identity is now separate from the logical
  Outbox obligation; the host opens the exact group carried by preparation.
  Existing namespace and receipt formats are unchanged. Successor selection
  remains gated on a durable, revalidated transition and target admission.

- Social Graph now reserves a unique successor physical group under the
  revalidated old pause and immutable drain evidence. Operator CLI supports
  select/show-successor. The reservation has no runtime activation authority;
  target broker admission, offset initialization and atomic switch remain pending.

- Social Graph target admission now observes a pristine reserved group on the
  independently admitted target route and records its boundary while
  revalidating the predecessor drain. Operator CLI supports admit/show-target.
  Nonempty targets and stored offsets are rejected, not seeded or reset.
  Atomic activation, source-route rebinding and live verification remain pending.

- Atomic closed namespace handover is implemented at the SQL owner layer.
  Both boundaries are re-observed before the transaction; exact stored
  evidence and source settlement are required under locks. The predecessor
  is retired and the successor starts closed. No operator commit command
  or production activation is available before source-release integration.

- A shared publisher route cannot be rebound using Social Graph evidence alone.
  Events now exposes a standalone journal-wide read-only rebind preflight:
  every canonical event topic, mandatory host group, declared owner groups,
  stable broker inventories, pristine target positions, closed WAL and host
  completion coverage. It does not check every owner's semantic settlement,
  change checkpoint authority, or release publication. A deployment inventory
  and coordinated owner handovers are required before any global route change.

- Journal-wide rebind preflight now requires one owner settlement port for
  each observed non-host topic/group on both routes, with a bijective mapping.
  Unknown, omitted, duplicate and host-group claims fail closed. All owner
  checks run under a shared maintenance transaction before the global neutral
  and WAL checks. Social Graph implements this port against its existing
  durable reservation and evidence. Other owner ports and trusted host
  composition are still required before any publisher mutation.

- Forum Search now supplies an offline owner settlement adapter in the server
  composition layer. Forum owns the locked revision ledger/counter scan;
  Search owns inbox and checkpoint verification. Every tenant head must
  match the exact revision and event ID, with no extra checkpoints or
  unresolved inbox rows. Canonical group reuse is possible only without
  neutral receipt history under the global check. This is not yet wired into
  an operator release workflow; module-build and other owners remain pending.

## Selected Outbox relay runtime (2027-01-01)

The prepared SQL delivery graph still constructs the actual native routed
Outbox participant under existing admission rules, then supplies the selected
`rustok-outbox-ports::SharedOutboxRelayRuntimePort` to `RelayRuntimeConfig`.
Supervisor and telemetry use that handle; no native worker fallback or second
relay is constructed. The worker checks returned bounded/durable outcome
counters and keeps the original cooperative stop/join behavior. Native local
route creation and resume preflight remain in delivery composition, not the
worker. Both existing delivery routes retain their identities.

Remaining native policy admission, retention and historical broker drain
must be separated before removing the Outbox root. Iggy Connector is a
separate owner boundary. The selected-handle slice does not certify live
PostgreSQL/Iggy profile cutover.

Scoped verification: 186 passing Rust cases (97 Events profile-control, 81
native Outbox, seven portable and one SQLite clone-pass integration), eight
ignored. The clone-pass fixture explicitly checks foreign tenant rejection
before any claim, then uses a platform service identity for two concurrent
selected passes. Outbox FBA, the locked owner table, provider runtime-order
and its mutation fixture, retention/metrics, Marketplace listing event,
money query/index and Blog/Comments relay source checks pass. Broader Inventory
source and database concurrency checks retain exactly their baseline HEAD
failures (17 Inventory source/digest pins, two Forum/Comments source pins), not
regressions introduced by this slice. No live PostgreSQL/Iggy acceptance.
Locked offline production checks also passed for `rustok-outbox-service`
(`service` feature) and `rustok-server --no-default-features` library plus the
`event_bus_runtime_guard` test target. The latter was compiled, not executed.
The portable normal/build graph excludes Outbox native, SeaORM, SQLx and Iggy.

## Selected Outbox retention (2027-01-01)

The configured native retention participant is selected once during runtime
preparation. `OutboxRetentionRuntimeConfig` holds its exact bounded policy and
`SharedOutboxRetentionPort`; the supervisor invokes that port and validates the
result without native reconstruction or a second report DTO. Independent
owner-receipt pruning continues to use the storage capability and the same
canonical report shape; no Iggy event-queue tables are required. Existing
cooperative shutdown, bounded retry and failure metrics remain. The native
Outbox root remains for execution policy, route composition and broker drain.

Verification: 247 passed Rust cases (98 Events profile-control, 81 native
Outbox, nine portable, 58 storage and one SQLite permanent publication
identity regression); ten ignored. Actual selected retention refuses a foreign
tenant, mismatched policy and missing deadline before pruning an acknowledged
row; the valid request deletes once and a later sweep reports zero. The
substituted selected response test refuses a foreign policy without fallback.
Strict Outbox FBA, locked owner table, runtime-order mutation fixtures,
retention/metrics and relay source checks passed. Locked offline receipt-only
Events (no native Outbox in the normal/build graph), standalone Outbox service
and core server library plus mounted event delivery test-target compilation
passed. No live PostgreSQL/Iggy execution or deployed acceptance claimed.

## Selected relay policy admission (2027-01-01)

The host selects `RelayAdmissionBinding<DatabaseTransaction>` once from the
configured relay policy and Outbox owner. Events' SQL graph preparation borrows
its own transaction, validates exact evidence before committing, and refuses
withdrawal or mismatched evidence before preparing effects or opening a
broker. Online profile reversal uses the same port before the profile/journal
fences, and offline successor retirement uses it in its existing transaction
before owner/source fences. Failed admission explicitly rolls back the startup
or online admission transaction; offline settlement has its existing rollback
path. SQL claim authority and persistent policy/CAS readback are unchanged.
Iggy-only startup does not invoke relay admission. Remaining root edges are
historical broker drain / route composition and Iggy Connector.

Verification: 203 distinct passing Rust cases (100 Events profile-control,
81 native Outbox, ten portable, 12 SQLite direct-SQL integrations), eight
ignored. Selected native admission binds and rolls back with the caller;
withdrawal and foreign tenant leave the policy unbound; a substituted response
from the actual startup path rolls back the already-bound policy before
preparing effects. All 12 SQLite integration cases pass after repairing seven
stale fixtures: BLOB UUID predicates that previously matched zero rows,
consistent timestamp encoding, stable live-claim time budget and refusal of
terminal-state replacement. No production trigger or retention/claim fence
was relaxed. Strict FBA, locked owner table, source guards and portable purity
passed. Locked offline standalone Outbox service and server library plus
`event_bus_runtime_guard` test target compiled with `mod-forum,mod-social_graph`
(including actual offline retirement host composition). No live PostgreSQL/Iggy
or deployment acceptance claimed.

## Selected local route and shared drain (2027-01-01)

The host supplies the native `OutboxRuntimeFactory` through the portable
associated-type composition contract. Events passes its acknowledged decorated
target, database and admitted policy; the factory selects the exact persistent
`server-local` route and configured retention participant, without performing
SQL or starting a worker. The returned local runtime binds the exact policy and
route before graph publication. Withdrawal refuses preparation before database
or effects; a substituted route cannot publish a graph. A failed construction
after successful relay policy admission does not undo that separate, durable
policy fence. Historical broker-only drain construction is still native.

Queue drain and commit-time local resume are canonical shared native storage
contracts, not Iggy client operations. The former `IggyCutover` forwarding
methods are removed. Both online and offline reverse profile transitions
reuse the combined borrowed `verify_local_resume_in_tx` check: queue drain
locks, then historical cutover lock, then completion-schema and outstanding
route checks; the profile transaction keeps all locks. Standalone CLI and
source settlement reuse the same queue drain. Startup local resume remains
the distinct read-only check (pending local rows are allowed).

Scoped verification: 250 passing Rust cases (101 Events profile-control,
81 Outbox, 10 portable, 58 storage), ten ignored. Actual local graph rejects
a withdrawn or substituted factory; the shared drain regression refuses
missing completion storage within the borrowed transaction and admits the
repaired settled queue. Strict Outbox FBA, the locked owner table, portable
normal/build purity, retention/metrics, runtime-order and mutation fixtures,
cache (34 invariants) and both Pages delivery source guards pass.
Standalone Outbox service and server library with `mod-forum,mod-social_graph`
plus `event_bus_runtime_guard`, `tenant_cache_architecture_guard` and
`tenant_generation_delivery_gate_guard` test targets compile (not executed).
No live PostgreSQL/Iggy or deployed acceptance claimed.

## Selected historical broker drain (2027-01-01)

The host selects `OutboxHistoricalFactory` alongside the local factory.
Events supplies the already-admitted broker, listener bus, effect decorator
and exact admitted relay policy; no second connector is opened. The native
owner constructs a broker-only relay and selected route authority from one
target. Source and target retain the persisted `server-iggy-fanout:<fingerprint>`
and `server-iggy-broker:<fingerprint>` identities. Withdrawal refuses before
storage/effects; mismatch after broker opening triggers the existing bounded
connector cleanup path and preserves failure evidence. The persisted historical
profile remains read-only for draining, not a selectable delivery mode.

Events no longer constructs or imports the native broker delivery, cutover
or module cursor. Group selection, initialization, opening, bounded idle
receive, reconciliation and shutdown use the selected in-process contracts.
Native owner code retains the existing initialization SQL, receipt registration,
source verification, acknowledged effects, broker acknowledgement and
reconciliation sequence. The cursor request/evidence binds the route pair,
group, topic and complete event-type inventory. Mismatched opened cursor
is closed before refusing admission, with cleanup failure kept visible.
Stop remains cooperative: once admitted, effects and cursor commit finish
before closing; reconnect reuses the same selected route and scope. No RPC
or whole-operation timeout cancels an admitted effect.

The last Events -> Outbox production root reference is the DLQ administration
facade; that contract requires its own selected owner cut before updating root
counts. Iggy Connector remains a separate owner boundary.

Verification: 195 passing scoped Rust cases (103 Events, 81 Outbox, 11
portable), eight ignored. Actual graph preparation refused withdrawn historical
factory before database/effects; selected cursor scope substitution closed the
opened cursor and retained a close error. Strict Outbox FBA, locked owner
table, portable normal/build purity, retention/metrics, runtime-order mutation
fixture, cache (34 invariants), Translation prerequisite and Pages source
guards passed. The broader Inventory source guard retains exactly the 13
failures reproduced from HEAD (Search and persistence pins), no new failure.
Standalone Outbox and server `mod-forum,mod-social_graph` library plus
`event_bus_runtime_guard` and `tenant_generation_delivery_gate_guard` test
targets compiled; no live PostgreSQL/Iggy broker execution or deployed
acceptance claimed.

## Selected DLQ administration and Outbox root removal (2027-01-01)

DLQ read and replay use the defining storage-free `OutboxDlqPort`. The host
binds the actual native owner to its admitted SQL writer, and withdrawal
removes that selection. HTTP still admits the current Outbox writer and
logs:read / logs:manage credentials; there is no native fallback in the
controller or Events. The normalized filter, effective tenant per row,
exact request, bounded count and sort order are checked before return.
Owner SQL retains the canonical tenant column precedence and existing
payload fallback; the proof uses the same SQL projection. Count and
page remain in one read snapshot, now owned by Outbox.

Replay validates the exact context and UUID idempotency key. The selected
native owner retains the sole generation/CAS, credential/role lock order,
receipt and append-only audit protocol. A native authority callback borrows
the real transaction; deadline expiry is checked at existing admission/
settlement fences without cancelling an admitted mutation. A returned
receipt proves the original command and requeued generation, not current
event state. Exact replay and live credential revocation remain mandatory.

Events removes the former DLQ facade and native Outbox normal/build
dependency. The owner is a dev-only fixture; serving host selects native
Outbox and explicitly enables its Iggy implementation. Locked architecture
inventory: 71 owners, 47 ports, 62 requirements, 100 public edges, five
owner-root pairs. Four are historical Flex DDL requirements; Events -> Iggy
Connector remains the next real runtime boundary.

Verified: 196 passing scoped Rust cases (103 Events, 81 Outbox, 12 portable),
eight ignored. Native receipt tests now execute through the selected port,
including retained success/refusal, credential denial and rollback; selected
list verifies the filtered total and rejects a foreign request. Portable test
rejects foreign row/empty-page evidence, a substituted receipt and conflicting
caller key/actor. Strict FBA, locked owner table, both Events normal/build
profiles without native Outbox, portable purity, DLQ/relay/retention guards,
runtime-order mutation fixture, cache (34 invariants) and Pages guards passed.
Standalone Outbox and server `mod-forum,mod-social_graph` library plus
`event_bus_runtime_guard` and `tenant_generation_delivery_gate_guard` targets
compile. No live PostgreSQL/Iggy or deployed acceptance claimed.

The additional filtered server lib test invocation
`controllers::admin_events::tests` was stopped during dependency codegen to
preserve the local filesystem's remaining 20 GiB; it did not reach test
execution. The server production and test-target checks above are verified,
but the actual server-lib credential/withdrawal tests are still unexecuted.

## Selected Iggy connector settings (2027-01-01)

The defining `rustok-iggy-connector-ports` package publishes existing control
DTOs, operator interface and a portable singleton settings port. Events
retains platform/profile selection, secret resolution scoped to the owner
tenant, normalized form validation, and active-versus-desired comparison.
The serving host chooses the real native provider after manifest admission;
installed but withdrawn settings authority fails closed. Core-only hosts
never read connector settings or resolve credentials.

The native owner performs read and serialized update/readback, preserving
the external secret reference and owner across bundled-mode saves. The provider
validates exact actor, tenant, singleton and admitted update; a suppressed
write cannot return success. Read and write deadlines are bounded, but
started mutation settlement is not cancelled. These are transaction-local
update proofs, not durable command replay. The owner owns SDK validation
and bounded connect/close probe, with no topology mutation. The selected
in-process adapter converts the existing IggyConfig using the canonical
ConnectorConfig conversion; resolved passwords never enter stored DTOs.
GraphQL and Leptos control adapters consume the defining portable DTOs.

Events still imports native Iggy Connector for neutral poison receipts and
offline reconciliation. No root removal is claimed in this slice. The
locked inventory is 71 owners, 48 portable packages, 62 manifest requirements,
101 public edges and five owner-root pairs.

Verification: 163 scoped Rust cases passed (105 Events profile-control,
57 native Connector, one portable), four ignored. Installed withdrawal and
foreign singleton fail before storage/probe; foreign readback actor refuses
a bundled save. The actual SQLite owner preserves the previous external secret
owner and reference; a suppressed SQL update is refused and leaves the
original settings unchanged. The portable projection also rejects a changed
retained reference, exact foreign secret-owner admission and singleton
substitution. Strict Connector FBA layout, locked table, portable purity,
SSR dependency graph without native Connector/SDK, Events host-storage,
Connector source, Outbox FBA, runtime-order and cache source guards pass.
The host-global authority guard retains exactly two baseline HEAD markers
for Events delivery configuration read; the broader poison receipt guard
retains exactly six baseline markers for the existing migrations feature and
Social Graph calls. No regression introduced; next poison-receipt cut must
reconcile its in-scope markers. No live broker or deployed acceptance.

Locked offline compilation also passed for the isolated `rustok-iggy-connector-admin`
SSR library and `rustok-server --no-default-features --features mod-forum,mod-social_graph`
library plus `event_bus_runtime_guard` test target (compiled, not executed).

## Selected neutral poison receipt runtime (2027-01-01)

Forum Search and Social Graph host workers carry the selected
`SharedConsumerPoisonReceiptPort`; Events' sealed consumer protocol accepts
only the portable authority, not a concrete native store. Social Graph's
owner decision guard is still installed during host composition, preserving
the shared physical-source fence. Exact lookup evidence gates new typed
projection or acknowledgement, and the claim projection gates external
publication. First retained diagnostics and publication identity come from
the actual claim transaction; a rejected proof cannot authorize an ACK or
send. Confirmed broker publication still settles the same receipt, with
owner preparation and physical acknowledgement in the original order.
The native Connector dependency remains for offline reconciliation,
owner-specific poison fences and inspection; no root-pair removal claimed.

Scoped tests: 183 passed, four ignored across Events embedded/runtime,
Iggy Connector and its public port. Strict owner FBA and the canonical
locked Cargo summary pass: 71 owners / 48 ports / 101 public edges /
5 runtime owner pairs. Dedicated neutral poison, retained evidence and
Events host-storage guards pass. No new errors in the six wider historical
source/evidence guards compared with HEAD.
The real `mod-forum,mod-social_graph` server profile, event runtime guard,
both Forum poison fixture targets, and Connector/Social Graph PostgreSQL/Iggy
fixtures compiled with locked offline Cargo. Runtime execution of those
PostgreSQL/Iggy integration fixtures remains pending.

## Selected poison inspection and owner claim guard (2027-01-01)

The Events facade no longer exports the native inspection/guard types.
Social Graph's host observer consumes the selected count-only Iggy port and
rejects substituted group evidence (including zero counts); installation
withdrawal does not construct a fallback. The Social Graph owner exports
its borrowed transaction claim guard directly through the defining Iggy
port; the host composes the one native receipt store. A mismatched guard
admission is rejected before any reservation. The original source fence,
owner result checks and receipt persistence remain atomic. Offline
reconciliation and reverse owner-choice fencing remain native.

The locked table is now 71 owners / 48 ports / 102 public edges /
5 owner-root pairs; Social Graph gained the defining Iggy port import.
186 scoped Rust cases passed, four ignored; dedicated observer, inspection,
receipt, host-storage and strict FBA checks passed.
Connector and Social Graph PostgreSQL fixture targets and the real
Forum/Social Graph server profile including the event runtime guard
compiled. No live PostgreSQL or broker runtime acceptance is claimed.

## Selected global reconciliation and reverse source fence (2027-01-01)

All four global neutral reconciliation call sites (closed inspection,
closed rebind, released global verification/retirement and historical
adoption) now use the host-selected `NeutralReceiptReconciliationPort`
on the same borrowed transaction. One canonical tail collector rejects
zero/duplicate coordinates even for pristine partitions. The complete
phase, historical/current tails and every target/current group are bound
to the returned proof before continuing. The native owner acquires the
original receipt-table lock and checks complete visibility and terminal
state for both phases. No Events-owned native global settlement calls
remain; per-group Social Graph offline checks still use the native receipt
store facade. The reverse fence is no longer re-exported by Events.

188 scoped Rust cases passed, four ignored; source and locked FBA guards
passed. The table remains 71 owners / 48 ports / 102 public edges /
5 owner-root pairs because per-group Social Graph offline queries still
require the native Connector facade.
All affected Connector/Social Graph PostgreSQL-Iggy fixture targets and
real server profile including event runtime guard compiled. Group-specific
offline reconciliation remains the final native receipt-store facade.

## Selected per-group reconciliation and Iggy Connector root removal (2027-01-01)

Social Graph's remaining history, pending, write-exclusion and exact-tail
checks use the selected defining `NeutralGroupReceiptPort`; the host
composes its actual native implementation, with immutable group/phase
projections checked before admission or offline settlement. Both Events
root and embedded support removed their native connector facade and
normal/build declaration (dev-only fixtures remain). The locked graph
records only **P iggy_connector, outbox** for Events. Genuine lower-level
Iggy transport still uses Connector at host infrastructure, not a
cross-module native service call. Counts 71 / 48 / 102 / 4; the remaining
four direct owner-root pairs are Auth, Commerce, Forum and Product's
historical Flex schema prerequisites. Independent deployment/broker and
PostgreSQL acceptance remains separate.

189 scoped Rust cases passed, four ignored; locked FBA table and direct
source guards passed. The native connector root is dev-only in both
Events manifests; the four remaining declared foreign owner roots are
Auth, Commerce, Forum and Product → Flex (historical DDL only).
The affected Social Graph PostgreSQL/Iggy fixture targets, the real
Forum/Social Graph server profile, event runtime guard and host operator
binary compiled with locked offline Cargo. No live PostgreSQL/Iggy run
or deployed acceptance is claimed.
