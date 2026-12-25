# rustok-social-graph / CRATE_API

## Public surface

## Public modules

- `entities`
- `error`
- `follow_read`
- `graphql` behind feature `graphql`
- `index`, `index_privacy`, and `index_privacy_shadow` behind feature `index`
- `index_consumer` and `index_dlq_receipt` behind feature `index-consumer`
- `maintenance`
- `migrations`
- `model`
- `observability`
- `ports`
- `service`
- `module`

## Platform Capability Bindings

- **Core Module Registration**: Exposes `SocialGraphModule` implementing `RusToKModule` (slug `"social_graph"`) and `MigrationSource`.
- **Social Graph Services and Ports**:
  - `SocialGraphService`: Authoritative owner service managing user relations (follows, blocks, mutes).
  - `SocialGraphCommandPort`: Command port for idempotent relation mutations.
  - `SocialGraphPrivacyReadPort`: Authoritative reader for privacy boundaries (blocks, mutes, follow policy).
  - `SocialGraphFollowReadPort`: Authoritative reader for revision-bearing follow states.
  - `SocialGraphReceiptMaintenancePort`: Bounded idempotency receipt cleanup.
  - `SocialGraphRelationEventMaintenancePort`: Bounded replay of relation state change events.
- **Index Projection Integration** (feature `index`):
  - `IndexSocialGraphPrivacyReadPort`: Projected reader for search/index cluster.
  - `IndexShadowSocialGraphPrivacyReadPort`: Comparison shadow verifying index projection correctness against authoritative owner port.

## Domain Collaborations

- **`rustok-profiles` / `rustok-users`**: Consumers of relation and privacy states.
- **Events** defines `social_graph.relation.state_changed`. The indexing worker consumes it directly from the configured Iggy stream.
- **`rustok-index`**: Index projection and schema registration target.
- **`rustok-iggy`**: Durable event relay and consumer positioning.

## Owner services and ports

SocialGraphService::new(DatabaseConnection) creates a read-only owner service; relation
writes fail closed until a transactional event bus is supplied.

SocialGraphService::with_event_bus(DatabaseConnection, TransactionalEventBus) creates the
write-capable owner service used by GraphQL and native storefront composition.

- `SocialGraphCommandPort::set_relation` owns validated, idempotent relation commands.
- [`rustok-social-graph-ports`](ports/README.md) publishes `SocialGraphPrivacyReadPort`, validated pair and bounded batch DTOs, and `SocialGraphPrivacyRuntime`, without owner runtime or storage. The root re-exports the same types for compatibility; the host binds the selected authoritative implementation. Results contain only distinct requested target IDs. Consumer admission must reject out-of-scope results; no projection authorizes profile privacy.
- `IndexSocialGraphPrivacyReadPort` is the typed Index projection reader.
- `IndexShadowSocialGraphPrivacyReadPort` compares Index with the authoritative owner port
  while always returning the owner result.
- `IndexPrivacyShadowObservation` is the telemetry-neutral bounded comparison record consumed
  by a host-owned Prometheus adapter.
- `SocialGraphFollowReadPort` exposes revision-bearing follow state and is not served from
  the current Index schema.
- `SocialGraphReceiptMaintenancePort` owns bounded completed-receipt cleanup.
- `SocialGraphRelationEventMaintenancePort` owns bounded replay of authoritative facts.
- `SocialRelationKind::{Block, Mute, Follow}` defines canonical persistence and event values.

Authoritative privacy and follow-state reads bound storage work, including
connection acquisition, by the caller's deadline. A timed-out read returns
retryable `port.deadline_exceeded`, not a negative relation or an empty batch.
Tenant scope, actor admission, and absent-relation semantics are unchanged.

## Command and receipt contract

- Commands require a valid tenant, deadline, non-empty idempotency key, actor/source
  ownership, distinct target, canonical kind, and optional expected revision.
- Receipt identity is tenant plus normalized idempotency key, and one key binds one complete
  command identity.
- Receipt reservation, mutation, optional event append, response snapshot, completion, and
  commit share one owner transaction.
- Exact receipt replay returns the committed response without publishing another event.
- Identity reuse fails as `social_graph.idempotency_conflict`.
- Corrupt, incomplete, unsupported, or revision-conflicting state fails closed.

