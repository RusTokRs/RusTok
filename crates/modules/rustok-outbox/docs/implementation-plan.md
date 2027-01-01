# Implementation plan for `rustok-outbox`

## Current state

`rustok-outbox` owns transactional event publishing, relay, retry, DLQ
semantics, and relay-worker control. The server and other modules consume this
runtime through owner contracts; they must not reimplement event delivery or
relay lifecycle.

`TransactionalEventWriter` is the object-safe write-side port for services that
already own a SeaORM transaction. `OutboxTransport` is its platform adapter;
domain operations receive the port through composition and cannot silently fall
back to non-transactional publication.

The read-only admin surface uses a module-owned core, transport facade, and UI
adapter. Native transport uses `HostRuntimeContext`. `OutboxRelayPort` uses the
canonical `rustok_api::ports` write policy and requires the `platform` tenant,
a service/system actor, a deadline, and a per-invocation idempotency key. The
key is required call metadata; repeated `process_pending_once` calls with the
same key are not durably replay-deduplicated.

The read-only operator dashboard is an accepted single-adapter owner fragment:
it has no public/headless outbox-admin contract, so its native `#[server]`
bootstrap remains the only package transport and no GraphQL fallback is added.

Tenant-facing DLQ administration is fail-closed. REST list and native counters
derive tenant scope from trusted request context, while replay requires
`logs:manage` and looks up the event by both id and tenant. Both REST DLQ
selection/replay and native counters prefer the canonical top-level envelope
tenant and consult the nested legacy tenant only when the canonical key is
absent. A conflicting nested tenant never grants visibility. Tenant admins
cannot select another tenant or inspect platform-global relay state through
these surfaces.

## 2026-12-02 Outbox hardening (source changes; runtime verification pending)

- Transactional publishing entrypoints and `OutboxTransport` write adapters now
  require `&DatabaseTransaction`; successful owner-operation receipt completion
  does too. Terminal failure and retryable receipt release require
  `&DatabaseConnection`, matching their post-rollback contract.
- Blank caller idempotency keys no longer become valid derived hashes.
- Checkpointed fanout rejects the default `unclassified` route before primary
  publication, so persisted delivery evidence cannot be reused across
  unclassified topologies.
- The global relay-control port is restricted to the `platform` tenant and
  service/system actors. Tenant-scoped callers cannot trigger a global relay
  pass or read its aggregate counters.
- The server retention batch bound now comes from the storage-owned 10,000-row
  limit. A zero polling interval fails closed instead of creating a busy loop;
  prune failures include diagnostic error details in server logs.
- Outbox crates inherit workspace lints; the CI-reported unused import is
  test-only; Outbox-owned rustfmt deltas are applied.
- The baseline `main` CI run exposed a Cargo Check failure and Outbox formatting
  failures. This source pass addresses those findings, but runtime/database
  behavior remains unverified until the new CI run and scoped PostgreSQL,
  SQLite, and Iggy tests execute.

**Still open:** remote consumer cursor-ACK bridges remain owner-specific;
`OutboxRelayPort` does not durably replay-deduplicate a repeated same-key pass
(the server worker supplies a unique per-tick key); operational adoption and
incident runbooks remain separate release work.

## FFA/FBA status block

- FFA status: `in_progress`
- FBA status: `boundary_ready`
- Structural shape: `core_transport_ui`
- FBA provider contract: `OutboxRelayPort` / `outbox.relay_control` in
  `crates/modules/rustok-outbox/contracts/outbox-fba-registry.json`.
- Static and runtime-order evidence:
  `crates/modules/rustok-outbox/contracts/evidence/outbox-contract-test-static-matrix.json`
  and `crates/modules/rustok-outbox/contracts/evidence/outbox-provider-runtime-order-smoke.json`.
- `npm run verify:outbox:admin-boundary` and `npm run verify:outbox:fba` lock
  the UI boundary, provider metadata, owner-service invocation order, and
  tenant/RBAC invariants for DLQ administration.
- The Events relay supervisor consumes `OutboxRelayPort::process_pending_once` with
  a service actor, deadline, and per-tick idempotency key; it does not invoke
  the relay service method directly.
- Transactional outbox integration tests live in this owner crate; the
  foundational `rustok-core` crate remains independent from outbox runtime
  implementations, including in its development dependency graph.
- A representative sealed Blog Comments schedule-audit PostgreSQL packet is
  retained in
  `crates/modules/rustok-outbox/contracts/evidence/blog-comments-audit-relay-postgres-source.json`.
  Its outbox-owned harness covers retry, relay-owner reconstruction, delivery
  acknowledgement ordering and attempt-budget DLQ transition for the exact
  write-once envelope identity. The maintainer evidence packet is source-ready and unexecuted.
  It does not promote FFA/FBA or close the broader durable consumer-completion gap.
  Both scenarios passed locally against isolated PostgreSQL 18.6 on 2026-12-02
  with the canonical relay and a recording target. The replacement relay waited
  for the scheduled retry, then either dispatched the original envelope or
  recorded the exhausted attempt in the DLQ.

## Open results

1. **Complete consumer-side recovery guarantees beyond acknowledged local dispatch.**
   `sys_events=dispatched` records successful completion of the configured
   `EventTransport::publish` target. In server local fan-out, that target now
   awaits primary acceptance and every matching registered root/sealed module
   handler through the acknowledged `EventBus` listener registry; the Outbox
   path does not rely on the broadcast receive queue for those handlers.
   Missing/stopped registries fail closed, and handler errors return to the
   relay while the source event remains retryable. If primary acceptance was
   already checkpointed, a retry can skip that primary effect and retry local
   handlers. This is at-least-once: a handler that succeeded before a later
   handler failed, or before relay settlement was committed, may run again.
   Handler side effects must therefore be idempotent.

   Remote broker consumer-group processing remains a separate asynchronous
   boundary. Broker acceptance and `dispatched` do not prove that remote
   consumers committed their cursor offsets or owner receipts. Generic Outbox
   retention ACKs protect only consumers that register and use the Outbox
   consumer ACK contract; an Iggy cursor ACK is not automatically bridged to
   that receipt.

   The Social Graph Index consumer now registers
   `social_graph.relation.state_changed` before opening its Iggy group. Its
   Index inbox/projection and exact tenant/type/payload-verified Outbox ACK share
   one SQL transaction. Decoded DLQ receipt publication and the same ACK also
   share one transaction. Schema-validation poison may release retention only
   when its candidate envelope payload matches the canonical source row. Raw
   deserialization failures still have no trusted candidate envelope and do
   not release a Social Graph Outbox hold. This closes only the Social Graph
   consumer slice; other remote consumers still require an owner-by-owner
   retention decision and bridge. Source changes remain unverified until
   scoped Rust and PostgreSQL/Iggy execution.

   **Depends on:** server event transport, `rustok-core` acknowledged dispatcher,
   remote consumer owners, and projection recovery contracts.
   **Done when:** local handler retry/idempotency and crash/restart behavior are
   executed; each remote consumer that requires source retention has a durable
   owner receipt ordered before exact cursor ACK and an explicit Outbox
   retention ACK integration; projection rebuild/replay and duplicate or
   out-of-order handling are demonstrated.

2. **Execute relay, backlog, retry, and DLQ runtime contracts.** Replace static
   evidence with targeted provider execution and fallback proof for relay
   control before any FBA promotion. The Blog Comments schedule-audit relay
   packet now supplies representative PostgreSQL harness source, but its
   maintainer execution remains pending and is not accepted runtime evidence.
   **Depends on:** a runtime-composed relay and representative delivery
   failures.
   **Done when:** transactional publish, retry, DLQ transition, degraded mode,
   and typed port errors are covered by executable tests.

3. **Prepare safe incremental operational adoption.** Define rollout,
   migration, tenant, RBAC, and security requirements that belong to relay
   control rather than to the host UI.
   **Depends on:** deployment topology and operator authorization model.
   **Done when:** staged enablement has explicit guardrails, permissions, and a
   rollback path without duplicated relay ownership.

4. **Maintain observability and incident guidance with delivery semantics.**
   Update metrics, alerting, and the runbook whenever relay/backlog/DLQ behavior
   changes.
   **Depends on:** the changed outbox runtime contract.
   **Done when:** operators can identify stalled relay, growing backlog, DLQ,
   consumer-side terminal failures, and retry failures with an owner-specific
   recovery procedure.

## Verification

- `npm run verify:outbox:admin-boundary`
- `npm run test:verify:outbox:admin-boundary`
- `node scripts/verify/verify-outbox-dlq-tenant-rbac.mjs`
- `node scripts/verify/verify-blog-comments-audit-outbox-relay-postgres-source.mjs`
- `npm run verify:outbox:fba`
- `cargo xtask module validate outbox`
- `cargo xtask module test outbox`
- Targeted transactional publish, relay, retry, and DLQ runtime tests cover
  tenant isolation and consumer recovery.

## Change rules

1. Keep transactional publishing and relay policy in this module.
2. Update root/local docs and `rustok-module.toml` with a public event-runtime
   contract change.
3. Update this status block and `docs/modules/registry.md` with an FFA/FBA
   boundary change.

## Periodic release verification handoff

- Cycle: `cycle-001`
- Status: `blocked`
- Last verified at (UTC): `2026-07-30`
- Scope inspected: `relay claim/dispatch/retry/DLQ state machine, REST DLQ list/replay, native admin counters, tenant/RBAC trust boundaries, and server local-delivery composition`
- Findings: `P0=1, P1=1, P2=0, P3=0`
- Fixed in this pass: `P0 tenant isolation and authorization: tenant admins can no longer select or inspect another tenant's DLQ events; replay now requires logs:manage and a tenant-qualified event lookup; native operational counters require tenant context and are tenant-scoped`
- Remaining risks or blockers: `P1: local module handlers are awaited before relay settlement but remain at-least-once without per-handler receipts; remote Iggy cursor ACK is owner-owned and not automatically bridged to generic Outbox retention receipts; crash/restart and projection idempotency runtime evidence remains pending`
- Evidence: `server event_transport_factory source regressions cover awaited root/sealed handlers, primary checkpoint reuse on local retry, and failure propagation; scripts/verify/verify-outbox-dlq-tenant-rbac.mjs remains part of npm run verify:outbox:fba; same-SHA Actions are required before merge`
- Next action: `review remaining remote consumer owners; define reviewed pre-registration backlog and raw-poison reconciliation; then execute local handler idempotency, relay, broker restart and exact-cursor ACK evidence`
- Resume command: `node scripts/verify/verify-outbox-dlq-tenant-rbac.mjs && npm run verify:outbox:fba && cargo test -p rustok-outbox && cargo test -p rustok-server admin_events`

