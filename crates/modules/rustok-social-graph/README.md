# rustok-social-graph

Tenant-scoped owner for social relationships and privacy-relevant relation state.

The executable surface owns `block`, `mute`, and directional `follow` state.
Friendship, lists, recommendations, block/mute management transports, and product
UI remain deferred until matching owner contracts are implemented.

## Interactions

- depends on platform tenant/user identity only through migration ordering and
  tenant-composite foreign keys;
- publishes relation changes through the transactional Events writer selected by
  the host;
- exposes neutral command, privacy read, revision-bearing follow-state read,
  owner-only receipt maintenance, and bounded relation-event replay ports from
  this crate;
- exposes an optional module-owned GraphQL follow transport through the `graphql`
  feature;
- exposes owner-local operational CLI composition through
  `rustok-social-graph-cli`; the adapter delegates to owner maintenance ports and
  never reads receipt storage directly;
- does not depend on Profiles, Notifications, or read foreign-domain persistence;
- the server and other modules may adapt owner ports into consumer-specific runtime ports;
- block is strict and symmetric for privacy evaluation when either direction is active;
- mute is directional from the muting user to the hidden user;
- follow is directional from follower (`source_user_id`) to profile owner
  (`target_user_id`);
- follow presentation reads support one bounded batch of at most 100 target users,
  deduplicate target ids, and return only active relations;
- `SocialGraphFollowReadPort` returns active state plus the optional current revision for one owned source/target pair, including inactive persisted relations;
- user port actors may read or mutate only relation sources they own, while
  service/system actors remain available for owner composition;
- GraphQL `isFollowing`, `followState`, `followUser`, and `unfollowUser` are human-user-only,
  tenant-bound, and call owner ports with deadline and idempotency semantics;
- GraphQL optimistic revisions are represented as positive 64-bit integer strings;
- `SocialGraphCommandPort` persists a versioned owner-private command receipt in the
  same transaction as each committed relation state change;
- receipt identity is unique by tenant and normalized idempotency key, while the
  stored request payload binds source, target, relation kind, requested state, and
  expected revision;
- exact replay returns the original relation response snapshot without rewinding
  newer live relation state; reuse of a key for a different command returns
  `social_graph.idempotency_conflict`;
- receipt payloads are limited to schema version `1`, processing/completed state is
  constrained in PostgreSQL and SQLite, and corrupt/incomplete records fail closed;
- a real relation insert or active-state transition publishes sealed typed event
  `social_graph.relation.state_changed` through `TransactionalEventBus` before the
  receipt is completed and the owner transaction commits;
- the event is an authoritative persisted-revision fact. It carries only relation
  id, source/target user ids, canonical kind, active state, and revision; tenant and
  actor remain envelope metadata, while command idempotency, expected revision,
  request context, and receipt snapshots are excluded;
- receipt replay and exact persisted-state no-op complete without another live event;
  publication failure rolls back relation state and the receipt together and returns
  `social_graph.event_publication_unavailable`;
- GraphQL and Profiles native storefront writes require the host-composed
  `TransactionalEventBus`; read-only Social Graph composition remains DB-only;
- `SocialGraphRelationEventMaintenancePort` is implemented by a separate owner
  service. It accepts only service/system actors with `event_replay` policy and
  selects one tenant-scoped page of at most 1000 persisted relations in stable UUID
  cursor order;
- bounded relation-event replay is enabled only after all active writers use the
  atomic live event path. The UUID cursor therefore covers the fixed historical
  backlog; concurrent new writes already publish their own event;
- dry-run returns the selected count and next UUID cursor without publishing;
  a live page appends every selected event in one transaction, so one failed insert
  rolls the whole page back;
- replay is at-least-once and may repeat the same relation revision. An approved
  consumer must keep Social Graph authoritative and apply events by relation id plus
  monotonic revision, ignoring duplicate or lower revisions before acknowledging;
- replay telemetry is aggregate only: tenant, dry-run mode, limit, cursor presence,
  selected/published counts, duration, outcome, stable code, and retryability. Raw
  cursor values and per-relation identifiers are not logged;
- `SocialGraphReceiptMaintenancePort` is implemented by a separate owner service,
  accepts only service/system actors with write-port policy, and supports explicit
  tenant-scoped dry-run or deletion of at most 1000 completed receipts before a
  caller-selected Unix-time cutoff;
- the cutoff must be a valid timestamp strictly in the past; a future cutoff fails
  with `social_graph.receipt_cleanup_cutoff_future` instead of risking deletion of
  the current replay window;
- cleanup selects schema-v1 completed rows with non-null completion time in stable
  completion/id order, then validates every candidate request/response snapshot
  before deleting any row; one corrupt candidate aborts the whole batch;