## Events and authoritative replay

- The module publishes sealed `social_graph.relation.state_changed` v1 through
  `TransactionalEventBus::publish_contract_in_tx`.
- Payload contains relation ID, source/target user IDs, canonical kind, active state, and
  revision; request context and receipt internals are excluded.
- New relations and real active-state transitions publish before the shared commit.
- Receipt replay and persisted-state no-op publish no new live event.
- Missing transactional publication returns `social_graph.event_publication_unavailable`
  and rolls relation plus receipt back together.
- Bounded Social Graph replay republishes the same sealed facts. Consumers must handle
  duplicate/stale delivery through monotonic revision.
- Social Graph persistence remains authoritative for drift repair.

## Optional Index projection

Feature `index` enables generic Index conversion, typed privacy comparison, and neutral shadow
observations without moving source authority into Index.

- `social_graph_relation_index_schema()` declares non-localized relation records keyed by
  tenant and relation ID.
- `social_graph_relation_index_mutation(tenant_id, event_id, event)` accepts only a
  validated sealed `SocialGraphRelationEvent`.
- Active revisions become `IndexMutation::Upsert`; inactive revisions become revisioned
  `IndexMutation::Delete` tombstones.
- Relation revision becomes Index `source_version`.
- Projection conversion contains no database, broker, or privacy authorization logic.

## Typed Index privacy reader

`IndexSocialGraphPrivacyReadPort::new(Arc<dyn IndexStructuredQueryReadPort>)` stores only
the selected portable capability from `rustok-index-ports`. The server obtains it from
the existing canonical Index query runtime. It receives no database or SQL compiler,
never constructs `PostgresIndexQueryPort`, and never reads `social_graph_relations`.

- Block checks preserve either-direction semantics through typed `And` and `Or` filters.
- Mute and follow checks remain directional.
- Follow reads preserve source-actor validation.
- Follow batches retain the 100-target bound, deduplicate input, use typed `In`, validate
  exact source, target and kind, reject duplicate/foreign results, and return sorted IDs.
- Pair reads also verify the exact returned relation and reject malformed projected
  fields, unexpected pagination metadata, or result oversize. Only blocks accept a
  reversed pair and a bounded indication of a second matching direction.
- All operations preserve `PortCallPolicy::read`, tenant parsing, and self-relation rejection.
- Missing tenant schema or storage availability maps to retryable
  `social_graph.index_privacy_unavailable`.
- Plan/compiler/decoder/backend/result-contract drift maps to non-retryable
  `social_graph.index_privacy_contract_invalid`.

The typed reader is not independently authorized to decide privacy. A successful empty result
may be stale and therefore cannot prove that no current block or mute exists.

## Non-authoritative Index privacy shadow

`IndexShadowSocialGraphPrivacyReadPort` owns an authoritative
`Arc<dyn SocialGraphPrivacyReadPort>`, the typed Index reader, and an
`Arc<dyn IndexPrivacyShadowObserver>`.

- Every method executes the owner read first.
- Owner error is returned unchanged.
- After owner success, the same request is issued to Index for comparison.
- The projected comparison receives only the remaining caller deadline budget measured from
  entry to the shadow wrapper.
- Budget exhaustion or projected timeout records retryable
  `social_graph.index_privacy_unavailable` without changing the owner result.
- All four methods return the owner result; the Index shadow never authorizes or suppresses.
- Boolean comparisons classify `match_positive`, `match_negative`, `false_negative`, or
  `false_positive`.
- Follow batches compare sets and classify empty/non-empty matches, `batch_missing`,
  `batch_extra`, or `batch_mixed`.
- Projection failure records `error`, a bounded `IndexPrivacyShadowFailureCode`, and
  retryability.
- `IndexPrivacyShadowObservation` contains only operation, outcome, comparison duration,
  optional bounded failure code, and optional retryability.
- Logs contain operation, fixed outcome, booleans/counts, retryability, and comparison
  duration only.
- Tenant, user, relation, entity, payload, SQL, and raw storage details are absent from the
  neutral observation contract and logs.

The Social Graph crate has no telemetry dependency. `rustok-server` owns the host-owned
Prometheus adapter from `IndexPrivacyShadowObservation` to the single process metrics
registry.

