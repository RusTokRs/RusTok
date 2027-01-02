# rustok-outbox-storage

`idempotency::admit_bound` accepts the owner's admitted storage scope. It
uses the existing caller key and admission path so persisted receipts remain
addressable with the same actor, operation, subject and command identity.

Migration `m20261203_000003_add_outbox_consumer_routes` adds an optional route
scope to `sys_event_consumers`. A scoped registration requires a matching
event type and exact route in `outbox_delivery_checkpoints` for acknowledgements,
retention and retirement. Existing registrations keep their event-type scope.
Retirement must drain the applicable events before the scope can change.
The schema rollback requires all route-scoped registrations to be retired.

`outbox_consumer_positions` records unfinished cursor settlements. A position
references the durable handler receipt and binds its event to one admitted route,
topic, partition, and offset. Storage commits the cursor receipt and deletes its
position together. The delivery worker supplies broker evidence and owns retries.
The additive migration refuses rollback while positions remain unsettled.

`outbox_consumer_completed_events` retains the normalized envelope's SHA-256
and its first route position without retaining the envelope. Insertion requires
the matching pending position in the handler acknowledgement transaction.
Only the live source or this immutable evidence can authorize a duplicate
acknowledgement. Migration `m20261203_000004_create_outbox_consumer_completions`
refuses rollback after any completion evidence has been recorded.
`OutboxConsumer::verify_completion_schema` probes the ledger's complete read
shape without fetching saved completions. The local-resume check uses the probe
before the server can commit retirement of the Iggy journal.

`outbox_iggy_cutovers` retains the paused transition plan by target route.
The Outbox module writes the source route, consumer group, and per-topic
boundaries before applying positions in Iggy, then records initialization
after broker readback and a fresh drain check. Schema rollback requires this
table to be empty so a deployed transition cannot lose its recovery record.

`idempotency::operation_for_receipt` reads only the logical operation label in
one exact owner scope. A caller can use the label to choose a historical request
format before `observe_receipt` verifies the full fingerprint and returns the
recorded outcome.

Shared SQL storage for Outbox events and owner-operation receipts. For an
independent database, `prepare_owner_operation_receipt_schema` installs command
receipts with their retention and clock guards. On PostgreSQL, direct receipt
deletion also acquires the clock relation lock with `NOWAIT`.
`SysEventsMigration` provisions
the full Outbox schema. The platform migrator uses the same schema helpers.
The PostgreSQL receipt-only regression exercises initialization, replay and
bounded terminal pruning on a schema that has no `sys_events` relation.

```shell
cargo test -p rustok-outbox-storage --lib postgres_standalone_receipts_replay_and_prune_without_outbox -- --ignored
```

Set `RUSTOK_OUTBOX_TEST_DATABASE_URL` to a fixture database whose role may
create a scratch schema.

Use `rustok_core::events::TransactionalEventBus` to publish through the
configured transport on the transaction that persists the owner mutation.
`OutboxEventWriter` exposes explicit Outbox writes for transactions that
still depend on this storage. Those callers require migration before the
standalone Iggy profile can be activated.
Where a receipt coordinates an independent
aggregate claim, `idempotency::renew_lease` postpones reclamation for
operations that outlive the five-minute processing lease, and
`idempotency::lock_current` verifies and locks the receipt in
that transaction before taking the aggregate lock. This is not a lease renewal
or a fence for external side effects. The caller controls commit and rollback.
Configure Outbox to deliver committed events from that database. See the
[Outbox runtime contract](../../modules/rustok-outbox/README.md).

Replay verifies the stored row ID and any populated tenant projection against
the decoded envelope. Historical null projections remain permitted.
New root/contract writes and exact replays also verify the permanent UUID
reservation in `outbox_event_identities` before reporting success. A missing
reservation fails closed; owner-transaction callers must roll back on error.
This does not automatically repair damaged historical identity data.

Consumer registration and retirement serialize registry mutations before drain
reads. PostgreSQL retirement takes a non-blocking event-table writer fence;
SQLite reserves the writer before scanning. Drain requires matching event-type
receipts. ACK holds registry and source event authority through the owner
transaction; contention must roll back owner effects and be retried.
Unfenced transport ACK cannot complete a relay claim.

## Database clock authority