- processing, corrupt, another-tenant, and in-window rows are never deleted;
- `rustok-cli social_graph receipt-cleanup` requires explicit `--tenant-id` and
  positive `--retention-days`, derives the cutoff inside the owner-local adapter,
  accepts only a bounded `--limit` from 1 to 1000, and supports `--dry-run`;
- the CLI has no deployment retention default. Its output is aggregate only and it
  calls `SocialGraphReceiptMaintenancePort` rather than owner-private tables;
- cleanup is not scheduled automatically: deployment-specific replay windows,
  cadence, and rollout evidence remain operator-owned;
- `SocialGraphCommandPort` emits stable owner-operation telemetry for block/unblock,
  mute/unmute, and follow/unfollow through `rustok_social_graph::operations`;
- cleanup emits one aggregate `social_graph.receipt_cleanup` operation for policy,
  actor, validation, storage, and success outcomes with tenant, dry-run mode, limit,
  matched/deleted counts, oldest retained completion time, bounded duration, and
  stable error classification; keys and receipt payloads remain excluded;
- command telemetry records only operation, tenant/source/target identifiers,
  outcome, bounded duration, stable error code, and retryability; it does not record
  idempotency keys, expected revisions, locale, channel, claims, roles, or correlation ids;
- missing/error owner state must not be converted into implicit allow.

## Known Limitations / Pending Implementation

- With the standalone `iggy` profile the Index consumer settles deliveries
  through durable Index or DLQ receipts and Iggy offsets. Source-row retention
  and the startup acknowledgement backfill below apply to `outbox_iggy`.
- Semantic DLQ publishing claims are not reclaimed after lease expiry. An
  ambiguous broker send remains `publishing` and requires operator
  reconciliation; the deterministic broker message ID is supplemental
  deduplication only. If the send was confirmed but receipt/Outbox settlement
  failed, the same process retries settlement only and never sends again.
- Raw contract deserialization failures have no trusted candidate envelope identity or
  canonical payload. The neutral poison receipt can preserve exact broker bytes and the
  worker can commit the exact Events cursor after its terminal poison result, but it cannot
  safely write a generic Outbox retention ACK. A matching Social Graph source event
  therefore remains retained for operator reconciliation; the connector delivery UUID
  must never be treated as the source event UUID. Schema-validation failures are
  different: when an envelope decoded, its candidate tenant/UUID/type/payload is retained
  and accepted only after exact comparison with the canonical Outbox row.
- On raw redelivery the worker first looks up any owner DLQ receipt by indexed
  consumer-group/source coordinates and exact bytes. Published/acknowledged
  owner receipts recover through Outbox preparation and ACK only, using the
  same trusted owner identity as startup backfill if decoding is unavailable.
  An unissued reserved owner receipt requires a compatible decoder; a live
  publishing claim waits, and an expired claim requires reconciliation. Neither
  state permits a second neutral publication. Conflicting receipts fail closed.
  Canonical PostgreSQL reservations share an Events physical-source advisory
  fence before receipt row locks; the owner read guard runs on the neutral
  reservation transaction. Broker-delivered Index mutations now take that fence
  before admission and commit a physical source completion with the Index inbox
  and Outbox ACK. It retains coordinates, verified owner identity and SHA-256 of
  source bytes, not a second payload. Both poison stores reject a completed
  physical delivery. Undecodable redelivery recovers a positive completion by
  exact group/stream/topic/partition/offset and SHA-256, verifies any candidate
  identity, prepares Outbox retention if required, and acknowledges through
  Events only after excluding neutral poison. It does not project or publish
  again. Old inbox rows lack source coordinates and cannot be safely backfilled.
  Stop older workers before deployment. Retain physical completions without a
  time-to-live. Neither an ACK nor an Outbox receipt proves non-replayability:
  cursor resets, broker restore and source recreation must also be excluded.
  Canonical server startup durably pins the consumer group's physical
  receipt namespace to the verified Events route before retention preparation
  and cursor open. A different route or pre-existing unbound owner/neutral
  physical history blocks startup; no automatic adoption or route rewrite is
  permitted. Existing installations can use the offline source-route
  adoption command described below only after independent history review.
  Old workers must be stopped before the first binding. This is group-wide
  startup admission, not per-row broker fencing.
  No automatic compaction is admitted until a durable source-incarnation-bound
  replay floor and coordinated maintenance protocol exist. Tenant cascade
  deletion is not a compaction mechanism. Runtime recovery evidence is pending.