## Unconditional publication row admission (2026-11-01; source only)

Unconditional root and sealed-contract publication now require exactly one affected insert
row. A suppressed/zero-row insert returns persistence failure instead of acknowledging a
mutation without its required event. The existing separate write-once `ON CONFLICT` path
still reads/correlates an exact durable envelope; zero insertion alone never proves replay.
This strengthens the canonical transport, not an Inventory-specific pipeline or schema.

Two additional pure Outbox definitions and the native I/C suppressed/missing-outbox rollback
fixtures are source only and unrun. See [Inventory source evidence](../../rustok-inventory/contracts/evidence/native-stock-outbox-source.json).
No Rust/SQL/relay or consumer durability certification follows. The transport-to-consumer
completion gap above remains open; local state/outbox atomicity is not delivery atomicity.

## Reservation sealed-fact continuation (2026-11-01; source only)

A fresh canonical transaction-only helper now lets Inventory append its sealed reservation fact
on its counter/receipt transaction. Existing relay dispatch/retry/DLQ owns delivery; no migration
or alternate queue. Server targets await explicit local sealed handlers; Iggy-first/local-ack
retry preserves the original identity and is at-least-once. Compilation, actual SQL rollback,
configured relay/Iggy receive/cursor ACK, crash/restart and DLQ evidence remain open. See the
[API](../CRATE_API.md#fresh-sealed-facts-and-local-acknowledgement-2026-11-01-source-only).

## Dispatch admission and envelope identity (2026-11-27, source only)

Refresh the exact pending claim at dispatch admission and check the remaining
lease budget before publication. Root and sealed-contract relay and storage
replay reject conflicting durable identity and populated tenant projections.
Historical null projections remain readable. Source regressions cover queued
renewal, stale claims and both envelope families. Compilation, database
contention, real target cancellation and broker idempotency remain unverified.

## Retention consumer fencing (2026-11-27, source only)

Both delivered and opt-in DLQ event deletion use the same consumer hold in
candidate selection and final DELETE. PostgreSQL serializes registry writes
with the deletion transaction using a SHARE table lock before the fresh
READ COMMITTED snapshot; SQLite serializes writers. The SQLite DLQ hold
regression was extended. PostgreSQL registration/delete contention and
runtime verification remain pending.

## Durable consumer lifecycle and acknowledgement authority (2026-11-27, source only)

Consumer registration and retirement serialize registry mutations before drain
reads. PostgreSQL retirement takes a non-blocking event-table writer fence;
SQLite reserves the writer before scanning. Drain requires matching event-type
receipts. ACK holds registry and source event authority through the owner
transaction; contention must roll back owner effects and be retried.
Unfenced transport ACK cannot complete a relay claim.
Source regressions cover retirement, wrong-type receipts and claim stealing.
PostgreSQL contention, owner rollback/retry, compilation and broker delivery
remain unverified.

## Database-authoritative lease clock (2026-11-27, source only)

Durable relay claims, retry deadlines, storage timestamps and retention cutoffs
use SQL database time. PostgreSQL uses clock_timestamp(), not transaction-start
time; SQLite uses its SQL clock. Receipt renewals and reclaims use a PostgreSQL
write-side clock expression; reclaim compares the previous token and timestamp.
Relay renewal rotates its token even within the same clock tick and counts
database wait time in its monotonic dispatch budget. Clock errors fail closed.
Relay and retention intervals are bounded to 3650 days. This does not fence
primary clock discontinuities or guarantee exactly-once broker effects.
Source regressions cover clock progress, token rotation and capped backoff.
PostgreSQL contention, primary clock discontinuity handling, retry jitter and
per-pass metrics remain pending. No compilation or tests were run.

## Relay execution and retry hardening (2026-11-27, source only)

Relay passes reserve at most max_concurrency rows across their sliding window and
advance a stable (created_at, id) cursor within the invocation. SQLite uses
parsed SQL instants for candidate ordering, cursor comparisons and claim
readback, with the event ID as the tie-breaker; PostgreSQL uses native
timestamps. The mixed-offset SQLite cursor regression source is authored,
not executed. Due/reclaim
eligibility uses one initial SQL-clock horizon. A shared pass guard serializes
clones of a relay instance, including aborted tasks until they actually exit.
Independent updated relay instances/processes share a durable schema-local
execution quota via SQL claims. Reports count the joined
durable outcomes of the specific pass, not differences of lifetime counters.
A failed or cancelled pass can have committed earlier outcomes.
Retry uses equal jitter between half the capped exponential delay and the cap
(with a one millisecond floor). Startup validates relay configuration before
connecting broker transports. The sliding window replenishes available slots without waiting for a full wave.
Regression source covers gated slot admission, concurrent clone calls,
per-pass accounting and jitter endpoints. Compilation, cancellation contention,
PostgreSQL multi-process dispatch and broker behavior remain unverified.

## Strict owner-operation lease expiry

Owner-operation receipts now enforce a strict five-minute half-open live
interval. A matching token cannot renew, lock, finalize or release an expired
receipt. Sample SQL time after acquiring the receipt write lock, recheck
expiry on reclaim and restamp fresh admission after unique-index contention.
Completion and failure use a transaction or an owner-transaction savepoint;
owner errors require rollback of the entire owner transaction. Expired release
preserves the request fingerprint for exact-request reclamation. Owners must
renew before expiry and keep owner transactions bounded; a row lock alone
does not extend the lease. External effects need owner-specific idempotency.

Source regressions cover expiry, future timestamps, stale operations and reclaimed completion. Generic finalization/release now requires TransactionTrait; cross-owner compilation and PostgreSQL lock-wait verification remain open.

## Durable temporal clock authority

The outbox_temporal_clock singleton stores the maximum committed SQL-clock
observation across process restarts. Independent relay-pass, receipt admission,
renewal/reclaim and retention boundaries advance it in a short transaction.
Owner transactions read the floor and SQL time without taking the global writer
lock. Missing schema, backward observations below the committed floor, slow
observations (>2s), host-clock steps (>100ms during observation) or SQL/host
skew outside a 2s sanity bound fail closed; host time is not a timestamp
fallback. Relay claim refresh checks its live interval after acquiring row
ownership. Event retention checks time again after the registry fence.

This is bounded discontinuity detection, not a trusted independent distributed
time service: simultaneous host/DB forward jumps, smaller jumps within the
sanity bound and a stale repeatable-read snapshot are not fully fenced.
A floor ahead of actual time blocks affected operations until time catches up
or an explicitly reviewed operator recovery is performed. Do not reset it on
startup. The floor begins at zero on migration; pre-upgrade history is not
retroactively verified. Upgrade the schema before new workers and drain old
workers that bypass the guard. A committed owner transaction may still be
subject to cancellation and ambiguous broker effects.

Migration composition and source regressions are unverified at runtime. Deployment-wide clock latching and broker ACK remain open.

## Distributed execution admission (2026-11-27)

The outbox_execution_policy singleton owns a per-database-schema budget
(max_in_flight, default 8, range 1..1024) and the shared claim_ttl_ms.
The first updated relay binds the TTL; subsequent embedded and standalone
relays must match it before starting their brokers or claiming work.
The local max_concurrency remains an upper bound, independent of the cluster
budget. Existing sys_events claimed_by/claimed_at pairs are the only durable
execution permits. Claim and refresh lock the policy before event rows;
PostgreSQL uses READ COMMITTED, a write-compatible relation reservation and
FOR UPDATE on the policy row, SKIP LOCKED for candidates and NOWAIT for
refresh. SQLite reserves the writer without updating any policy row. The
runtime does not fire synthetic singleton row updates to acquire admission;
the PostgreSQL direct-claim guard retains its write-side snapshot fence.
Claim and refresh read back the complete bound policy after event writes,
rolling back on any change to capacity, TTL or retry settings. SQLite
regression sources cover synthetic update rejection and cross-trigger policy
rewrites; execution evidence remains pending. The policy lock is released before any broker effect. Completed
claims release capacity through existing conditional state transitions.
Cancelled or crashed publications may retain reservations until expiry;
transport effects remain at-least-once and may outlive cancellation.
A sliding window replenishes a slot after a joined outcome rather than waiting
for a whole wave. Claim failures stop new admission and drain active tasks.
The pass cursor and initial eligibility horizon are preserved.

Deployment: stop and drain all old relay processes before applying
m20261127_000201_create_outbox_execution_policy. Old binaries bypass the
budget. Ensure no old in-flight publications remain before starting new
relays. Apply the migration before starting new workers; the schema helper
does not reset an existing policy. For a deliberate policy change, stop and
drain every relay, verify there are no live or ambiguous claims, then change
the singleton max_in_flight and claim_ttl_ms through controlled database
maintenance and align all runtime TTL settings before restart. No live
policy editing API is provided; online cap reduction or TTL change is not
supported. Multiple databases/schemas have independent budgets. Direct SQL
claim mutations outside the protocol, primary clock anomalies, uncooperative
transport cancellation and broker-side fencing remain outside this guarantee.

Source regression: independent relay instances sharing a two-slot budget, incompatible TTL rejection and sliding-window replenishment. PostgreSQL multi-connection contention, cancellation and migration verification remain open. No build or tests run.

## Publication identity and acknowledgement boundary (2026-11-27)

Canonical root and sealed event UUIDs now populate the Iggy message header
ID without translation. Non-UUID publication keys, including the existing
DLQ replay attempt keys, map to a fixed namespaced UUIDv5; nil UUIDs and
empty keys are rejected. The namespace and the existing partition routing
must remain stable across retries. Explicit direct-mode publication awaits
the broker reply rather than accepting background enqueue as delivery.
No-SDK external connections and publications fail closed. The dedicated
poison-DLQ path retains its existing identity and partition mapping.
The strength of the broker response still depends on topic/server durability
and the reviewed broker deduplication policy. Successful direct send is not
a physical persistence proof or consumer cursor acknowledgement. An empty
confirmation list can be legitimate (including a duplicate response); no
broker offsets or persistence guarantees are inferred. Older publications
without the header identity cannot be retroactively deduplicated. Changing
topology, partition count or broker destination requires coordinated drain
and recovery. Do not treat SDK producer idempotence as cross-process Outbox
exactly-once delivery.

The relay sends invalid stored envelopes directly to its DLQ before invoking
the target. Every target error, including validation/serialization after a
remote send or a local projection, consumes the bounded ordinary retry
budget instead of assuming there was no side effect. Timeout outcomes remain
unconfirmed and may redeliver the same identity. A successful transport
reply followed by SQL failure or process death may also redeliver; the
existing fenced SQL acknowledgement and consumer idempotency still apply.
No transaction spans the database and the broker.

Source regressions cover stable UUID/replay IDs, SDK message header, fail-closed no-SDK mode, and a post-acceptance validation failure followed by successful retry. Compilation, actual broker response and restart/deduplication-window calibration remain unverified. Existing retained runtime evidence was not regenerated.

## Consumer ACK admission and retention bounds (source only)

PostgreSQL consumer ACK reserves the source event row exclusively with NOWAIT
and reads its subscription with NOWAIT under the registry SHARE fence. This
serializes canonical ACK writers for one event without waiting while holding
owner locks. Contention requires rollback and retry of the owner transaction.
Trusted backfill may skip a missing event only for a currently registered
consumer. Live ACK still requires an existing event and exact event type.
Event and terminal-receipt pruning accept batches of 1..=10000; direct receipt
pruning also enforces the positive, at-most-3650-day window before SQL.
Source regressions are unrun; PostgreSQL multi-connection contention,
compilation and runtime verification remain open.

## Durable execution policy integrity (source only)

The append-only migration `m20261127_000202_fence_outbox_execution_policy`
and standalone owner schema install the same database guards. The singleton
cannot be inserted, deleted, replaced, truncated (PostgreSQL), change identity
or reset a bound TTL to NULL through ordinary SQL. Exact no-op reservation
updates remain valid. First TTL binding and later cap/TTL changes require
**all** claims to be absent, including expired or ambiguous claims.
PostgreSQL event claim writes take the existing policy row NOWAIT and write
it before checking live capacity; canonical relay admissions already hold
that row. The write fences stale repeatable-read admissions. SQLite serializes
writers and validates integer policy values and claim timestamp shape. Both
backends reject unbound policies, malformed claim pairs and acquisitions that
would exceed the live claim cap. Expired claims may exist for normal reclaim.
There is no second reservation table.

Stop and drain all relays, reconcile ambiguous external publications and
clear any remaining claims through reviewed recovery before this migration or
a policy change. The migration rejects missing/corrupt singleton state and
any outstanding claims; it never silently resets a policy. Apply it before
restarting workers. Offline downgrade also requires drained workers.
The guards enforce ordinary DML quota and policy integrity, not database
superuser/DDL authority, the identity of an arbitrary SQL writer that can
clear or replace a token, clock discontinuities, or fencing at a remote broker.
The PostgreSQL per-claim policy write and SQLite timestamp conversion in the
quota guard need workload measurement. Compilation, SQL migration lifecycle,
multi-connection contention and broker behavior remain unverified.

## Durable temporal authority integrity (source only)

Append-only migration `m20261127_000203_fence_outbox_temporal_clock`
and standalone schema guard the permanent clock singleton. Ordinary INSERT,
DELETE, replacement, PostgreSQL TRUNCATE, identity changes, fractional
SQLite values, decreasing floors and advances past SQL time are rejected.
Exact no-op reservations remain valid. Existing missing singletons are
not reseeded; migration validates the baseline under a writer fence.
A preexisting future floor is preserved and observations fail closed.

The guards protect the durable floor, not independent distributed time,
privileged DDL/restore or simultaneous primary/host clock jumps. Owner
transactions still do not take a shared clock writer lock. Drain old
binaries and use reviewed offline recovery; never reset at startup.
Both integrity installers now open a transaction/savepoint even for
direct standalone setup. PostgreSQL duplicate DDL errors are handled
within SQL, not by continuing an aborted transaction. SQLite and
PostgreSQL regression sources are authored; compilation, migration
lifecycle and contention evidence remain pending.

## Crash-safe dispatch attempt ledger (source only)

Before invoking a transport, the relay persists an `outbox_dispatch_attempts`
intent in a short transaction under the exact pending event claim. The attempt
UUID is local diagnostic identity; the original event UUID remains the stable
broker publication identity. At most one open attempt exists per event.
The ledger records `open`, `confirmed`, `uncertain` and `not_started`.
A transport error or timeout is uncertain, not proof of non-delivery.
Completion and event ACK/retry/DLQ are atomic. A lost claim cannot finalize
its successor. If the process dies after the intent commit, the next relay
claim closes that open attempt as uncertain, charges one retry failure and
schedules ordinary backoff or DLQ before another publish. Recovery itself is
not another external effect. A proven pre-call lease-budget failure closes the
intent as not_started and releases the claim without charging retry budget.
Both pre-intent release and intent cancellation verify the entire existing
route/checkpoint (including absence) after event and attempt writes. A rewrite
rolls back the release and preserves prior primary acceptance. SQLite regression
source covers both paths; compilation and runtime verification remain pending.
Invalid envelopes still go directly to DLQ without a transport intent.

Migration `m20261127_000204_create_outbox_dispatch_attempts` adds the owner
schema with event FK cascade and an indexed single-open-attempt invariant.
Retained event history includes its attempts; event retention cascades them.
DLQ replay resets the event retry budget, not the historical attempt rows.
This is conservative at-least-once: a crash after intent but before invocation
is indistinguishable from a crash after broker acceptance. The journal does
not establish exactly-once, broker acknowledgement durability, per-consumer
success, or protection against arbitrary privileged DML. Stop/drain old relays
before migrating and do not mix old writers with ledger-aware relays.
Regression sources are authored; compilation, SQL lifecycle and crash/remote
effect evidence remain pending.

An unclaimed transport ACK and both retention paths now also reject events with
an open dispatch intent, even if an external SQL mutation cleared the claim or
changed status. Closed attempt history still follows event retention. A known
pre-intent budget exhaustion releases its exact claim without a retry charge.
PostgreSQL/SQLite integration regression sources check outcome history,
rollback on a lost journal row, and retention of unresolved evidence; unrun.

## Transaction-bound consumer effect admission (source only)

Notifications intake serializes terminal acceptance and rejection on the
canonical source row before reading either owner outcome. PostgreSQL uses
READ COMMITTED and FOR UPDATE NOWAIT; SQLite reserves its writer before
reading. Decode uses the locked source snapshot. Acceptance writes run in
a savepoint, rolled back before a permanent rejection is persisted; retryable
errors abort the whole transaction. An existing terminal outcome is replayed
without another owner write. A legacy contradictory accepted/rejected pair
fails closed and requires reviewed reconciliation. The terminal owner
outcome, source inbox and generic retention ACK commit together. No broker
or external I/O is allowed in this transaction.

OutboxConsumer::reserve_effect_in_transaction exposes the existing exact
consumer/event receipt insertion result as a transaction-local admission:
true means a new receipt, false means an exact prior committed receipt
(or one inserted earlier in the same transaction). Perform the SQL owner
effect only on true and commit receipt and effect together; roll back on
any error. It is not a reservation that can be committed separately and
does not cover external effects, broker replay after event retention, or
unregistered consumers. Existing late ACK/backfill semantics remain intact.
This does not automatically make arbitrary module handlers idempotent.
SQLite and PostgreSQL regression sources are authored, not executed.

## Durable fanout recovery (source only)

The relay pins a delivery route per event before invoking any target
or wrapper. An incompatible route refuses delivery before external I/O; review
and drain pending/DLQ events before changing profiles or broker routing.
The server external-Iggy fanout records primary acceptance in a separate
short SQL transaction under the exact live claim and open dispatch intent.
On retry, a committed checkpoint skips the primary call and retries local
delivery. A crash between broker acceptance and checkpoint commit is still
ambiguous and can redeliver. The original event UUID remains the broker ID.
The same route also pins whether local delivery was required when fanout
first reached its validated registry. A mismatch fails closed.

Local handlers, cache rotations and other process-local effects are not
skipped on the basis of another host's success. Bundled Iggy is deliberately
not eligible for primary skipping because the configured local path is not
proof of shared durable broker identity. External configuration fingerprint
covers credential-free endpoint routing, protocol/TLS domain, stream and
serialization, not remote broker identity or retention. Replacing a broker
behind the same endpoints requires reviewed recovery; never reuse a route
checkpoint against a different broker. The standalone broker-only relay has
a distinct route from the server fanout; do not run different route owners
against the same pending queue. Generic library targets use an unclassified
route unless the host explicitly supplies a stable one.

The route and checkpoint share the event retention lifecycle, including DLQ
replay; replay does not silently discard confirmed evidence. Old relay
binaries must be stopped/drained before migration
`m20261127_000205_create_outbox_delivery_checkpoints`. No SQL transaction
spans broker I/O. This is not an exactly-once guarantee, a complete
per-handler receipt system, or a proof that the broker retained an accepted
message. Source regression tests are authored, not executed.

A changed bound route is a terminal pre-publication validation failure:
move directly to DLQ and release the exact claim without creating a new
dispatch intent. Retrying cannot change the immutable route; a charged
pending retry without an open intent violates the event-state guard.
Preserve the original checkpoint and attempt history. Reconcile the
deployment route before explicit DLQ replay. Regression source is unrun.
Checkpoint-enabled primary publication refuses without its relay task scope;
the test-only uncheckpointed transport retains ordinary direct behavior.
The server regression exercises local failure, relay reconstruction and
confirmed-primary skipping with a transport double (not a live broker).

Relay route configuration is validated before acquiring any event claim or
entering the polling loop. A wrapper cannot disable checkpointing after a
primary confirmation has been persisted for that event; the relay rejects
that invocation before primary I/O, preserving the existing checkpoint.
Focused source regressions cover both paths; execution remains unverified.

Terminal owner-operation receipt finalization rejects retryable `PortError`
values before touching storage. Owners must use `release_retryable` after
rollback for these errors; accidental terminal finalization can no longer
poison subsequent replay with a temporary outage. The focused receipt
regression is source-only and has not been executed.

## Exact durable dispatch admission (2026-11-27; source only)

Claim batches must write every selected locked candidate and read back exactly
that many claimed rows before commit. A suppressed write aborts the whole
batch. Claim renewal returns the actual row read under the new claim instead
of patching a queued snapshot in memory. Before any external publication,
route checkpoint and open attempt creation must each insert exactly one row
and match the readback identity and initial state in the same transaction.
Suppressed or altered inserts abort admission and roll back any newly created
checkpoint/intent; the pending claim remains reclaimable under its lease.
No retry is charged for this storage-admission error. SQLite source regressions
cover suppressed claim, checkpoint and attempt writes and fresh retry metadata.
This does not make arbitrary later SQL mutation safe or guarantee exactly-once.
Compilation and regression execution remain pending.

## Database-enforced delivery history (2026-11-28; source only)

Migration `m20261128_000206_fence_outbox_delivery_history` and standalone schema setup use the same
transactional installer. Attempt identity is immutable; inserts require a pending
matching claim and route, and an open attempt may close only once with an event
state consistent with its outcome. The event transition and closure still commit
in one owner transaction. A route starts unconfirmed, binds topology once and
confirms primary once under a matching open claim. PostgreSQL child writers
reserve the parent NOWAIT rather than wait in reverse lock order. Direct child
deletion while its event exists, closed-attempt reopening, checkpoint reset,
SQLite child REPLACE (including rowid collisions), and PostgreSQL TRUNCATE are
rejected. Open attempts also prevent direct parent deletion; ordinary terminal
event retention still cascades closed history. Existing history is preserved
without inventing checkpoint evidence for pre-checkpoint attempts.
These guards enforce structural transitions, not the truth of a broker ACK:
SQL with sufficient privileges can still manufacture a valid-looking transition.
Parent identity/SQLite parent REPLACE, arbitrary privileged DDL, restored backups,
and proof of retention eligibility against direct parent DELETE are separate
boundaries. Stop/drain older relay binaries before deployment. SQLite and
PostgreSQL regression sources are authored, not executed.

The idempotent transport ACK fallback now requires an unclaimed dispatched
row without any open attempt in one read snapshot. A contradictory external
status-only update cannot report successful ACK or permit retention while
unresolved evidence exists. A SQLite source regression covers this anomaly
and explicit closure/retention; execution remains pending.

## Exact dispatch outcome integrity (source only)

Relay writer fences verify the complete event snapshot. ACK, retry, DLQ and
pre-publication release read back the expected event transition before commit;
closing an attempt requires its exact claim token and verifies its terminal
record. Recovery explicitly uses the abandoned intent's token, not the new
claim's token. Fanout topology and primary confirmation also require exact
checkpoint readback. Rewritten outcomes abort the SQL transaction instead of
reporting success or silently losing retry state. No broker I/O is added to
these transactions; ambiguous broker effects still require recovery.
SQLite regression sources exercise rewritten event and attempt ACK outcomes
independently of the history guard; compilation and execution remain pending.

## Durable retryable receipt release (source only)

A retryable release changes `processing` to `released` under the exact live
lease, rotates its token and retains the original operation UUID and request
fingerprint. Only the identical request can immediately re-admit a released
receipt; a different operation or payload conflicts. Re-admission locks the
prior state and token, compares the stored snapshot, rotates the token again
and verifies the resulting row before commit. Release verifies its readback
as well. Released receipts are not terminal and are excluded from retention;
abandoned keys therefore remain reserved until the exact command completes
or an explicitly reviewed recovery is performed. This changes no schema
columns; the status is stored in the existing string column. Stop/drain old
receipt writers before rollout: older versions delete on release and do not
recognize `released`. Previously deleted fingerprints cannot be reconstructed.
SQLite source regression is extended; compilation and PostgreSQL concurrent
admission evidence remain pending.

## Immutable source event envelope (2026-11-28; source only)

Migration `m20261128_000207_fence_outbox_event_envelope` shares its installer with standalone schema setup.
The original event id, tenant projection, event type, schema version, payload
and creation timestamp cannot change through ordinary UPDATE. Retry, ACK and
DLQ replay retain that identity. SQLite forbids rowid mutation and different
physical UUID aliases; an exact-key duplicate INSERT (including REPLACE) is
suppressed without changing the original row or cascading its history. This
preserves the existing write-once readback/conflict protocol and unconditional
inserts still require one affected row. The unique normalized UUID index rejects
preexisting alias collisions at migration rather than discarding history.
PostgreSQL legacy tenant backfill considers nested tenant only if the top-level
key is absent, leaves nil tenant unprojected and does not rerun after the guard.
This is not retrospective repair of previously incorrect projections.

Parent deletion now requires a terminal, unclaimed event and all registered
consumer ACKs. PostgreSQL requires READ COMMITTED and takes the registry SHARE
fence NOWAIT in a direct delete, avoiding a blocking reverse lock order;
SQLite serializes writes. Existing open-attempt protection remains in force.
Retention queries exclude claimed rows. Configured retention age and failed
retention enablement remain enforced by the application, not by these SQL guards;
a privileged direct terminal DELETE can still bypass the age policy. At this historical migration boundary event IDs
could be reused after lawful pruning. The subsequent permanent event identity
authority below closes that gap for extant and newly admitted UUIDs. No claim
of protection from arbitrary DDL or restored backups.
Drain writers before migration. PostgreSQL/SQLite regressions are authored;
compilation, migration and contention execution remain pending.

## Durable event retention policy (2026-11-28; source only)

Before candidate selection PostgreSQL reserves the registry SHARE, parent and
cascade ROW EXCLUSIVE, and identity/clock ACCESS SHARE relation modes with
NOWAIT under the retention policy fence. After locking the bounded parent
batch, it prelocks the exact attempts, checkpoints and consumer receipts with
FOR UPDATE NOWAIT in a fresh READ COMMITTED snapshot. A busy child or relation
aborts the current event-delete transaction before any cascade; the caller
can retry. Busy parent rows are still skipped. This does not bound independent
clock/policy admission, arbitrary external triggers or privileged maintenance.
PostgreSQL regression source covers locked oldest rows, child rows and relation
write admission; compilation and runtime verification remain pending.


Migration `m20261128_000208_create_outbox_event_retention_policy` and standalone schema share a singleton
`outbox_event_retention_policy`. A database starts unbound: event deletion
fails closed until the first valid pruner binds the delivered and optional DLQ
windows. A NULL failed window means keep DLQ indefinitely. Every later pruner
must match both windows (whole milliseconds, 1..=3650 days), including on an
empty queue. Local batch size and cadence remain independent. Before every
bounded event delete, the pruner rechecks the durable values under the policy
writer lock, then takes the consumer registry fence and event locks. The SQL
DELETE trigger independently enforces the enabled window, event age and SQL
clock floor. PostgreSQL direct DELETE takes the policy row SHARE NOWAIT and
requires READ COMMITTED; SQLite uses its serialized writer. Previous consumer,
claim and open-attempt holds remain mandatory. The singleton cannot be deleted,
replaced, truncated or reset to unbound, and schema setup never reseeds it.

For coordinated reconfiguration, stop/drain all retention workers, review the
new deletion horizon and update both windows in a controlled SQL transaction
on the existing singleton, align runtime settings and restart. An old worker
with mismatched settings fails closed rather than overwriting policy. Direct
SQL with policy-write authority can still change windows; this is not a
privilege boundary. Stop old binaries before migration. Owner-operation
receipt retention remains a separate, not yet durably bound contract. Event
status and dispatched_at mutation, privileged DDL/restore, and independent
clock discontinuities are separate remaining boundaries. SQLite/PostgreSQL
regression sources added; compilation and runtime evidence remain pending.

## Exact initial event persistence (source only)

Fresh root and sealed-contract inserts require one affected row and exact
readback of the complete initial event model, including pending status, zero
retry count, absent claim and canonical payload. Write-once contract inserts
check the fresh-write path separately from an existing identity replay.
Standalone root publication holds one SQL transaction through insert/readback
and commit. Owner transaction append errors require rollback of the owner
transaction; no external I/O occurs in these checks. A rewritten insert cannot
be acknowledged as a successful fresh event. Existing duplicate replay still
compares canonical facts rather than regenerated timestamps or trace metadata.
SQLite regression source covers rewritten standalone and owner-transaction
inserts; compilation and execution remain pending.
## Database-enforced event state transitions (2026-11-28; source only)

Forward migration `m20261128_000209_fence_outbox_event_state` installs the
same event-state guard in PostgreSQL and SQLite. New rows must enter as pristine
`pending` events. While pending, only a monotonic claim acquire/rotate/release,
a retry charged against one open dispatch intent, a terminal validation or
dispatch failure, or a valid delivery transition is accepted. Delivery requires
the exact current open attempt, or the legacy unfenced ACK path on an unclaimed
row with no open attempt. `dispatched_at` cannot be rewritten after delivery.
The only terminal-to-pending edge is DLQ replay with closed attempt history,
zero retry count, cleared retry metadata and no live claim.

Retry deadlines are bounded relative to the claim time; the retry counter fails
closed at its integer limit. The trigger reads attempt history without taking
child-row locks, preserving parent-event-before-attempt lock order. Claim
timestamps cannot be backdated or renewed with the same token. ACK and admin
DLQ replay now retain their SQL transaction through exact readback; concurrent
replay has a single conditional-update winner.

The guard enforces the legal state graph, not caller identity or broker truth:
a database principal able to issue a structurally valid transition can still
forge a plausible outcome. Arbitrary privileged DDL, restored backups, and
external broker ambiguity remain separate trust boundaries. Drain old writers
before migration. PostgreSQL/SQLite regression sources were updated or added;
compilation and execution remain pending.

## Exact owner-operation receipt transitions (source only)

Fresh admission verifies the inserted receipt before and after restamping its
lease following possible unique-index contention. Renewal and terminal success
or failure compare the full persisted model to the expected transition before
commit, including request identity, token, timestamps and result/error payload.
Terminal readback mismatch explicitly rolls back the nested receipt savepoint;
callers must still roll back the entire business transaction on receipt error.
PostgreSQL acquires the exact receipt row with FOR UPDATE NOWAIT; SQLite reserves
the writer with a zero-row write. Neither lock path fires receipt row UPDATE
triggers merely to acquire ownership. Contention is retryable. Nonterminal rows
with terminal payloads or completion stamps fail closed. SQLite regression
source models rewritten admission, renewal, success and failure; compilation
and runtime execution remain pending. This is not yet a DB-level immutable
receipt history or durable receipt retention policy.

## Durable consumer registry and ACK integrity (2026-11-28; source only)

Migration `m20261128_000210_fence_outbox_consumer_receipts` and standalone
schema setup share the same PostgreSQL and SQLite installer. Registry rows
are immutable; deletion requires a drained event type and matching receipts
for every extant source event. Consumer receipts require the exact source
event and active subscription on insertion, cannot be updated, and can be
deleted only after their parent is gone. PostgreSQL TRUNCATE is rejected.
SQLite exact-key duplicate INSERT/REPLACE preserves the original fact;
conflicting rowid replacement is rejected even with recursive triggers off.
Migration validates existing identity and source linkage and fails closed on
inconsistent history; previously retired subscriptions need not be recreated.

Canonical registration and fresh ACK require one affected row and exact
readback under the existing registry/source locks. An exact prior ACK is
recognized before INSERT; a suppressed new INSERT cannot masquerade as a
prior effect. Retirement also verifies the affected count. PostgreSQL direct
receipt insertion uses registry SHARE NOWAIT, source FOR UPDATE NOWAIT and
subscription FOR SHARE NOWAIT; registry retirement requires READ COMMITTED
and the event-table SHARE NOWAIT fence. SQLite serializes writers.
Stop/drain writers before migration and reconcile any rejected legacy data
offline; no automatic rewriting or deletion of ACK history.

A structurally correct ACK remains a trusted assertion by the owner. A role
with arbitrary INSERT access can fabricate a matching ACK without performing
the effect; generic Outbox cannot inspect another owner's private tables.
The caller must commit the owner effect and ACK together or roll back both.
External effects, credential isolation, event identity after retention and
consumer recovery remain separate boundaries. SQLite/PostgreSQL regression
sources are authored; compilation, migrations and contention tests are unrun.

## Durable owner-operation receipt authority (source only)

The forward migration `m20261128_000211_fence_outbox_owner_receipts` and standalone setup install immutable request identity, immutable terminal outcomes, a guarded processing/released/terminal state graph and a separate durable receipt-retention singleton. Fresh receipts start processing; creation time is no longer restamped after insertion (only the live lease is renewed). An insert delayed past its lease must roll back and retry. SQLite ignores scoped-key insert collisions rather than allowing REPLACE to erase history; UUID aliases and conflicting rowids are rejected. Admission checks the preserved request after a zero-row insert. Terminal receipt deletion requires the enabled durable window, matching SQL time floor and terminal completion age; nonterminal receipts cannot be deleted, and PostgreSQL TRUNCATE is rejected. The first retention invocation binds either a positive whole-millisecond window or indefinite retention; configuration mismatch fails closed. Pruning locks policy before receipt rows and rechecks SQL time after candidate locks; reverse-order PostgreSQL direct DELETE uses NOWAIT. Reconfigure the existing policy only with drained pruners and aligned settings. Old binaries must be stopped before migration; invalid legacy receipt shapes require offline reconciliation rather than automatic data loss. Structurally legal DML is still a trusted assertion, not proof of owner effects or an independent privilege boundary. SQLite regression sources updated; compilation and runtime verification remain pending.

The receipt-retention scan has a partial `(completed_at, id)` terminal-row
index. PostgreSQL regression source now also exercises immutable terminal
outcomes, disabled/changed retention policy, reverse-order direct DELETE
under policy contention and preservation of released request identity. This
is an authored, unexecuted test, not PostgreSQL runtime sign-off.

## Exact temporal observation and transport ACK admission (source only)

Independent clock observations reserve the singleton using PostgreSQL row
ownership or a SQLite zero-row writer reservation, without firing a synthetic
row UPDATE. The observed millisecond must be read back exactly before commit;
a suppressed or rewritten advance is an error, not durable clock evidence.
The unclaimed transport ACK reserves the event relation in ROW EXCLUSIVE
mode NOWAIT before PostgreSQL FOR UPDATE NOWAIT (SQLite writer reservation).
It then admits dispatch history and clock relations in ACCESS SHARE mode
NOWAIT before sampling SQL time and compares the full expected event model
before commit. This avoids implicit table-lock waits and a late UPDATE lock
upgrade while holding the source row. PostgreSQL regression source covers
source relation, write-mode upgrade, attempt history and clock contention.
Contention is retryable
at the caller; an existing claim or open intent still blocks the ACK. This
prevents an ACK waiting on source ownership from backdating retention age.
Neither path acquires a global clock writer lock while holding event or owner
rows. SQLite fault-injection and PostgreSQL source-contention regressions are
authored, not executed. Independent clock jumps and privileged DDL/restore
remain outside this guarantee.

## Durable shared retry policy (source only)

Forward migration `m20261128_000212_bind_outbox_retry_policy` and standalone
schema setup extend the existing execution-policy singleton with the complete
retry tuple (maximum attempts and base/capped backoff in whole milliseconds).
No second policy lock is introduced. The first updated relay binds the tuple
alongside the TTL; all later startup, claim and refresh admissions require
exact equality. The binding is read back before commit. A mismatch fails
before transport I/O or a new claim. Local polling, batch size, concurrency
and publication timeout remain process controls within the shared admission
bounds; publication timeout parity is not asserted by this tuple.
Ordinary SQL cannot partially bind, reset or change retry settings while any
claim remains, even expired. Drain all old relays and reconcile outstanding
claims before migrating or reconfiguring; old binaries do not enforce the new
tuple. Align every relay's settings after coordinated SQL reconfiguration.
Existing pending retry counts and deadlines are preserved; the new budget
applies to subsequent charged failures. This is a canonical relay contract,
not proof of broker effects or validation of arbitrary direct SQL outcomes.
SQLite/PostgreSQL regression sources cover mismatch and reconfiguration;
compilation, migration and execution remain pending.

## Permanent event identity authority (source only)

Forward migration `m20261128_000213_reserve_outbox_event_identities` and
standalone setup add `outbox_event_identities`, a permanent UUID-only
reservation table without a cascading foreign key. All extant event UUIDs
are backfilled under the event writer fence; previously pruned IDs cannot
be reconstructed. An AFTER INSERT trigger reserves the winning physical
source UUID in the same transaction, with unique-key enforcement and exact
readback. Rollback releases the reservation together with the source write.
There is no global singleton or broker I/O in this path. SQLite normalizes
UUID representations, uses a WITHOUT ROWID primary key and explicitly
rejects duplicate reservations even through INSERT OR REPLACE/IGNORE.
PostgreSQL uniqueness also fences stale-snapshot reinsertions.
Ordinary UPDATE, DELETE and PostgreSQL TRUNCATE of reservations are rejected;
new reservations require their live source, and source deletion requires
its reservation. Retention removes payload, attempts, checkpoint and ACK
history as before but not the UUID. Live exact replay retains its current
contract. After pruning, every attempted publication of that UUID fails
closed (contract write-once returns Unavailable, not successful replay):
there is no payload evidence to classify equality or a different request.
A stale ACK cannot acknowledge a resurrected source. Permanent UUID storage
grows with publication volume; it retains no payload, tenant or actor fields.
Capacity monitoring, legal retention review and independent backup/restore
continuity remain operational requirements. Stop/drain writers for migration;
privileged DDL, prior pruned IDs and restored snapshots are not fenced.
SQLite/PostgreSQL regression sources are authored; compilation and runtime
verification remain pending.

## Last-effect dispatch admission (source only)

A relay task installs an event-ID-scoped admission fence through the neutral
`rustok_core::events` transport boundary. Before the target is invoked, and
again after Iggy producer setup immediately before direct send, the fence
checks the exact pending source snapshot, live SQL lease and open attempt.
The server fanout also checks before entering each required local delivery
leg, including a leg reached after skipping a confirmed primary. A shared
monotonic deadline bounds the awaited transport and every admission check;
SQL locks are released before invoking external or local delivery. The event
row is reserved without synthetic row updates; PostgreSQL reserves its write
relation mode and row NOWAIT, SQLite reserves the writer with a zero-row UPDATE.
A refusal before target entry closes the exact intent as not_started when
still owned; after target entry failures remain uncertain. The event UUID
and existing primary-confirmation semantics do not change.

The fence is task-local, does not propagate into spawned work, and does not
change direct non-relay caller behavior. Adapters must await their effect,
not detach publication. This is a last-controllable-boundary check, not a
broker-issued fencing token: a pause after the check, SDK internal retries,
already transmitted messages, asynchronous handler execution, broker
replacement and loss of broker deduplication history remain possible.
No claim of exactly-once delivery or cancellation of a remote effect is made.
Regression sources are authored, including expired deadline, wrong event ID,
lost claim and fanout restart; compilation and live-broker evidence are pending.

## Observed broker topic incarnation (source only)

Connector startup admits the actual topic ID, creation time and sorted
partition ID/creation-time set, checks the configured partition count against
broker metadata and rejects duplicate partition IDs. Publication requires an
admitted topic, verifies its observed incarnation before and after producer
initialization, and disables implicit stream/topic creation on the send path.
Explicit startup topology provisioning remains supported; it cannot rebind an
already admitted topic in the same connector. Bundled delegates to external.
IggyTransport binds its route fingerprint to the configuration and observed
incarnations; embedded and standalone Outbox use distinct canonical route
keys. Embedded fanout verifies the admitted topology even when primary
publication is skipped on a committed checkpoint. An incompatible bound
route is quarantined, not silently rewritten or resolved by ordinary DLQ replay.
Broker credentials, message counts and offsets are not part of the fingerprint.

Metadata is an observed incarnation, not a cryptographic cluster identity,
broker-issued fencing token or evidence of retained deduplication state.
Metadata-preserving restore, history eviction, broker changes after the
last check, routing-algorithm changes and SDK reconnect races remain outside
this guarantee. The dedicated deterministic DLQ publisher has its separate
existing routing contract and is not covered by the new send checks. Source
regressions authored; compile and live Iggy tests pending.

## Stable partition routing authority (source only)

Ordinary tenant-keyed publications use the single connector-owned
`tenant_partition_index` function, with algorithm
`siphash13-zero-utf8-ff-mod`: SipHash-1-3 with keys (0, 0), over the exact
UTF-8 partition-key bytes followed by byte 0xff, then unsigned 64-bit digest
modulo the nonzero configured partition count. The result is a zero-based SDK
partition index; one-based connector receipt/log numbering is a separate
projection. Tenant UUID keys retain the existing canonical string encoding.
The pinned siphasher dependency is already present in the lockfile. No
standard-library Hash/DefaultHasher behavior is part of the new wire contract.
The algorithm is defined by its exact byte contract and fixed vectors,
not by Rust's standard-library implementation.
Fixed regression vectors cover UUIDs, UTF-8, multiple counts and zero count.
Zero partition count is rejected by the canonical function; callers must
handle absence explicitly. No compatibility helper remains.

The canonical Outbox route fingerprint includes actual configuration,
observed topology and the routing algorithm, without revision tags.
Reconcile incompatible persisted route bindings before delivery; do not rewrite
checkpoints or infer equality from an unknown historical hash. Unbound rows
use the current route without rewriting their UUID. A partition count change
still requires coordinated reconciliation. This is not a migration of broker
messages or consumer offsets, nor a proof of historical ordering/deduplication.

The deterministic poison-DLQ path intentionally retains its separate
numeric UUID modulo mapping (one-based connector number), with explicit
zero-count rejection and fixed vectors. It is not changed to tenant routing.
Source tests added; compilation, live Iggy tests and old/new deployment
equivalence verification remain pending.

## Standalone primary acceptance continuity (source only)

The standalone external-Iggy target uses the same durable primary acceptance
helper as embedded fanout, with local_required=false, for root and sealed
contract events. It reobserves the admitted broker topology even when a
checkpoint skips the send. A committed primary checkpoint survives a failed
final SQL acknowledgement and relay reconstruction; a compatible retry skips
the broker send. Successful settlement checks that the checkpoint remains
unchanged across event and attempt writes, rolling back on mismatch.
Abandoned intents still consume the shared retry budget; an exhausted budget
requires reviewed DLQ recovery. No new route format or database migration.
A crash before checkpoint commit remains ambiguous. Broker ID deduplication
is conditional on the deployed broker artifact, its active policy, cache
capacity/expiry and restart continuity. The offline Iggy recovery-window
assessment is not runtime admission evidence and cannot authorize safe
redelivery or imply exactly-once. Do not infer delivery from a missing
checkpoint. Regression sources exercise failed SQL ACK, claim recovery,
checkpoint reuse and settlement rewrite rollback; tests remain unrun.

### Direct event deletion lock fence (source only)

Forward platform migration `m20261201_000217_fence_outbox_delete_locks`
and standalone owner migration install an additive PostgreSQL BEFORE DELETE
trigger ahead of the existing retention, identity and history guards. Direct
SQL already holds the parent row, so the trigger admits the policy relation
and row, registry, cascade write relations and identity/clock read relations
with NOWAIT, then prelocks only that event's FK children with FOR UPDATE
NOWAIT. A conflict aborts the DELETE; all existing eligibility guards remain
in force. The runtime keeps its batch preflight. SQLite writer serialization
is unchanged. This fences late locks, not the initial direct DELETE parent
relation/row acquisition or arbitrary external triggers. Drain writers for
installation; rollback removes only the additive fence. PostgreSQL regression
sources cover incremental reinstallation, direct child and relation contention,
and successful retry; execution evidence remains pending.

### Direct child and identity relation-lock admission (source only)

Forward platform migration `m20261201_000219_fence_outbox_relation_locks`
and standalone owner migration install additive PostgreSQL preflight triggers
before the existing integrity guards. Direct attempt and checkpoint writes
reserve the parent ROW SHARE and, where needed, sibling ACCESS SHARE modes
with NOWAIT. Consumer receipt insertion reserves registry SHARE and parent
ROW SHARE; retirement reserves the event SHARE and receipt ACCESS SHARE
modes. Child deletion reserves parent ACCESS SHARE. Permanent identity
insertion reserves parent ROW SHARE, and source insertion reserves identity
ROW EXCLUSIVE before the existing AFTER INSERT reservation. All late relation
admissions use NOWAIT; existing row ownership, FK, immutable history and
identity checks remain authoritative. Ordinary independent writers remain
compatible. This does not fence initial DML locks, arbitrary external triggers
or all unique-index waits. SQLite is unchanged. Drain writers before migration;
rollback removes only these additive triggers. PostgreSQL regression source
covers direct inserts, updates, deletes, retirement, source insertion rollback,
reinstallation and successful retry; execution evidence remains pending.

### DLQ replay refusal versus persistence failure (source only)

Under the tenant-scoped source lock, the Outbox replay helper explicitly checks
for an unresolved dispatch attempt before its conditional FAILED-to-PENDING
write. Only confirmed missing, stale-generation or ineligible source evidence
is a terminal command refusal. The UPDATE retains its eligibility predicates;
a zero or unexpected affected-row count after admission is a persistence
failure, including a suppressed trigger write, and must not finalize a
terminal error receipt. Roll back the source transaction, release the exact
processing receipt for retry only after confirmed outer rollback, and return
temporary unavailability. Reuse the same Idempotency-Key and generation for
that retry. The original source, generation and audit remain unchanged until
a successful atomic requeue/audit/receipt commit. Existing terminal refusals
are not rewritten; no schema or public API change. SQLite receipt-path and
PostgreSQL helper regression sources cover suppressed writes and true refusal;
compilation and runtime verification remain pending.

### Exact replay audit request authority (source only)

HTTP admission and the audit owner share the original replay request
projection (event, actor, optional client and consumed generation); its
canonical receipt hash and caller-key framing are unchanged. Audit append
requires the actual processing lease and checks operation UUID, live lease
token, tenant/scope, owner, operation and the canonical request hash before
and after INSERT using the existing receipt lock protocol. A mismatched or
expired receipt cannot authorize a new audit row through this owner API.
The caller must lock the receipt before the source and roll back the entire
owner transaction on error. Exact audit readback, source readback and receipt
completion remain in the same commit boundary. This does not authenticate
privileged direct SQL, retrofit historical audit records or change retained
receipt replay semantics; SQL guards still enforce structural witnesses,
not the authenticated actor's request hash. No migration or HTTP wire change.
The storage append API now takes the lease explicitly. SQLite regression
source covers mismatched actor, client, event, generation, tenant, operation
and lease token, followed by a successful exact append and settlement.
Compilation and runtime verification remain pending.

### Replay delivery-history preservation (source only)

Under the existing source lock, the replay owner captures the selected
source's full dispatch-attempt, route/checkpoint and consumer-receipt history,
including absent rows. PostgreSQL reserves read relation modes with NOWAIT;
SQLite uses its existing writer reservation. Each history has a separate
length-framed SHA-256 comparison witness over complete ordered row projections,
read in keyset pages of at most 256 rows. These transient witnesses bound
application memory, not total work or transaction duration, and are not
external audit proofs. No history content is logged or persisted anew.
Compare the same witness after requeue, and again after audit append and
receipt completion in the outer transaction. A mismatch fails retryably;
rollback preserves the source, generation, audit and delivery history, and
the exact receipt can be retried after confirmed rollback. Normal ACK and
attempt writers already share the source ownership fence. This guards the
selected event, not arbitrary cross-event changes by privileged triggers.
No migration or HTTP wire change. SQLite regression source injects otherwise
legal ACK writes at both mutation boundaries. PostgreSQL fixture regression
source covers nonempty histories, multiple pages and same-count rewrites.
Compilation and runtime verification remain pending.

### DLQ owner boundary (2026-12-09; source only)

The HTTP controller delegates listing and replay to the Outbox owner through
`rustok_outbox_ports::OutboxDlqPort` (replacing the former Events facade). Outbox owns the tenant-qualified query,
generation fence, source and history readback, command receipt, and append-only
audit. The host supplies `DlqReplayAuthority`, which binds tenant, actor and
OAuth client to the live credential, locks the existing authority chain before
source/receipt locks and rechecks it before settlement. An unavailable or
denied authority cannot return a retained successful command. REST fields,
status codes, audit/receipt identity and migrations are unchanged.

Storage regressions (including the opt-in PostgreSQL temporary-table fixture)
now live in `rustok-outbox/src/dlq/tests.rs`; the server retains the real
credential-revocation integration regression. Source and regression changes
are authored but runtime verification is pending.

### Live operator authority at DLQ replay settlement (source only)

HTTP replay binds the exact admitted credential (tenant, actor, principal,
session and OAuth client) and uses the existing Auth administration
transaction authority with the single required logs:manage permission.
The shared helper preserves direct, delegated-user and service credential
paths and their scope ceilings. Prepare credential time and module policy
before transaction admission; receipt admission remains an independent
short transaction. On the effect transaction acquire the tenant, OAuth app
when present, user/session or registration, module policy and role fences
before locking the processing receipt and source. Recheck the deadline and
admitted permission ceiling immediately before successful or terminal-refusal
commit. Retained success/error and admission conflicts also require current
authority before returning. Denial rolls back effects and releases any
new processing receipt for retry only after confirmed rollback; authorization
failures are not cached as business refusals. Ambiguous commit remains
resolved by subsequent receipt admission. No new HTTP wire fields or schema.
SQLite regression sources cover denial at settlement, rollback and retained
success/refusal, including a real revoked direct session. The provider reuses
existing Auth/OAuth fence code; live PostgreSQL contention and delegated/service
end-to-end execution remain unverified. No external effect or arbitrary
privileged SQL trigger is covered by this application authority guarantee.

## Retention policy lock and settlement (2026-12-01; source only)

Event and owner-receipt retention reserve the policy writer before reading its
binding: PostgreSQL reserves ROW EXCLUSIVE relation mode then locks the singleton
with FOR UPDATE; SQLite reserves its writer with a zero-row UPDATE. Neither fires
row UPDATE triggers for an already-bound policy. Receipt pruning reserves its
DELETE and temporal-read relation modes with NOWAIT before candidate row locks.
Both deletion paths compare the complete configured policy again before commit,
so a same-transaction trigger rewrite rolls back the deletion and its cascades.
SQLite fault-injection regression sources cover synthetic updates and policy
rewrites during deletion; compilation and runtime/contention checks are unrun.

## Claim and policy relation preflight (2026-12-01; source only)

The relay reserves sys_events ROW EXCLUSIVE (claim/refresh) or ACCESS SHARE
(startup) and temporal-clock ACCESS SHARE with NOWAIT under execution-policy
admission, before counting or locking event rows. The new additive migration
`m20261201_000220_fence_outbox_policy_relation_locks` and standalone schema
also preflight the event relation on changed execution/retry policy and the
clock relation on direct owner-receipt DELETE. Unchanged execution-policy
writes in the raw claim guard retain their MVCC serialization purpose. The
PostgreSQL retry policy function uses a matched dollar-quoted body; the server
migrator registers each Outbox migration as an individual boxed entry. Drain
writers before applying the migration. Contention regressions are authored;
compilation, PostgreSQL migration and integration tests remain unrun.

## Atomic dispatch attempt settlement (2026-12-01; source only)

Migration `m20261201_000221_fence_outbox_attempt_settlement` and standalone
schema setup reject existing open attempts on terminal or unclaimed events
without inventing a delivery outcome. PostgreSQL reserves the attempt relation
with NOWAIT before the immediate state guard and requires READ COMMITTED for
claim release/terminal settlement. A deferred constraint trigger checks the
final event/attempt state at commit: an open attempt may survive only on a
claimed pending event (including an interrupted older claim). The canonical
two-statement settlement must run in a single transaction with this constraint
left deferred. Direct structurally valid but dishonest broker acknowledgements
remain outside this guarantee. SQLite has no deferred user-defined constraint
trigger; its raw SQL split-settlement gap remains, while the canonical relay
checks that no open attempt survives every release, retry, DLQ or dispatch
settlement before committing on either backend. Drain writers before upgrade;
reconcile inconsistent legacy rows offline rather than automatically closing
unconfirmed evidence. Regression sources added; compilation and database
execution remain pending.

## Broker-only recovery from committed acceptance (2026-12-01; source only)

The standalone Iggy relay uses `OutboxRelay::new_broker_only` with the same
concrete target implementing `BrokerOnlyRecoveryTransport`. A checkpoint
alone is not sufficient: generic and server fanout transports may still owe
local projections, even when the primary wrapper recorded local_required=false.
For an interrupted open intent, the dedicated broker-only path requires the
same route, no local obligation, and a committed confirmation between the
original intent start and the reclaimed claim timestamp. It releases SQL locks,
revalidates the live broker route under a bounded timeout, then reacquires the
exact claim and checks its lease, attempt and checkpoint before atomically
settling the original attempt as confirmed and the event as dispatched. No
new publication, attempt or retry charge is made; success metrics follow commit.
Failed route verification leaves the claim and open intent for later recovery.
Older inherited confirmations and generic targets retain the conservative path.
Migration `m20261201_000222_allow_outbox_broker_recovery` permits this narrow
reclaimed-token transition on PostgreSQL and SQLite, preserving ordinary ACK,
replay and deferred settlement checks. The SQL guard verifies structural
evidence, not real broker truth or live route identity. This is not exactly-once
or proof of message retention. Drain old writers before upgrading. SQLite and
PostgreSQL regression sources are authored; compilation and execution unrun.

## Delivery evidence temporal integrity (2026-12-01; source only)

Migration `m20261201_000223_fence_outbox_delivery_time` and standalone schema
setup add time guards for dispatch intent creation, outcome closure, topology
binding and primary confirmation. Admission uses actual SQL time and the
committed durable clock floor; intent creation and checkpoint writes require
a live pending claim under the durable execution TTL even if the submitted
timestamp is backdated. Future and invalid timestamps are rejected. Closing
old intents intentionally does not require the original lease to remain live.
PostgreSQL requires READ COMMITTED, reuses the parent row already fenced by
the structural guard and reserves the clock/policy relations NOWAIT without
inverting their row locks. SQLite validates parsed time and uses millisecond
lease comparisons; older structural guards still apply. The migration rejects
historical timestamps outside event/attempt lifetimes or in the future rather
than inventing replacement evidence. The relay also checks open attempt time
and verifies a saved primary timestamp against recorded attempt history before
skipping publication. These are structural and temporal checks, not proof of
a remote effect or a privilege boundary. Drain writers before upgrade and
reconcile invalid history offline. SQLite/PostgreSQL regression sources added;
compilation, migration execution and tests remain pending.

## Primary checkpoint lifetime through attempt closure (2026-12-01; source only)

Migration `m20261201_000225_fence_outbox_checkpoint_outcome` and standalone
schema setup preserve a non-cancelled attempt interval containing every
committed primary confirmation. A closing attempt cannot erase the only
supporting interval by reporting not_started or backdating its finish before
confirmation. An older confirmed/uncertain interval may legitimately support
inherited checkpoint evidence during a later cancellation. PostgreSQL uses
READ COMMITTED, the already locked parent and a NOWAIT checkpoint relation
preflight; SQLite uses parsed timestamp comparisons. Existing unsupported
history blocks the migration rather than fabricating a receipt. The relay
also excludes not_started history before skipping primary publication and
rechecks a closed supporting interval before attempt settlement commits.
Interval coverage is not an exact attempt identifier or proof of broker truth;
equal timestamps can have overlapping intervals. SQLite raw split settlement
and exact retry/outcome pairing remain separate boundaries.
Durable clock observation now skips real row UPDATEs when the sampled floor
has not advanced, while genuine advances still require exactly one affected
row and exact readback. A deterministic same-tick regression and paired
SQLite/PostgreSQL checkpoint closure regression sources were added. Drain
writers before upgrading; compilation, migrations and tests remain unrun.

## Exact attempt outcome and retry accounting (2026-12-01; source only)

Migration `m20261201_000226_fence_outbox_attempt_accounting` and standalone
schema setup record the expected outcome for the exact open attempt UUID
when its pending claimed parent releases the claim. Successful dispatch
requires confirmed; a charged retry or DLQ requires uncertain (including
saturated terminal retry counters); an unchanged pending release requires
not_started. Pre-publication failure without an intent and legacy ACK retain
their existing paths. A composite deferred foreign key from the immutable
settlement record to the exact event/attempt/outcome makes incomplete split
commits invalid on PostgreSQL and on SQLite with foreign keys enabled. The
attempt guard rejects mismatched outcomes before closure; the relay reads
back the record before commit. Settlement records cascade with the attempt
and terminal event, with NOWAIT relation/row preflight in PostgreSQL retention.
The migration requires SQLite FK enforcement and rejects pre-existing open
attempts on unclaimed/terminal events. Relay SQLite transactions also verify
foreign_keys. Closed historical attempts are not backfilled, because their
original retry delta is not reconstructible. Direct SQLite writers must keep
foreign keys enabled; arbitrary privileged DDL or disabled constraints remain
outside the guarantee. The record establishes state/charge pairing, not broker
truth, policy backoff enforcement, or exact primary receipt attribution.
Drain writers before upgrade. Regression sources added; compilation,
migrations and tests remain unrun.

## Durable retry deadline and intent budget (2026-12-01; source only)

Migration `m20261201_000227_fence_outbox_retry_deadline` and standalone
schema setup enforce the durable retry limit at new intent admission and
charged pending retry scheduling. Equal-jitter delay must lie within
[max(1, floor(ceiling/2)), ceiling] milliseconds, where ceiling is the
capped exponential backoff for the newly charged retry count. PostgreSQL
uses the millisecond-truncated SQL statement timestamp and SQLite the
statement's parsed millisecond clock. The relay schedules the deadline in
the actual UPDATE and validates its returned clock anchor and deadline
against the chosen jitter and surrounding database-clock observations,
then verifies the full settlement write set. PostgreSQL preflights the
policy relation NOWAIT and requires READ COMMITTED for intent admission
and charged retry scheduling. Both databases reject claiming before a
persisted retry deadline; SQLite relay candidate selection parses timestamps
instead of comparing their text encodings. Existing deadlines are not
rewritten when a drained policy changes. If a reduced budget is exhausted,
the relay first recovers open evidence, otherwise quarantines without a
new intent, using the existing terminal failure charge (which can exceed
the newly reduced limit). Early terminal failures remain legitimate;
the guard prohibits scheduling or opening another attempt beyond budget,
not all DLQ transitions below it. Backoff is measured from the scheduling
statement, not commit; a direct PostgreSQL statement that waited before
acquiring its event row can have an earlier anchor than execution time.
Canonical relay acquires the exact row first. This is not a privilege
boundary against disabling guards. Drain writers before upgrade; paired
PostgreSQL/SQLite regression sources are authored, compilation, migration
execution and tests remain unrun.

## Exact primary attempt identity (2026-12-01; source only)

Migration `m20261201_000228_bind_outbox_primary_attempt` and standalone
schema capture the immutable event/attempt UUID pair in
`outbox_primary_attempts` during the first primary confirmation. The
composite foreign key prevents cross-event attribution and follows attempt
retention. Closing the exact confirming intent as not_started or before its
confirmation is forbidden even when another interval overlaps. The relay
validates this identity before skipping primary publication and reads back
its unchanged value during settlement. Reclaimed-token broker-only success
requires the exact open attempt's non-inferred UUID, in addition to the
existing route, topology and temporal checks. PostgreSQL preflights the
new relation and FK child lock NOWAIT; retention includes the new record.
Historical confirmations are attributed only if exactly one non-cancelled
attempt interval covers the timestamp, and are explicitly marked
legacy_inferred. Such records allow existing checkpoint reuse, but not the
broker-only fast recovery path; ambiguous or missing candidates block
migration for offline reconciliation. Reinstallation preserves recorded
provenance. Downgrade drops that provenance; re-upgrade marks historical
matches inferred. This is not proof of broker truth or a privilege boundary.
Drain writers before upgrade. SQLite and PostgreSQL regression sources
extended; compilation, migration execution and tests remain unrun.

## Acknowledged local module delivery boundary (2026-12-01; source only)

Events' `LocalEventDeliveryTransport` uses the acknowledged root/sealed delivery
methods on the `EventRuntime.listener_bus`, including contract-wrapped root
envelopes. The server's test-only `LocalDeliveryFanoutTransport` reuses that
same target rather than maintaining a second local acknowledgement path. The `rustok-core`
`ContractListenerSet` awaits matching module handlers and propagates handler
errors to the transport. Outbox local delivery therefore does not depend on
the lossy broadcast receive queue. A missing/stopped registry fails closed;
sealed families with required local listeners cannot be acknowledged by an
empty or reservation-only registry.

For external fan-out, the primary broker effect is checkpointed before local
handlers. If local delivery fails, the relay retains the event for retry and
the persisted primary checkpoint prevents republishing an already-confirmed
primary effect. All matching local handlers may still run again after a later
handler failure, process crash or lost SQL settlement; this is at-least-once,
not per-handler exactly-once. Handler-owned effects must be idempotent.

Source regressions in
`apps/server/src/services/event_transport_factory.rs` include
`single_node_outbox_target_waits_for_root_projection_completion`,
`single_node_contract_wrapped_root_requires_acknowledged_handlers`,
`fanout_transport_waits_for_local_root_handler_after_primary_acceptance`,
`durable_fanout_retries_local_projection_without_republishing_confirmed_primary`,
`local_root_projection_failure_is_returned_to_the_outbox_relay`,
`local_failure_retains_original_frame_for_at_least_once_primary_and_local_retry`,
and `source_fanout_listener_error_retains_the_same_frame_for_at_least_once_retry`.
They are source evidence only until executed.

Remote broker consumers remain a separate result-first boundary. Their owner
must persist a terminal receipt before acknowledging the exact broker cursor;
Outbox retention protection additionally requires registering and acknowledging
through the generic Outbox consumer contract. No generic Iggy-to-Outbox ACK
bridge is implied by broker publication or by the local handler ACK path.


## Remote consumer retention acknowledgement bridge (2026-12-01; source only)

The optional Social Graph Index Iggy consumer now owns one required Outbox
consumer registration for the exact sealed event type
`social_graph.relation.state_changed`. Registration completes before the
persistent Iggy group opens, so retention cannot race an unregistered worker.

For validated relation events, `PostgresMutationStore::apply_in_transaction`
commits the Index inbox/projection and exact tenant/type/payload-verified
`OutboxConsumer::acknowledge_contract_envelope_in_transaction` receipt in
one database transaction. Decoded poison settlement similarly commits the
owner DLQ receipt and exact Outbox ACK together. Both paths commit the Outbox
ACK before the exact Iggy cursor is acknowledged; acknowledgement-only
recovery rechecks the exact source payload idempotently.

Schema-validation decode failures retain a candidate envelope tenant/UUID/type
and payload, and release retention only after the canonical `sys_events` row
matches all four. Raw deserialization failures have no candidate envelope and
therefore cannot release a Social Graph retention hold; their connector
delivery UUID is not a domain event identity. The source row remains retained
for reconciliation rather than being guessed or silently acknowledged.

A live new-effect ACK still requires the canonical source row to exist. A separate
terminal-receipt backfill may accept an absent row only after the caller proves a
durable owner/poison receipt; this is used by startup sweeps before retention and by
post-commit cursor retries. The startup sweep covers applied Index inbox and terminal
DLQ receipts. A pre-registration Iggy backlog with a pruned source and no terminal
owner receipt still fails closed and needs reviewed reconciliation. This is one owner
integration, not proof that every remote consumer is registered.

The Forum Search remote consumer has also been reviewed. Its
`ForumSearchContractIngress` persists and verifies the `search_projection_inbox`
row before returning `DurablyAccepted`; the consumer acknowledges the exact
Iggy group delivery only after that result. The Iggy domain topic uses persisted
message and consumer-offset durability. Iggy's segment cleaner stops at the
minimum committed consumer/group offset, so age/size retention does not delete
unread sealed segments once the persistent group has an established stored
offset behind them. With no stored offset, the broker retention barrier is
absent. Forum Search therefore does not need a duplicate generic Outbox
receipt after its durable group cursor is established: Iggy is its durable
delivery authority. Deleting/resetting the group or changing its identity still
requires an explicit replay/recovery procedure.

Other remote consumer owners, the unprocessed pre-registration backlog, and
raw-deserialization reconciliation remain open. No Rust compilation,
SQLite/PostgreSQL integration run, or live Iggy restart evidence is claimed.


## Iggy broker policy is now part of Outbox route admission (source only)

The Iggy adapter no longer treats configured retention and replication values
as log-only metadata. Topology setup applies domain/system/DLQ message expiry,
the domain size cap, the configured replication factor, and persisted message
and consumer-offset durability by default. Existing topics are re-read after
mutable retention updates; create-only replication/durability mismatches fail
closed. The observed topic incarnation and Outbox route fingerprint include
the effective policy, preventing a broker policy change from silently reusing
an old primary checkpoint.

This closes the configuration-to-broker enforcement gap, not the separate
question of remote consumer replay after broker-side expiry. A primary
checkpoint still records broker acceptance, not proof that every remote
consumer completed. Remote consumer owners must keep their durable inbox,
cursor and replay contracts explicit. Compilation and live-broker tests
remain pending.

## Selected relay runtime contract (2027-01-01)

The existing platform-scoped `OutboxRelayPort` and pass request/projection now
live in [`rustok-outbox-ports`](../ports/README.md). Native `OutboxRelay`
implements both the relay command and the trusted in-process runtime handle.
The selected handle binds startup route preflight, dispatch and lifetime
metrics to the same configured instance. The shared pass validator checks
bounded claims and exact durable outcome totals on the successful path;
checked addition rejects malformed overflow. Per-pass identity is not a
business command replay receipt. State and side effects, including fencing,
route checkpoint and retry/DLQ semantics, remain in the owner. The standalone
and embedded worker use the same portable bounded jitter implementation.

Remaining: publish policy admission, retention and historical broker-drain
capabilities before removing the Events → Outbox root dependency. Live
PostgreSQL and Iggy restart/delivery acceptance remains distinct.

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

## Selected retention contract (2027-01-01)

The defining portable package now owns the retention configuration, its bounds
and validation, and the exact policy/result pair. Native `OutboxRetention`
implements `OutboxRetentionPort` and checks platform actor, deadline,
invocation key and exact configured policy before any database action. The
selected consumer verifies returned policy, per-category batch limits, disabled
failed/receipt-window counts and exhausted-batch evidence. No same-key replay
receipt is claimed for a sweep that may commit multiple bounded transactions.
Storage uses the same portable default and maximum for its independent receipt
maintenance. The owner SQL deletion path and all policy, consumer-registration,
acknowledgement, open-attempt, row and permanent-identity checks are unchanged.
Remaining: selected relay execution-policy admission and historical broker drain.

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

## Selected relay execution admission (2027-01-01)

Portable `RelayConfig`, validation and cluster bound are defined once in
`rustok-outbox-ports`. `OutboxRelayAdmissionPort` accepts the host-selected
native transaction and exact policy under platform service authority. The
native owner uses the existing canonical SQL execution-policy lock and
binding/readback, also verifying the held policy after database clock
admission. The native standalone helper and claim path share that SQL
implementation, not a duplicate policy. Returned evidence matches the full
requested local configuration and bounded observed cluster cap. It is a
transaction-local admission, not durable command replay or a capacity lease.

Events' SQL runtime startup, online reverse profile transition and offline
successor retirement now consume the selected `RelayAdmissionBinding`.
Withdrawal fails closed; mismatched evidence rolls back the caller's
transaction before effects. The original READ COMMITTED, policy -> profile
-> journal/Outbox and claim lock ordering remains owner authority. No RPC
can replace the borrowed native transaction. Historical broker drain and
native route creation still require the Outbox runtime.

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