The final notification block/mute policy uses the wrapper only when
`RUSTOK_SOCIAL_GRAPH_INDEX_PRIVACY_SHADOW_ENABLED=true`. The shadow is default-off. When
disabled, ordinary owner policy remains unchanged. When enabled, successful collector
registration and `SharedIndexQueryRuntime` are required, but the owner result remains
authoritative. Custom notification block/mute runtimes retain priority.

Metrics-disabled or uninitialized telemetry fails explicit shadow activation rather than
silently running an unmeasured evidence mode. Authoritative cutover remains blocked until
retained per-tenant freshness/watermark, lag, positive/negative parity, outage/recovery,
repair, latency, and negative-result fail-closed evidence exists.

## Privacy shadow metric contract

The host-owned Prometheus adapter publishes:

- `rustok_social_graph_index_privacy_shadow_observations_total{operation,outcome}`;
- `rustok_social_graph_index_privacy_shadow_failures_total{operation,error_code,retryable}`;
- `rustok_social_graph_index_privacy_shadow_comparison_duration_seconds{operation,outcome}`;
- `rustok_social_graph_index_privacy_shadow_last_observation_timestamp_seconds{operation,outcome}`.

Operations are fixed to `blocks_between`, `source_mutes_target`, `source_follows_target`, and
`source_follows_targets`. Error-code labels are limited to
`social_graph.index_privacy_unavailable`, `social_graph.index_privacy_contract_invalid`, or
`other`. The adapter never emits tenant and user identifiers, relation/entity IDs, payload,
SQL, or raw storage error labels.

These metrics are measurement source only. They do not define sample thresholds, freshness
watermarks, scrape retention, admission, alerts, or authorization.

## Durable Index consumer

Feature `index-consumer` adds optional persistent Iggy consumption on top of `index`.

- `SocialGraphIndexProjector` accepts a selected `SocialGraphIndexProjectionFactory`.
  Index owns tenant schema registration, exact delivery validation and durable apply
  through `IndexMutationProjectionPort`; Social Graph supplies the transaction for
  the physical owner completion and Outbox retention. The server selects the factory
  from Index runtime extensions before admitting a source route; no runtime fallback
  is constructed by Social Graph.
- `SocialGraphIndexConsumer::prepare_standalone` prepares the owner-side
  processor and receipt state for the existing `domain` group without opening
  a broker cursor or performing Outbox registration.
- `SocialGraphIndexConsumer::prepare` registers required Outbox consumer
  `rustok-social-graph-index` for the exact event type
  `social_graph.relation.state_changed`, then backfills durable Index inbox and
  terminal DLQ receipts before the server opens the group through Events.
- `SocialGraphIndexConsumerPreparation::into_consumer` creates a processor
  containing only the projector, owner DLQ receipt store and publisher identity.
  It does not retain `ContractConsumer`, a cursor, or an Iggy connection.
- For broker deliveries the physical source fence also covers Index admission;
  the owner records the positive physical completion in the same transaction
  (coordinates, owner identity, SHA-256). Both poison claims reject it.
- `bind_physical_source_route` pins the canonical consumer group's physical
  namespace to the verified Events route before preparation/cursor startup.
  A different route, closed admission or existing unbound physical history
  is rejected. Returns the admitted generation.
- `physical_route_admission`, `change_physical_route_admission` and
  `check_physical_source_admission` expose the append-only admission gate.
  Generation zero/even is open, odd is paused. Changes require the exact
  current generation and route, record an operator label and advance once;
  resume does not authorize an earlier worker. Admission is checked before
  and after opening and polling the cursor. Already admitted work may settle;
  pause does not establish broker drain or global quiescence.
- `verify_paused_receipt_drain_on` checks the exact paused generation and
  owner/neutral receipt settlement under transaction-local write exclusion.
  `verify_paused_receipt_drain` optionally includes the canonical global
  Outbox drain in that transaction. Neither operation changes receipts or
  proves standalone journal/broker drain; the caller owns quiescence.
- `record_coordinated_drain_observation` observes the broker via the existing
  Events offline observer, then rechecks the exact paused generation, physical receipt
  coordinates and source-specific Outbox/WAL settlement under SQL locks.
  Records immutable evidence for that pause with synchronous commit enabled.
  `current_drain_observation` exposes only the still-current pause's evidence.
  These are offline historical observations, not transition authority or a
  replay floor. The CLI supports record/show/revalidate; revalidation repeats
  all checks and requires exact existing evidence, with no insertion.
  Actual transition must still revalidate at its own commit boundary.