- Before typed projection the worker also checks the neutral receipt for the exact
  physical delivery. A decoder upgrade does not replace an existing poison choice;
  a now-validated envelope can satisfy matching Outbox retention before Events ACK.
- The host invokes owner preparation to register the exact event type and backfill
  applied Index inbox plus published/acknowledged DLQ receipts in bounded keyset
  pages before opening the Events contract cursor. Post-commit cursor retries may
  also backfill only after verifying the exact durable Index or DLQ owner receipt.
- A pre-registration Iggy backlog whose source was pruned without any terminal owner
  receipt still fails closed: the owner transaction rolls back and the broker cursor
  remains uncommitted. Operator reconciliation is required; absence alone is never
  treated as successful consumption.
- The Social Graph processor no longer retains `ContractConsumer`, a cursor,
  or an Iggy connection. The server worker keeps the opaque Events handle opened
  through `EventRuntime`; `ServerRuntimeContext` never publishes raw
  `Arc<IggyTransport>`. Connector shutdown is performed through EventRuntime
  after workers drain.

## Verification

```bash
cargo check -p rustok-events --all-targets
cargo test -p rustok-events --test social_graph_contracts -- --nocapture
cargo run -p rustok-events --example event_contract_digests
cargo check -p rustok-index --all-targets
cargo check -p rustok-social-graph --all-targets
cargo check -p rustok-social-graph --features index-consumer --all-targets
cargo test -p rustok-social-graph --features index-consumer index_consumer::tests -- --nocapture
cargo test -p rustok-social-graph --features index-consumer index_dlq_receipt::tests -- --nocapture
cargo check -p rustok-social-graph --features graphql --all-targets
cargo check -p rustok-social-graph-cli --all-targets
cargo test -p rustok-social-graph-cli -- --nocapture
cargo test -p rustok-social-graph --test privacy_sqlite -- --nocapture
cargo test -p rustok-social-graph --test follow_sqlite -- --nocapture
cargo test -p rustok-social-graph --test follow_state_sqlite -- --nocapture
cargo test -p rustok-social-graph --test command_receipts_sqlite -- --nocapture
cargo test -p rustok-social-graph --test receipt_cleanup_sqlite -- --nocapture
cargo test -p rustok-social-graph --test relation_outbox_sqlite -- --nocapture
cargo test -p rustok-social-graph --test relation_event_replay_sqlite -- --nocapture
node scripts/generate/generate-cli-registry.mjs --check
node scripts/verify/verify-social-graph-notification-policy.mjs
node scripts/verify/verify-social-graph-command-receipts.mjs
node scripts/verify/verify-social-graph-receipt-cleanup.mjs
node scripts/verify/verify-social-graph-receipt-cleanup-cli.mjs
node scripts/verify/verify-social-graph-relation-outbox.mjs
node scripts/verify/verify-social-graph-relation-event-replay.mjs
node scripts/verify/verify-profiles-storefront-boundary.mjs
rustok-cli social_graph receipt-cleanup --tenant-id <uuid> --retention-days 30 --limit 100 --dry-run
```

## Documentation

- [CRATE_API.md](CRATE_API.md) — Public API contract, module registration, capability bindings, and domain invariants.

## Offline legacy physical route adoption

Keep all workers that can write Social Graph Index, owner DLQ or neutral
poison decisions stopped across every host, and prevent broker topology,
consumer-group, offset and restore changes. An operator must independently
establish from retained historical deployment/broker evidence that **all**
existing physical decisions for this group belong to one exact Events route
fingerprint. A current fingerprint, matching coordinates or a drained group
alone is not evidence of historical provenance. If evidence is incomplete or
mixed, leave the worker stopped; this command cannot repair such history.

Apply migrations and retain the reviewed evidence file in the operator's
controlled records. Run from the repository root, with the writer database URL
in `RUSTOK_SOCIAL_GRAPH_ROUTE_DATABASE_URL` (not on the command line):