Durable relay claims, retry deadlines, storage timestamps and retention cutoffs
use SQL database time. PostgreSQL uses clock_timestamp(), not transaction-start
time; SQLite uses its SQL clock. Receipt renewals and reclaims use a PostgreSQL
write-side clock expression; reclaim compares the previous token and timestamp.
Relay renewal rotates its token even within the same clock tick and counts
database wait time in its monotonic dispatch budget. Clock errors fail closed.
Relay and retention intervals are bounded to 3650 days. This does not fence
primary clock discontinuities or guarantee exactly-once broker effects.

## Strict owner-operation lease expiry

Owner-operation receipts now enforce a strict five-minute half-open live
interval. A matching token cannot renew, lock, finalize or release an expired
receipt. Sample SQL time after acquiring the receipt write lock, recheck
expiry on reclaim and restamp fresh admission after unique-index contention.
Fresh admission reserves the receipt write relation and then the temporal
read relation with NOWAIT on PostgreSQL; SQLite reserves the writer before
sampling time. New consumer registrations reserve the temporal read relation
with NOWAIT under the registry fence. Exact registration replay needs no
clock sample. Receipt identity strings reject NUL before any SQL. PostgreSQL
contention and SQLite input-validation regression sources cover these paths;
runtime verification remains pending.
Completion and failure use a transaction or an owner-transaction savepoint;
owner errors require rollback of the entire owner transaction. Expired release
preserves the request fingerprint for exact-request reclamation. Owners must
renew before expiry and keep owner transactions bounded; a row lock alone
does not extend the lease. External effects need owner-specific idempotency.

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

## Distributed execution admission (2026-11-27)

The outbox_execution_policy singleton owns a per-database-schema budget
(max_in_flight, default 8, range 1..1024) and the shared claim_ttl_ms.
The first updated relay binds the TTL; subsequent embedded and standalone
relays must match it before starting their brokers or claiming work.
The first binding verifies both persisted TTL and cap before commit. Claim
and refresh verify the complete event transition under the admission fence;
refresh locks and compares the exact source snapshot without synthetic event
updates. A rewritten transition rolls back before dispatch. SQLite regression
sources cover policy and claim rewriting; compilation and runtime checks are pending.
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

The relay pins a versioned delivery route per event before invoking any target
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

Terminal owner-operation receipt finalization rejects retryable `PortError`
values before touching storage. Owners must use `release_retryable` after
rollback for these errors; accidental terminal finalization can no longer
poison subsequent replay with a temporary outage. The focused receipt
regression is source-only and has not been executed.

When a failed command rolls back to a savepoint while the caller still holds
an authority lock, terminal finalization participates in the outer transaction.
Rolling back that transaction discards the refusal receipt as well.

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

## Retention event-row admission (source only)

Delivered and explicitly enabled failed-event pruning select the bounded batch
under the durable retention policy and consumer registry fences, using PostgreSQL
`FOR UPDATE SKIP LOCKED` (SQLite holds its writer reservation). Both paths
share the selection/delete protocol, retain the initial SQL-clock horizon, and
recheck SQL time and eligibility after event-row admission. Busy rows are left
for a later sweep; a short batch does not prove the eligible queue is empty.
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

## Late owner and consumer table-lock admission (source only)

PostgreSQL row `NOWAIT` does not make implicit relation-lock acquisition
nonblocking. Transaction-bound consumer ACK now reserves the registry SHARE,
source ROW SHARE and consumer receipt ROW EXCLUSIVE table modes with NOWAIT,
then reserves clock ACCESS SHARE before a new receipt's time sample. Owner
receipt acquisition reserves its table in ROW EXCLUSIVE mode with NOWAIT
before locking the exact lease row and reserves clock ACCESS SHARE before
sampling. These modes do not serialize ordinary independent receipt writers.
A conflicting maintenance/table lock is an admission error: roll back the
whole owner transaction and retry. This does not fence arbitrary external
locks, pool waits or owner-domain SQL. SQLite keeps its existing writer
reservation. PostgreSQL regression source covers conflicting table locks,
rollback and successful combined ACK/owner completion; runtime checks pending.

## Dispatch child-lock admission and complete intent readback (source only)

Under PostgreSQL the relay reserves the event row, then the attempt/checkpoint
write-compatible relation modes and existing open-attempt/checkpoint rows with
NOWAIT, followed by the clock read relation fence. A conflicting child lock
aborts admission or transition rather than waiting with the event locked.
SQLite retains the zero-row writer reservation. Before committing a new
intent, the relay verifies the complete event snapshot and pinned checkpoint
again after attempt insertion; a cross-trigger rewrite aborts the transaction
before transport I/O. No SQL locks are held over external publication. This
covers the claim-owned transition path, not arbitrary external locks or
broker-native fencing. Regressions cover SQLite cross-trigger rollback and
PostgreSQL child-table contention; compilation/runtime evidence is pending.