- `adopt_legacy_physical_route` is the offline owner maintenance operation,
  exposed by the `rustok-social-graph-source-route` binary. It records the
  independently attested historical route, operator label and evidence SHA-256
  atomically. It rejects a different existing binding, non-identical retries,
  fresh namespaces and concurrent SQL receipt writers. It cannot verify broker
  provenance or global quiescence itself and never changes offsets or receipts.
- `prepare_raw_projection_acknowledgement` verifies the exact positive physical
  result and prepares any Outbox retention obligation without decoding or
  applying a mutation. The host excludes neutral poison and invokes Events ACK.
  A conflicting result or digest fails closed; no DLQ publication is performed.
- The Index inbox/projection and exact tenant/type/payload-verified Outbox ACK
  commit in one caller-owned SQL transaction through
  `PostgresMutationStore::apply_in_transaction`.
- Live new-effect ACK requires the canonical source row. Post-commit recovery
  may use terminal backfill only after verifying the exact durable Index/DLQ
  receipt; a pre-registration message with no terminal owner receipt and a
  missing source remains fail-closed for operator reconciliation.
- Schema persistence is tenant-scoped, exact-version idempotent, monotonic, and
  fail-closed for drift, retired state, invalid tenant, unsupported backend, or
  storage failure.
- The server obtains the opaque `ContractConsumer` from
  `EventRuntime::open_contract_consumer` and keeps it in the worker. The
  processor receives only `ContractEventDelivery` and `ContractDecodeFailure`
  values from the Events boundary.
- `project_consumed` persists or recognizes the owner result without receiving,
  acknowledging, or closing a broker cursor.
- `should_terminalize_to_dlq` preserves already-selected durable DLQ work even
  if policy for new DLQ decisions is disabled.
- `publish_consumed_to_dlq` reserves and settles the owner receipt around an
  Events-supplied physical publication callback.
- `acknowledge_consumed` verifies a terminal Index/DLQ receipt and commits any
  Outbox retention obligation before invoking the Events ACK callback. Post-ACK
  DLQ bookkeeping remains best-effort.
- `prepare_decode_failure_acknowledgement` commits the exact Outbox retention
  obligation only when candidate envelope tenant/UUID/type/payload match the
  canonical source row. The server performs physical cursor ACK through Events
  only after the neutral poison receipt is durably published.
- `Applied`, `Duplicate`, and `StaleIgnored` are terminal outcomes.
- Unrelated validated sealed families are acknowledged without schema
  registration or mutation.
- Stable error classification exposes no schema JSON, payload, identity, or
  private storage cause.

The Events cursor is acknowledged only after durable projection or a durable
terminal DLQ result exists and that result is committed. The processor must not
authorize privacy from projection, receipt, broker, or lag state.

## Decoded and raw poison recovery

- The Social Graph DLQ receipt binds tenant, consumer group, event ID, exact broker
  coordinates, original bytes, stable error code, and projection attempt count.
- Receipt states are `reserved`, leased `publishing`, terminal `published`, and
  bookkeeping-complete `acknowledged`.
- A deterministic RFC 9562 UUIDv8 binds immutable receipt identity and is reused across
  publication retries.
- Published or acknowledged receipts skip projection and republication and enter
  acknowledgement-only recovery.
- The transitional route commits the exact Outbox retention ACK before the
  broker cursor. The later acknowledged DLQ bookkeeping remains best-effort.
- Broker success before durable `published` remains an explicit duplicate ambiguity; no
  exactly-once claim is made without retained broker deduplication evidence.
- Raw deserialization failures retain exact bytes and coordinates without inventing tenant
  or event facts; they cannot release Outbox retention without a decoded candidate envelope.
- Neutral raw poison receipts do not publish, acknowledge, authorize, or choose policy.
- Decoded or raw poison state must not authorize Profiles privacy or presentation.

## Server-owned optional lifecycle

- `mod-social_graph` composes `index-consumer`, but execution remains default-off until
  `RUSTOK_SOCIAL_GRAPH_INDEX_CONSUMER_ENABLED=true`.