```sh
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- adopt <historical-route-fingerprint> <evidence-file> <operator-id> --attest-offline-history
````

The command hashes the nonempty evidence file, records the supplied operator
identity and digest in the same transaction as the first route binding, and
fails if SQL receipt writers hold conflicting locks. The confirmation is an
operator attestation, not automated proof of broker history or host shutdown.
The DB credential is the offline command's access authority; the operator ID
is a supplied audit label, not independently authenticated. Identical adoption
retries are idempotent; a different route/evidence, a fresh namespace, or an
existing non-adopted binding is rejected. No receipt or broker offset is
changed. Resume only after startup verifies the same observed route. Never
use adoption to switch to another source; route transition and durable replay
floor remain separate work.

## Physical route intake admission

The bound route has an append-only admission generation, initially zero (open).
Each pause advances to an odd generation, each same-route resume to an even
one. The existing owner CLI exposes status and CAS-guarded pause/resume:

```sh
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- status
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- pause <bound-route-fingerprint> <expected-generation> <operator-id>
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- resume <bound-route-fingerprint> <expected-generation> <operator-id>
```

The same database URL environment variable and operator authority apply.
Use the generation printed by status, never a guessed generation. Each change
records the operator label and timestamp, and concurrent/stale requests fail.
Canonical server workers capture the open generation during startup and check
it before broker receive and again after polling before admitting the result.
A failed check closes that cursor without processing/ACK of a newly rejected
delivery. Resume does not reauthorize old worker generations. The check is an
admission observation, not a fence on a delivery already admitted: that work
may settle, and a blocked poll may need explicit host shutdown. Stop all old
binaries before deploying; stop/wait for all active hosts and verify broker
membership separately before any maintenance. Pause neither proves a drained
route nor permits switching fingerprints, resetting offsets or compaction.

### Old-route drain preflight (SQL component)

After stopping publication, pausing intake at the drained tail and stopping
all old workers, use the existing CLI with the exact paused generation:

```sh
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- check-receipts <bound-route-fingerprint> <paused-generation> <outbox|iggy>
```

Choose the historical source profile, not the desired future profile.
The command checks the route/generation and requires every owner and neutral
poison receipt to have durable acknowledged state. Even published receipts
without post-ACK bookkeeping fail closed. For Outbox it also runs the canonical
deployment-wide Outbox drain check, including pending/failed events, open
dispatches, stored consumer positions and outstanding retention obligations.
For standalone Iggy it does **not** check journal/WAL settlement; use the
journal owner's existing verification for that component. No rows are updated.
The SQL preflight holds non-waiting receipt and admission write-exclusion
locks and releases them on exit; it is not global quiescence proof. The Events
facade separately exposes strict paused broker drain (complete retained
history, no group members, exact tail ACKs). Persisting coordinated evidence
and performing a route transition remain separate work. Do not alter receipt
states or offsets to pass this preflight.

### Coordinated durable drain observation (owner API)

The owner maintenance API `record_coordinated_drain_observation` accepts an
Events-owned offline observer, exact route and paused generation, and an
operator audit label. It first observes strict broker drain without joining
or initializing a group, then checks the same paused generation and all
poison receipts under PostgreSQL write-exclusion locks. Every retained
physical decision must also refer to the observed stream/topic and a
nonempty partition at or below its captured tail. Events checks the
actual runtime source profile: canonical global Outbox settlement for legacy
Outbox-Iggy, or the closed journal's bound idle replication slot, confirmed
WAL and route (plus any existing Outbox queue) for standalone Iggy. Evidence
is written once per paused generation with synchronous commit enabled.
Identical retries are accepted; conflicting evidence cannot overwrite it.
Resume and a subsequent pause make earlier evidence historical only.

The existing CLI now supports recording, displaying and revalidating:

```sh
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- record-drain <bound-route> <paused-generation> <iggy-config.json> <operator-id> --attest-offline
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- show-drain
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- revalidate-drain <bound-route> <paused-generation> <iggy-config.json> --attest-offline
```

Use the exact historical, resolved Iggy configuration JSON (the IggyConfig
object, not full server settings), stored in an operator-controlled file with
restricted permissions. The broker must already be running, including the
bundled loopback endpoint if applicable. The observer never launches it,
creates or updates topology, joins groups or changes offsets. The persisted
Events profile must be broker-backed; it is rechecked under SQL locks.
The revalidation command repeats all checks and compares exact saved evidence;
it never creates or replaces a record. The CLI is not a transition command.
It does not authorize a route transition or establish a replay floor. External publication, membership,
reset and restore changes must remain excluded before, during and after the
observation; SQL cannot fence those changes, and no broker I/O is performed
under the SQL locks. Revalidate live state before any subsequent transition.

### Physical namespace versus logical obligation

The consumer preparation owns the exact physical group used for the Events
cursor, owner DLQ keys, raw completion lookup and neutral poison exclusion.
The logical Outbox consumer key and Index inbox source remain unchanged across
physical namespace changes. DLQ broker IDs include the physical group. The
current public preparation path still selects the original group; no alternate
namespace is admitted yet. A durable successor selection and verified cutover
must precede any change of that group. Do not manually change the group name.

### Durable successor reservation

`select_physical_successor` rechecks the existing old-route drain observation
and reserves one immutable successor for its exact paused generation in the
same SQL transaction as receipt and source settlement verification. The
requested target fingerprint is intent, not verified target readiness. The
owner generates a unique physical group name in a reserved namespace; the
ordinary bind and legacy adoption paths refuse those names. A matching retry
returns the same selection, while another target/operator is rejected.
Resume invalidates selection eligibility; later pauses cannot reuse the
reserved group. The original binding, receipts, admission and broker offsets
are not changed by reservation. The next stage must prove target readiness
and atomically activate the successor before any worker may open its cursor.

The existing operator CLI exposes reservation and inspection:

```sh
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- select-successor <bound-route> <paused-generation> <old-iggy-config.json> <target-route> <operator-id> --attest-offline
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- show-successor
```

Use the historical broker configuration for the old-route revalidation, and
the intended distinct target fingerprint as the selection. Do not configure
a server to use the reserved group manually. The selection is not an observed
target boundary or a broker-side reservation. A resume abandons the current
selection permanently; the recorded name remains reserved and cannot be reused.

### Pristine target admission

The first supported successor policy is deliberately narrow: the target
`domain` topic must be empty, with an existing reserved group, zero group
members and no committed offsets on any partition. The target observer
validates the exact intended route, persisted durability, complete retained
history and unchanged topic/partition/group observations. It does not create
topology, join the group, initialize offsets or skip target messages. A
nonempty target requires a separate explicit migration protocol; never delete
messages or reset offsets to make this check pass.

The owner `admit_successor_target` operation observes the target, then repeats
old-route drain checks and requires exact stored evidence under the same SQL
locks as the target admission write. It rechecks the reservation and absence
of successor physical history and stores the full observed target boundary
once, accepting only exact retries. Resuming the old generation invalidates
both selection and target eligibility. The target must be independently
provisioned, its provenance established, and both brokers and publishers kept
quiescent throughout maintenance. Observational emptiness is not proof against
metadata-preserving restore. Target admission does not activate the successor,
change the Events source profile or establish a replay floor.

Use the operator CLI after selecting the successor and independently
provisioning the exact reserved group on the intended existing target:

```sh
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- admit-target <bound-route> <paused-generation> <old-iggy-config.json> <target-iggy-config.json> <operator-id> --attest-offline
cargo run -p rustok-server --no-default-features --features mod-social_graph --bin rustok-social-graph-source-route -- show-target
```

Both configuration files contain the exact resolved IggyConfig object and
must be protected. The target fingerprint is read from the reservation,
not selected again by the CLI. Both observer connections are closed on exit.
The printed boundary is historical evidence, not proof that either broker
has remained unchanged. Do not start a successor worker or change the
publisher route on the basis of this observation alone.

### Atomic closed namespace handover (owner API, not yet operational)

The owner API `commit_closed_namespace_transition` repeats both broker
observations, requires exact existing target and old drain evidence, and
commits successor binding, initial paused generation 1 and predecessor
retirement in one synchronous PostgreSQL transaction. The predecessor cannot
be resumed, and its previously current observations become historical.
Ordinary bind/adopt cannot activate the successor; ordinary resume refuses
reserved groups. The SQL selection can be inspected but no cursor may open.

Do not invoke this irreversible operation on a serving deployment yet.
The standalone WAL checkpoint and publisher route authority still need a
coordinated source-release protocol, as does runtime successor startup.
The CLI intentionally does not expose the commit operation until those
steps are available. The SQL handover neither rebinds a publisher nor
modifies broker offsets. External quiescence remains mandatory throughout.

The read-only `status` command now distinguishes the selected closed successor
from its retired predecessor. Normal intake checks observe retirement and
generation in one SQL statement; they reject all reserved successor names
until source release exists. Retired namespaces are not eligible for new
drain, successor selection, or target admission operations.

The publisher checkpoint is deployment-wide, not Social Graph-owned. The
Events standalone journal rebind preflight now checks all canonical journal
topics, declared and observed groups on both routes, global neutral receipt
settlement/coordinate coverage, closed WAL and host completion coverage.
A target group that reuses a neutral receipt namespace with history is
rejected. This does not settle other owner-specific receipt stores, perform
source rebinding or authorize this owner's closed handover in production.

### Global closed journal handover

For standalone Iggy journal transitions the Events global operator invokes
the Social Graph closed-handover adapter inside its maintenance transaction.
The adapter reuses the canonical paused receipt checks, verifies the exact
stored drain observation including SQL source evidence, and binds the
reserved successor at closed admission generation 1 while retiring the
predecessor. It never opens the successor cursor or commits independently.
The journal checkpoint and owner transition therefore cannot be committed
separately by this operator. Successor release remains unavailable. Earlier
journal transitions without the corresponding owner binding need explicit
reconciliation, not manual admission changes.