## Atomic interrupted-attempt recovery (source only)

The relay now discovers an abandoned open intent and settles its failure in
one transaction under the exact source claim and child-lock admission. The
shared failure settlement checks that the complete checkpoint (or its prior
absence) survives event and attempt writes unchanged, before committing and
recording outcome metrics. A committed primary acknowledgement is not proof
of complete fanout; crash recovery remains conservative and charges one
uncertain attempt, preserving the route and evidence for a compatible retry
or explicit DLQ reconciliation. No broker I/O is performed by recovery.
Regression sources use a real lease expiry after primary confirmation and
inject a checkpoint rewrite during failure settlement to verify rollback.
The remote acceptance/SQL checkpoint crash window remains at-least-once;
no broker-native exactly-once guarantee is implied. Runtime checks pending.

## Replay generation fencing (source only)

The live source row has a nonnegative, monotonic `replay_generation` that
starts at zero and advances exactly once on FAILED -> PENDING. PostgreSQL
and SQLite guards forbid other changes, nonzero insertions and overflow.
The REST DLQ list reads this value in the same projection as the event;
POST replay requires the exact `replay_generation` query parameter in addition
to the existing UUID Idempotency-Key. The owner receipt binds the generation
and the state transition checks it under the tenant-scoped row lock, advances
it atomically, and reads it back before commit. An old generation is a
terminal conflict even with a fresh or expired receipt. Permanent UUID
reservations fence retained/pruned source identity reuse; generation need
not survive deletion of a source that can never be recreated. The new
migration establishes generation zero for existing rows; pre-change HTTP
requests lack the mandatory parameter and fail closed. Previously retained
command receipts do not authorize a new request hash. Existing history,
consumer acknowledgements and checkpoints remain unchanged. The PostgreSQL
UUID reservation function delimiters are corrected in the shared installer.
Regression sources cover stale generation without a matching receipt and
direct SQL reset/skip attempts. Runtime and compilation checks remain pending.

## Durable successful operator replay audit (source only)

The canonical HTTP replay writes an append-only `outbox_dlq_replay_audit`
record after the generation transition and before owner receipt completion,
in the same outer transaction. The record carries operation, source, tenant,
actor and optional OAuth client UUIDs, consumed generation and SQL time.
It stores no raw idempotency key, payload, last error, or free-form reason.
Exactly one record per source/generation and per operation is allowed;
PostgreSQL and SQLite reject UPDATE/DELETE (also PostgreSQL TRUNCATE and
SQLite duplicate REPLACE), and insertion requires a processing outbox
receipt and the matching requeued source. Audit and final source readback
are checked before commit; a suppressed write or settlement failure rolls
back requeue and releases the receipt only after confirmed rollback.
No foreign-key cascade or ordinary retention removes audit records.
Replayed retained receipts do not append another audit record. This is
successful HTTP operator-command evidence, not proof of every privileged
direct SQL state transition, rejected command, or historical replay before
installation. No historical evidence is fabricated. A separate bounded
audit-read API, retention/privacy policy and operator reason codes remain
follow-ups. Permanent audit stores pseudonymous identifiers; restricted
database access and an explicit administrative data governance policy are
required. Regression source covers suppressed audit insertion, same-key
retry, mutation/REPLACE refusal, and survival after source/receipt pruning.
Compilation and runtime checks remain pending.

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
source's full dispatch-attempt, route/checkpoint, consumer-receipt,
attempt-settlement and exact primary-attribution history, including absent rows. PostgreSQL reserves read relation modes with NOWAIT;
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
legal ACK writes at both mutation boundaries. SQLite witness regression
source covers new settlement/attribution rows, absence, same-count rewrites,
deletion and event isolation. PostgreSQL fixture regression source covers all
five nonempty histories, multiple pages and same-count rewrites/deletion.
Compilation and runtime verification remain pending.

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
The same recovery authority also handles a current publication error or
timeout after its checkpoint commit: require the exact non-inferred open
attempt, confirmation between its start and the observed SQL time, and
revalidate the route before confirmed settlement. Verification is bounded by
the remaining claim lease and the publication timeout; recheck live authority
after network I/O. A verification failure leaves the open intent recoverable
rather than charging the retry budget. No SQL or wire change. SQLite source
regressions exercise error, timeout, rejected route, missing confirmation
and generic target isolation; runtime execution remains pending.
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