- Explicit worker enablement requires a worker-capable host and effective `iggy` or `outbox_iggy`.
- The server worker obtains its opaque `ContractConsumer` through
  `EventRuntime::open_contract_consumer`; the domain processor never retains the
  cursor or raw transport. `EventRuntime` owns the private `IggyConsumerRuntime`
  and closes the connector after all consumer workers drain.
- Projection, DLQ publication, receipt transitions, and acknowledgement use bounded retry.
- Existing durable poison work continues toward its selected terminal result if policy for
  new DLQ decisions changes.
- Enabled worker absence, termination, or invalid readiness is critical; disabled execution
  contributes no readiness failure.
- The position observer is read-only telemetry and never consumes, acknowledges, projects,
  or owns readiness.

## Metrics

- Runtime consumer metrics use bounded labels for consumer, stage, outcome, result, reason,
  aggregation, and stable code.
- Privacy shadow metrics use fixed operation/outcome domains and bounded error-code mapping.
- Tenant, event, relation, partition, offset, payload, broker ID, acknowledgement token,
  credentials, raw error text, and privacy request identities are forbidden labels.
- Lag is published only from a complete every-partition snapshot plus group checkpoint.
- Incomplete snapshots clear lag gauges rather than presenting stale values.
- Event age, one observed offset, and local cursor counters are not valid lag inputs.

## Authority boundary

- Social Graph owner storage, commands, events, replay, drift repair, and privacy decisions
  remain authoritative for block, mute, and follow.
- Notification block/mute policy may run the approved Index projection only through
  `IndexShadowSocialGraphPrivacyReadPort`, which always returns the owner result.
- Index shadow mismatch or failure never authorizes, suppresses, widens, or changes policy.
- Privacy shadow observations and metrics observe parity but must not authorize or suppress.
- Profiles privacy, presentation visibility, and revision-bearing follow state must not
  authorize from Index state, DLQ receipts, broker IDs, deduplication state, consumer lag, or
  shadow metrics.
- Projection infrastructure must not independently authorize presentation.

## Dependencies

- `rustok-api`: port context, actor, deadlines, idempotency, replay policy, typed errors.
- `rustok-core`: module and migration contracts.
- `rustok-events`: sealed relation event family.
- optional `rustok-events-embedded`: typed contract delivery values and Events-owned
  cursor/poison capability; no raw transport construction.
- optional `rustok-index`: schema conversion, registration, mutation persistence, and typed
  query runtime consumption.
- `rustok-outbox-storage`: canonical SQL delivery receipt integration; the Outbox runtime is only a dev fixture.
- `sha2`: deterministic receipt-bound UUIDv8 derivation.

## Common mistakes

- Writing through `SocialGraphService::new(db)` and silently losing events.
- Publishing arbitrary strings or publishing after relation commit.
- Emitting an event for receipt replay or persisted-state no-op.
- Reading Social Graph tables from Profiles, Index, or another consumer.
- Constructing `PostgresIndexQueryPort` in Social Graph or bypassing
  `SharedIndexQueryRuntime`.
- Returning the Index result from the privacy shadow instead of the owner result.
- Treating shadow mismatch, error, empty projection, observation, or metric as a privacy
  decision.
- Treating schema readiness as a freshness watermark.
- Logging tenant/user/relation identities from shadow comparison.
- Adding tenant, user, relation, entity, payload, SQL, or raw error metric labels.
- Adding a telemetry dependency to the Social Graph owner instead of using the host-owned
  Prometheus adapter.
- Enabling the evidence shadow without the single process Prometheus registry.
- Using Index for revision-bearing follow state or Profiles presentation authorization.
- Acknowledging before durable Index or DLQ result completion.
- Inventing tenant/event identity for undecodable bytes.
- Treating a deterministic broker ID as an exactly-once guarantee.
- Republishing DLQ content during acknowledgement-only recovery.
- Publishing lag from an incomplete snapshot.
- Authorizing Profiles visibility from projection or poison state.

## Minimum Contract Set

### Input DTOs/Commands