### Pre-transition intent readback (2026-12-01; source only)

Capture the exact open intent or its absence under source ownership before
any parent settlement mutation. Compare its full original projection again
after the parent UPDATE, before closing it and checking the recorded
outcome. Topology admission and primary confirmation independently preserve
the live intent across checkpoint writes; intent admission also preserves
existing primary attribution. Reject cross-trigger rewrites and roll back
the entire transition; do not adopt a rewritten child as the expected state.
No schema or wire change. SQLite fault-injection regression sources isolate
runtime readback from structural guards across topology, confirmation,
success, failure and unpublished release. Compilation and execution pending.

### Fresh execution capacity, fixed eligibility (2026-12-01; source only)

A relay pass retains its initial SQL-clock horizon for due and reclaim
eligibility and keeps its stable cursor. Each claim transaction independently
samples current SQL time under the execution-policy fence for counting live
reservations. An expired reservation releases capacity even if its own row
is not reclaimable at the initial horizon. SQLite counts and selects claims
using parsed millisecond timestamps (the same epoch conversion as the SQL
capacity guard), not lexical timestamp comparison. Recheck clock monotonicity
at the claim write. No change to cluster/local caps, retry semantics or wire
format; no strict FIFO/fair-share guarantee across independent processes.
SQLite source regression covers an offset-bearing live claim, capacity
release during an old pass and unchanged reclaim eligibility. Runtime
execution remains pending.

### Durable cooperative FIFO admission (2026-12-01; source only)

Migration `m20261201_000229_create_outbox_admission_waiters` adds a
schema-local wait queue (also installed by standalone schema). Each relay
instance has a random incarnation shared by clones, independent of configured
worker_id. Under the existing execution-policy fence, reserve the waiter
relation NOWAIT on PostgreSQL before event-row locks; SQLite owns the writer.
Probe eligible work with the fixed pass horizon, even at zero capacity.
Register waiting incarnations in ticket order; renew their five-second
expiry when polling, withdraw on no work, and remove expired tickets in
the same transaction. Ticket order is increasing within a nonempty queue.
A live head with capacity receives one claim when other waiters remain;
an uncontested caller may use its batch. A denied turn commits only wait
state and returns an empty batch. Event claims remain the only execution
permits. Consume a winning ticket and claim rows atomically; compare the
complete bounded queue before commit, including after event triggers.
Queue admission is bounded to 1024 canonical waiters; overflow waits
without registering, not overtaking. The five-second expiry bounds abandoned
head delay, but slow/inactive polls can lose position. This is FIFO among
live registered canonical waiters, not equal per-worker throughput or
unconditional starvation freedom. Direct SQL claim DML retains existing
capacity/lease guards but does not participate in cooperative FIFO; restrict
such writes operationally. Queue storage is internal runtime state, not audit
history or a new event authority. Stop/drain all old relay binaries before
migration, then deploy updated workers together; startup requires the table.
SQLite regression sources cover ticket ordering, expiry, withdrawal and
contested claim integration; compilation and PostgreSQL multi-process
verification remain pending. No new dependency or wire change.

### Exact retention and ACK transition readback (2026-12-01; source only)

Retention and replay/ACK serialize on the source row (SQLite writer);
retention additionally fences the subscription registry. Consumer receipts
remain event-UUID lifetime evidence across replay, not generation-specific
effects. Use parsed SQLite epoch milliseconds for retention selection,
ordering and final age predicate, matching the database age guard and fixed
sweep horizon. Require foreign keys on the SQLite deletion transaction.
After admitting a bounded batch, require the exact delete count, absence of
all selected sources and five cascading histories, and survival of every
permanent UUID reservation. Read back in chunks of 256 IDs; a suppressed
delete or mismatch rolls back the batch. Keep existing age windows and
independent receipt pruning semantics. New consumer-effect admission
independently checks the locked source and active subscription after receipt
insertion; caller rollback on any error remains mandatory. Supervisor logs
all three prune counts, including failed-only and receipt-only sweeps.
SQLite source regressions exercise suppressed deletion with ACK history,
offset-bearing age and cross-trigger source rewrites after ACK. No migration
or wire change. Compilation and runtime verification remain pending.

### Admission waiter SQL integrity (2026-12-01; source only)

Append-only migration `m20261201_000230_fence_outbox_admission_waiters`
and standalone schema install SQL guards for the cooperative queue.
Reject noncanonical or nil incarnation UUIDs, noninteger SQLite values,
out-of-order insertion, duplicate/replacement keys (including SQLite
rowid replacement), identity changes, backwards renewal, expired new
tickets, expiry more than five seconds ahead of SQL time and a queue
larger than 1024 rows. PostgreSQL rejects TRUNCATE and takes the
execution-policy row and queue relation NOWAIT before statement mutation
under READ COMMITTED; SQLite serializes writers. Existing malformed or
over-capacity queues fail migration without resetting history; expired
well-formed waiters remain eligible for ordinary cleanup. Ticket deletion
is allowed for cleanup, withdrawal and consumption; SQL cannot authenticate
a relay incarnation from these columns. Arbitrary SQL claim writers still
do not participate in cooperative FIFO; restrict direct DML operationally.
Stop/drain workers before migration and deploy together. SQLite source
regressions cover invalid insert/update/REPLACE and multirow bound
rollback; PostgreSQL concurrency and compilation remain unverified.

### Live intent claim fencing (2026-12-01; source only)

Append-only migration `m20261201_000231_fence_outbox_live_claims`
rejects a claim rotation while the old token has an exact open dispatch
intent and its lease is still live. Pre-intent refresh, reclaim after
expiry, and refresh of a successor whose unresolved intent belongs to an
older token remain valid. Changed non-null claims also require SQL time
at or above the durable temporal floor and a nonfuture timestamp.
PostgreSQL requires READ COMMITTED and reserves the policy row and
late read relations NOWAIT before the state/claim guards; SQLite uses
parsed epoch milliseconds under its writer reservation. This guards
structural transitions, not authentication of arbitrary SQL writers,
and does not prove that an expired external effect has stopped.
Settlement/retry/replay rules and cooperative FIFO scope are unchanged.
Stop/drain workers before migration; standalone schema installs the
same guard. PostgreSQL and SQLite regression sources cover premature
rotation, valid reclaim, successor refresh, unproven acceptance and
interrupted settlement. Existing broker recovery fixture now waits for
actual expiry. Compilation and execution pending.


### PostgreSQL trigger schema authority (2026-12-01; source only)

Append-only migration `m20261201_000234_fence_outbox_trigger_schema`
pins the eight older structural guard functions that use unqualified
relations to their owning schema, with `pg_catalog` first and
`pg_temp` explicitly last. Their table and row checks must resolve the
same source as the schema-qualified NOWAIT relation fences, regardless
of the DML session's search path or temporary shadow tables. Newer
guards already use `TG_TABLE_SCHEMA` explicitly. The migration changes
function settings only, fences attached tables with NOWAIT, and is
reversible; the standalone schema installs the same fence. SQLite is
unchanged. This does not authorize arbitrary direct DML or protect
against privileged DDL that removes the owner tables. PostgreSQL
regression source covers a shadow claim that must not authorize a
checkpoint and a real claim that must succeed despite an empty shadow.
Stop/drain workers before migration. Compilation and execution pending.


### Parent settlement lock fence (2026-12-01; source only)

Append-only migration `m20261201_000235_fence_outbox_settlement_locks`
extends the relay's event-to-open-attempt locking contract to direct
PostgreSQL parent updates. Before releasing a pending claim (success,
failure, retry or unpublished release), the trigger reserves the
attempt write relation and locks the exact open attempt FOR UPDATE,
both NOWAIT. This rejects child row contention and incompatible table
maintenance before mutating the parent, instead of deferring a lock
wait to the attempt UPDATE or deferred settlement FK. Reclaim and
unclaimed event updates are not affected. The existing outcome guards
and deferred FK remain mandatory; no delivery or accounting semantics
change. SQLite uses its existing writer serialization. Stop/drain
workers before migration; the standalone schema installs the same
reversible fence. PostgreSQL regression source covers both relation
and row contention, rollback, migration reinstallation and valid
two-statement settlement. Compilation and execution pending.


### Receipt and admission temporal floor (2026-12-01; source only)

Append-only migration `m20261201_000236_fence_outbox_receipt_admission_clock`
adds the committed temporal floor to direct owner receipt INSERT/UPDATE,
consumer registration INSERT/DELETE, acknowledgement INSERT and FIFO
waiter INSERT/UPDATE. PostgreSQL requires READ COMMITTED for these
time-sensitive writes and takes the clock relation ACCESS SHARE NOWAIT
after structural guards, without acquiring the earlier clock row.
SQLite checks the same integer millisecond expression as its durable
clock under writer serialization. Missing or future floor fails closed;
the migration never resets it. Existing receipt and registration
read-only replay paths and waiter withdrawal remain unchanged; ordinary
retention already has its own floor checks. Raw SQL no-op writes are
also subject to the fence. Callers completing owner receipts inside an
outer PostgreSQL transaction must use READ COMMITTED. No data rewrite
or wire change. Stop/drain writers before migration. Regression sources
cover valid writes and simulated clock regression on both backends;
compilation and execution pending.