- `SetSocialRelationCommand`: Idempotent mutation command specifying source/target user, relation kind (`Block`, `Mute`, `Follow`), and active state.
- `SocialGraphPairRequest`, `SocialGraphFollowBatchRequest`: Query specifications for relation checks.
- `SocialGraphReceiptCleanupCommand`, `SocialGraphRelationEventReplayCommand`: Maintenance commands for receipt lifecycle and event drift repair.

### Domain Invariants

- Tenant isolation is strictly enforced across all relation reads and mutations.
- Self-relations (source == target) are invalid and fail closed.
- Atomic mutation and receipt commit ensures idempotency and zero duplicate side effects.
- Authoritative persistence remains the single source of truth; index shadows only observe parity.

### Events / Outbox Side Effects

- Publishes `social_graph.relation.state_changed` v1 with the owner transaction.
- Payloads contain relation ID, source/target IDs, kind, active status, and monotonic revision.

### Errors / Failure Codes

- `SocialGraphError` variants: `Validation`, `IdempotencyConflict`, `NotFound`, `Database`, `StorageUnavailable`, `EventPublicationUnavailable`.
- Stable failure codes:
  - `social_graph.idempotency_key_invalid`
  - `social_graph.idempotency_conflict`
  - `social_graph.command_receipt_corrupt`
  - `social_graph.event_publication_unavailable`
  - `social_graph.receipt_cleanup_forbidden`
  - `social_graph.receipt_cleanup_limit_invalid`
  - `social_graph.receipt_cleanup_cutoff_invalid`
  - `social_graph.receipt_cleanup_cutoff_future`
  - `social_graph.relation_event_replay_forbidden`
  - `social_graph.relation_event_replay_limit_invalid`
  - `social_graph.storage_unavailable`
  - `social_graph.index_privacy_unavailable`
  - `social_graph.index_privacy_contract_invalid`
  - bounded `social_graph.index.*` projection and DLQ families
  - bounded `iggy.connector.poison_*` raw poison families
  - bounded `iggy.contract.decode_invalid` and `iggy.contract.schema_invalid`
  - bounded `iggy.consumer_position.*` observation families


The physical cursor group is carried by the prepared consumer and exposed via
`physical_group()` for the host cursor. The stable logical Outbox obligation
is `SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY`, distinct from physical identity.
Standalone production startup uses `prepare_admitted_standalone` to resolve
the committed namespace, bind that exact group and carry its admission
generation into preparation and cursor startup. It never falls back to the
original group after retirement. The selected successor still refuses intake
until the global release protocol is installed. Historical Outbox startup
retains the original logical group.

- `select_physical_successor` repeats old-route drain revalidation and
  records a fresh group plus intended target fingerprint in the same SQL
  transaction. `current_successor_selection` returns only the current
  pause's reservation. The operator CLI exposes select/show-successor.
  Matching retries are idempotent; resume invalidates eligibility without
  deleting history. Ordinary bind/adopt refuse reserved names. No broker
  group creation, target admission, or active route switching occurs yet.

- `admit_successor_target` independently observes the reserved target's
  pristine topic and idle group, then revalidates predecessor drain and
  stores its exact boundary under the same SQL locks. All partition offsets
  must be absent; a nonempty target is refused. `current_successor_target_admission`
  exposes evidence for the still-current pause. Operator CLI: admit-target
  and show-target. No broker mutation or runtime activation occurs.

- `commit_closed_namespace_transition` implements an irreversible SQL-only
  handover to a successor bound at paused generation 1 after matching both
  stored broker observations and old source settlement. The previous group
  is retired and cannot resume. `selected_physical_group` and CLI status
  inspect the selected namespace, not intake authority. Source release and
  runtime activation are missing; do not invoke the handover in production.
  The commit operation is intentionally not exposed in CLI yet.

- `PhysicalSuccessorSelection` implements the Events
  `OfflineOwnerRouteSettlement` preflight port. It rechecks the exact still
  paused predecessor generation, owner receipt tails, durable reservation
  and both saved broker boundaries on the caller's transaction. A selected
  target with any SQL binding or receipt history is refused. This adapter
  does not authorize publisher rebinding or commit the owner transition.

The first standalone journal successor is admitted only if its committed
transition, exact route, global immutable release, selected owner group and
open owner generation 2 agree. Global release appends the owner admission
epoch in the same transaction as journal release. Ordinary owner pause/resume
still refuses successor groups. Further successor epochs are not supported.