### Source event temporal floor (2026-12-01; source only)

Append-only migration `m20261201_000237_fence_outbox_event_clock`
adds the same committed temporal floor to winning source INSERT and
changed delivery/replay state UPDATE. It rejects missing or regressed
clock authority and unparseable/nonfinite/future source creation time.
Older finite creation times remain admissible; the migration does not
rewrite or validate all historical rows. PostgreSQL requires READ
COMMITTED and reserves the clock relation ACCESS SHARE NOWAIT without
locking the earlier singleton row. SQLite uses its serialized writer
and the existing SQL millisecond floor expression. Unchanged state
updates and INSERT DO NOTHING without a physical insertion do not
fire the new checks; canonical runtime publication still validates time
before insertion. Claim, retry, retention, replay generation and
attempt accounting guards remain installed. Owner transactions that
insert Outbox events on PostgreSQL must now use READ COMMITTED.
Stop/drain writers before migration. Regression sources cover valid
and future creation, clock regression on insert, unclaimed ACK,
unpublished release, no-intent failure and replay, and unchanged
state updates. No wire or data rewrite. Compilation and execution pending.


### Replay generation requires durable audit (2026-12-01; source only)

Append-only migration `m20261201_000238_require_outbox_replay_audit`
creates a permanent replay obligation for every new FAILED -> PENDING
transition, keyed by source UUID and consumed generation. A deferred
composite FK to the unique audit identity forbids committing the source
requeue without its matching audit. The existing HTTP transaction order
(source, audit, receipt completion) is unchanged. PostgreSQL reserves
both late write relations NOWAIT; SQLite requires FK enforcement at
installation and requeue and uses a WITHOUT ROWID obligation table.
Obligations cannot be updated/deleted through ordinary DML. Neither
source nor receipt retention cascades to them. Historical generations
are not backfilled; this supersedes the earlier unaudited direct SQL
replay allowance prospectively. A privileged DDL bypass is not covered.
The FK proves exact audit existence, not authenticated actor authority
or terminal receipt completion; the latter remains enforced by the
canonical owner transaction, and database-side receipt settlement is a
separate follow-up. Stop/drain writers before migration. Regression
sources cover split-commit rejection, immutable obligations and exact
audited success on both engines. Server tests use audited replay for
successful production-schema cases. Compilation and execution pending.


Queue diagnostics use `outbox_queue_snapshot` for one read of the pending and
failed counts, retry sum and oldest pending timestamp. Readiness can call
`oldest_pending_event_at` for a narrow ordered timestamp lookup without
loading an event envelope or running the aggregate.

### Read-only receipt observation

`idempotency::observe_receipt` checks the exact tenant/platform scope, owner,
key, operation and request fingerprint without admitting or reclaiming work.
It distinguishes missing, processing, released, completed and failed receipts.
Only completed/failed are terminal evidence; missing or released is a snapshot,
not permission to bypass admission or domain checks. Owner callers must bind
the authenticated principal into the request and enforce current authorization
before returning receipt data. No schema changes; regression source unexecuted.


### Journal cutover publication fence

Every PostgreSQL publication path checks optional journal admission and permanent
UUID history before reserving an Outbox event. The existing journal must be absent,
uninitialized, or exactly retired; partial schemas and row-security filtering are
refused. A retired journal UUID cannot be republished as Outbox work, including
write-once calls. Retired journal publication requires READ COMMITTED and the
maintenance relation locks; a fresh Outbox-only schema and SQLite remain independent.
External provisioning quiescence is still required. Regression source is unrun.

The default and maximum retention batch size are defined once in the portable
[`rustok-outbox-ports`](../../modules/rustok-outbox/ports/README.md) contract and
re-exported by storage for bounded receipt and consumer-position maintenance.
This dependency adds no relay runtime or broker client.

The shared native `drain` module owns queue-settlement and borrowed
local-resume admission. `verify_local_resume_in_tx` checks the standalone
queue under its fences, then locks historical cutover records and verifies
completion storage and route obligations. It does not start or commit the
caller's profile transaction or access the broker.
