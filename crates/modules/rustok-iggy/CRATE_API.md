# rustok-iggy / CRATE_API

## Platform Capability Bindings
- Implements `EventTransport` contract from `rustok-core` and `rustok-events`.
- Integrates with `rustok-iggy-connector` for bundled server lifecycle and TCP client connection pooling.

## Domain Collaborations
- Collaborates with `rustok-outbox` for event publishing.
- Collaborates with RusToK domain modules (e.g. `rustok-social-graph`, `rustok-commerce`) via persistent consumer groups.

## Public Modules
`config`, `consumer`, `contract_consumer`, `contract_decode_failure`, `dlq`, `health`, `partitioning`, `producer`, `serialization`, `topology`, `transport`.
`position` and `postgres_journal` require feature `iggy`.
`migrations` exposes `EventEvidenceMigration` and `JournalCheckpointMigration`
for the PostgreSQL evidence and checkpoint tables.

The `rustok-iggy-journal` binary (feature `iggy`) exposes the first
checkpoint operation as `initialize-checkpoint <slot> <publication>`.
See the [cutover prerequisites](./docs/README.md#initialize-the-first-checkpoint).

## Primary Public Types and Signatures
- `pub struct IggyTransport` (implements `EventTransport`)
- `PostgresEventJournal` appends validated envelopes inside the owner transaction
  using a deployment-provisioned PostgreSQL `pgoutput` slot.
- `PostgresJournalTransport` accepts events inside owner transactions or opens
  a transaction for an independent publication. Write-once calls compare a
  digest of canonical event facts and retain the envelope from the first append.
  `initialize_checkpoint` records an idle slot and its initial position during
  the first Iggy cutover. The publisher requires that checkpoint. The writer
  also requires the first publisher to have bound the admitted Iggy route.
  `open_publisher` verifies the replication session against this writer's
  database connection and pins the admitted Iggy route before forwarding.
  `forward_batch` persists one
  checkpoint for a batch of committed transactions, after durable Iggy
  acknowledgement and before applying the PostgreSQL replication feedback.
  During idle periods, it checkpoints a PostgreSQL heartbeat transaction.
  `PostgresJournalPublisher::run` accepts a host stop signal, completes an
  admitted transaction and saves the final checkpoint before closing its
  connection and verifying release of the slot.
- `pub enum IggyMode { Bundled, External }`
- `pub struct BundledConfig`, `ExternalConfig`, `IggyConfig`
- Bundled transport connects over TCP to the configured bundled port on loopback. External addresses, protocol and TLS options apply to external mode.
- `pub enum TopicDurability { Replicated, Persisted }` and `pub struct TopicTopologyOptions` describe per-topic message/offset durability and retention.
- `IggyConfig::validate()` rejects invalid topology and retention values before connecting; `IggyConfig::topic_options()` materializes the broker policy for `domain`, `system`, `module_build`, and `dlq`.
- `IggyConfig::outbox_route_fingerprint()` includes replication, retention, and durability policy as well as endpoint/topology identity.
- `IggyTransport::committed_group_offsets()` reads stored offsets on the transport's admitted broker connection. Keys are one-based partition numbers. An unstored offset is omitted.
- `IggyTransport::verify_initialized_cutover(&boundary)` checks the running group's identity and the minimum offsets recorded at initialization. It leaves the group's current progress intact.
- `IggyTransport::capture_cutover_boundary(group, topic)` reads a paused group's tail offsets and returns a serializable `IggyCutoverBoundary` bound to the admitted route and actual broker history.
- `IggyDrainObserver::connect` attaches to an existing broker (including
  the configured bundled loopback endpoint) without spawning a process or
  changing topology. It uses the same route fingerprint and strict drain
  check as the transport; its API cannot publish, join or seed offsets.
- `IggyTransport::verify_paused_group_drain(group, topic)` requires persisted
  messages/offsets and an unchanged admitted route around the strict,
  zero-membership broker observation. It cannot establish publisher
  quiescence or protect against a later reset/restore.
- `IggyTransport::initialize_cutover(&boundary)` initializes missing offsets after the caller proves old-route completion and stops publishers and group workers. It accepts matching retries, rejects conflicting stored offsets, and leaves empty partitions uninitialized.
- `producer::event_topic` resolves the same topic for publication and consumer registration.
- `pub trait EventSerializer` + `JsonSerializer`, `MessagePackSerializer`
- `EventSerializer::{serialize, deserialize}` for established root envelopes
- `EventSerializer::{serialize_contract, deserialize_contract}` for sealed typed-family envelopes
- `pub struct TopologyManager`, `ConsumedEvent`, `PersistentConsumerGroup`,
  `PersistentEventDelivery { Event, DecodeFailure }`, `ConsumedEventDecodeFailure`,
  `RootDecodeFailureKind`
- `pub struct ConsumedContractEvent`, `PersistentContractConsumerGroup`
- `pub enum PersistentContractDelivery { Event, DecodeFailure }`
- `pub struct ConsumedContractDecodeFailure`, `pub enum ContractDecodeFailureKind`
- `PersistentContractConsumerGroup::receive_delivery()` exposes either one validated contract event or one exact-byte typed decode failure without committing the source offset.
- `PersistentContractConsumerGroup::acknowledge_decode_failure(...)` commits only the exact cursor delivery and never chooses or publishes poison policy.
- `PersistentConsumerGroup::receive_delivery()` exposes a validated root event or exact-byte root decode failure without committing the source offset.
- `PersistentConsumerGroup::acknowledge_decode_failure(...)` commits only the exact root cursor delivery after the owner has persisted its terminal result.
- `ConsumedEventDecodeFailure::{stable_error_code,delivery_id,to_dlq_entry}` exposes bounded root classification, deterministic connector delivery UUIDv8, and a lossless DLQ entry.
- `ConsumedContractEvent::raw_payload()` exposes exact received JSON or MessagePack bytes for lossless owner-directed DLQ publication.
- `ConsumedContractDecodeFailure::{stable_error_code,delivery_id,to_dlq_entry}` exposes bounded classification, a deterministic connector delivery UUIDv8, and a lossless DLQ entry without inventing tenant or decoded event facts.
- `DlqEntry::with_broker_message_id(Uuid)` attaches a stable owner-derived Iggy message-header identity without changing the original event ID.
- `IggyConsumerPositionObserver::connect(&IggyConfig, group, topic)` opens a read-only SDK client to the already-running configured endpoint.
- `IggyConsumerPositionObserver::snapshot()` returns `ConsumerPositionSnapshot` with every topic partition, its committed group offset, current high-watermark, and message count.
- `ConsumerPartitionPosition::lag()` returns an exact checked offset difference, zero for an empty partition, and `None` for missing or incoherent checkpoints.
- `ConsumerPositionSnapshot::{is_complete,total_lag,max_lag}` expose aggregate lag only when every partition is coherent.
- `pub fn health_check(...) -> HealthCheckResult`

## Broker topic policy
- Topology setup applies message expiry and maximum topic size to existing/new topics rather than treating the configuration as observability-only.
- Replication factor, message durability, and consumer-offset durability are set at topic creation and verified against broker metadata.
- Persisted message and consumer-offset durability are the defaults. Existing topics with incompatible create-only replication/durability settings fail startup closed and require an explicit broker-topic migration.
- Zero retention age means never expire; zero maximum size means unlimited. Domain/system/DLQ defaults are 30/7/365 days; the domain topic defaults to a 10 GiB cap; module-build has no age/size cap.
- Observed topic incarnation includes the effective broker policy, so policy drift invalidates the admitted route.

## Events
- Publishes root `EventEnvelope` and sealed `ContractEventEnvelope` values into Iggy stream/topics.
- Preserves the configured JSON or MessagePack serialization profile for both envelope types.
- JSON timestamps use RFC 3339; MessagePack timestamps use UTC microseconds while decoding to the same envelope field.
- Root consumers use `PersistentConsumerGroup`; bounded-family consumers use `PersistentContractConsumerGroup`.
- Root poison-aware consumers use `PersistentConsumerGroup::receive_delivery()`; a valid sealed family is refused and must use the contract cursor.
- A successfully decoded `ConsumedContractEvent` retains exact original broker bytes alongside the canonical envelope and connector metadata.
- A deserialization or registered-schema failure returned by `receive_delivery()` retains exact bytes, stream/topic/partition/offset, and the opaque acknowledgement token. Only a schema-validation failure whose envelope decoded carries candidate tenant/UUID/type/canonical payload facts; they are not trusted until all fields match the canonical Outbox source row.
- The compatibility `receive()` paths map typed decode failures to bounded validation errors and leave the offset uncommitted. Poison-aware callers must use the corresponding `receive_delivery()` method from the first read.
- Supports DLQ movement and entry-based retry without silently interpreting family events as `DomainEvent`.
- Replay remains unavailable until bounded broker reads, republish, durable progress, and real-broker evidence exist.

## Raw contract decode-failure boundary
- Decode failure kinds are limited to `Deserialize` and `SchemaValidation`, with stable codes `iggy.contract.decode_invalid` and `iggy.contract.schema_invalid`.
- Connector metadata is validated before deserialization; a stream/topic mismatch remains a transport failure rather than poison policy.
- A decode failure requires an exact source offset. Missing position is not converted into a synthetic terminal result.
- The connector delivery UUIDv8 uses length-framed SHA-256 over the established raw-delivery domain, stream, topic, partition, offset, and exact payload. Root and contract readers derive the same identity for the same physical delivery.
- Error kind, retry count, time, process identity, credentials, acknowledgement token, connector message id, and random values are excluded from that identity.
- `to_dlq_entry()` uses the connector delivery UUID in the transport-required event-shaped field and as the explicit broker message ID. It does not claim that the UUID is a decoded domain event ID.
- Pure deserialization failures still have no trusted tenant/event facts and cannot release an Outbox retention hold. Schema-validation failures may carry candidate envelope facts only because deserialization succeeded; owners must compare tenant, UUID, type, and canonical payload against the durable source row before acknowledging.
- The new contract does not itself wire Social Graph or another worker to automatic raw-byte DLQ publication.
- Acknowledge a decode failure before a connector-level terminal result exists.

## Deterministic DLQ publication
- A `DlqEntry` may carry a non-nil stable broker message UUID while retaining the original event ID, payload, source metadata, error code, and retry count separately.
- `IggyTransport::move_to_dlq` uses the established connector path for entries without a broker ID.
- For an identified entry, `IggyTransport` lazily opens one dedicated SDK publisher connection to the same configured endpoint and publishes to the existing `dlq` topology with `IggyMessage::builder().id(uuid.as_u128())`.
- The publisher uses the same reviewed TCP addresses, credentials, TLS options, one-based partition routing, topic partition count, and replication factor as the primary transport configuration.
- Publication failure drops the dedicated client; the owner worker keeps the source delivery unacknowledged and its bounded retry reconnects.
- Shutdown drops the dedicated publisher before stopping the primary connector/process.
- A deterministic header ID enables Iggy's optional per-partition duplicate suppression only when the deployment enables it and its bounded cache/expiry still covers the retry window.
- The durable owner receipt remains authoritative. This crate does not claim broker exactly-once from a message ID, an optional cache, or a successful SDK return alone.

## Consumer-position observation
- Position observation is read-only and feature-gated with the real Iggy SDK.
- Bundled mode connects to the already-running loopback endpoint; it never starts or stops another broker process.
- External mode uses the same reviewed TCP addresses, credentials, and TLS connection-string options as transport configuration.
- The observer reads `TopicDetails.partitions` and the consumer-group offset for each partition.
- High-watermark is the maximum of the topic partition offset and the offset API observation from the same snapshot pass.
- A non-empty partition without a committed group offset makes the complete snapshot unavailable rather than assuming offset zero.
- Aggregate total/max lag uses checked arithmetic and is never inferred from event timestamps, processing duration, or one global offset.

## Dependencies on Other RusToK Crates
- `rustok-core`
- `rustok-events`
- `rustok-iggy-connector`
- optional upstream `iggy` SDK for deterministic DLQ headers, the read-only position observer, and real transport features

## Common AI Mistakes
- Skips the tenant partition key and breaks processing order.
- Uses a different serializer profile between producer and consumer.
- Publishes a contract envelope through the root-only producer path.
- Consumes a bounded-family event through `PersistentConsumerGroup` instead of the explicit contract cursor.
- Re-serializes a decoded contract envelope for DLQ instead of preserving exact received bytes.
- Drops undecodable raw bytes before returning source coordinates to owner code.
- Invents tenant or domain event identity from untrusted malformed bytes.
- Acknowledges an event or decode failure with metadata from another stream/topic/partition cursor.
- Acknowledges a decode failure before a connector-level terminal result exists.
- Lets transport choose poison policy before the owner defines its durable-result boundary.
- Treats a deterministic Iggy message ID as durable exactly-once or assumes server deduplication is enabled/unbounded.
- Generates a random DLQ message ID on each retry or includes retry count/time/error kind in the ID.
- Starts another bundled broker instead of opening a client connection to the shared endpoint.
- Calls event age, processing duration, a delivered offset, or a single partition observation consumer lag.
- Treats an incomplete position snapshot as zero lag.

## Minimum Contract Set

### Input DTOs/Commands
- `IggyTransport::publish` accepts established root envelopes.
- `IggyTransport::publish_contract` accepts sealed typed-family envelopes.
- `open_persistent_consumer_group` and `open_persistent_contract_consumer_group` are explicit and non-interchangeable profiles.
- `receive_delivery` returns typed exact-byte contract delivery outcomes without acknowledgement.
- `DlqEntry` accepts exact original payload and connector metadata; an owner may additionally attach a stable broker message UUID; DLQ publication does not acknowledge the source cursor.
- Position observation requires non-empty group/topic names and a valid reviewed TCP endpoint configuration.

### Domain Invariants
- Event ID, tenant partition key, event type, topic, and configured serialization format are preserved after successful decoding.
- Contract envelopes validate against the canonical schema registry before publish and after consume.
- Receive and acknowledge operate on the same persistent connector cursor.
- Connector metadata must match stream, topic, and partition before acknowledgement.
- Exact raw payload retention applies to successful contract-envelope decoding and typed decode/schema failures.
- Decode failures do not create trusted tenant or domain event identity.
- Owner code acknowledges only after a terminal durable result or recognized idempotent redelivery.
- An attached DLQ broker ID is non-random and stable for the owner/connector identity; it never replaces a durable receipt.
- Position snapshots are partition-qualified and aggregate lag is valid only when all partitions are complete and coherent.

### Events / Outbox Side Effects
- Root and typed-family events route to the same domain/system topology rules unless a dedicated family requires another topic.
- Outbox relay calls the matching root or contract transport method.
- DLQ publication and source acknowledgement remain separate result-first operations.
- Identified DLQ publication may open one lazy SDK connection to the same endpoint; it does not create or supervise another broker process.
- Position observation has no publish, consume, offset-store, delete, or acknowledgement side effect.

### Errors / Failure Codes
- Connector, serialization, schema validation, metadata mismatch, acknowledgement, deterministic-DLQ configuration/connection/publication, and position failures remain distinguishable.
- Typed raw decode failures expose only bounded `iggy.contract.decode_invalid` or `iggy.contract.schema_invalid` classifications.
- Deterministic DLQ publication exposes bounded `iggy.dlq_publisher.*` stable codes internally for operational logs.
- Position observer exposes bounded stable codes for invalid configuration, connection unavailable, topic unavailable, and snapshot failure.
- Failed consume/publish/position operations never acknowledge broker offsets implicitly.
- `Bundled` manages the module-installed native `iggy-server`; extra publisher/observer clients only connect to that existing process.

## Root raw decode-failure boundary

- Root decode failures are limited to `Deserialize` and `SchemaValidation`,
  with stable codes `iggy.root.decode_invalid` and `iggy.root.schema_invalid`.
- The source stream/topic is validated before decoding; mismatched cursor
  metadata remains a transport failure, not a DLQ decision.
- A decode failure requires the exact source offset and retains the opaque
  acknowledgement token and exact raw payload.
- The UUIDv8 is length-framed SHA-256 over a versioned root-specific domain,
  stream, topic, partition, offset and exact payload. It is not a domain event
  identity.
- `to_dlq_entry()` preserves the raw bytes and attaches that stable UUID as
  the broker message ID. The owner chooses and persists the terminal result
  before calling `acknowledge_decode_failure`.
- A valid sealed contract is never classified as root poison; use the explicit
  contract cursor for bounded families and mixed topics.

- `IggyDrainObserver::verify_pristine_group` applies strict paused group
  drain plus the empty-topic/absent-offset policy for a fresh successor.
  It refuses even offset zero on a nonempty partition, never joins a group
  or initializes offsets, and returns the observed identities and boundary.

- `IggyDrainObserver::verify_offline_topic_groups` enumerates every existing
  group, requires the declared group inventory, verifies strict paused drain
  (or pristine target), and checks inventory and route identity again.
- `PostgresJournalTransport::observe_offline_journal_groups` covers every
  canonical journal event topic and the mandatory host group, plus declared
  owner groups. `verify_offline_route_rebind_readiness_on` checks the stopped
  WAL boundary and host completion coverage under SQL write exclusion. These
  are read-only preflight components, not checkpoint rebinding authority.


- `retire_released_successor_on` is the trusted Events composition primitive
  for generation 2 retirement. It rechecks the exact host settlement under
  journal write-exclusion fences and appends the immutable retirement receipt
  in the caller transaction. The Events owner must already hold global owner,
  neutral receipt, profile and Outbox admission fences and persist Outbox in
  that transaction; standalone host diagnostics are not operator authority.

- `compact_retired_completions_on` transfers a bounded batch of exact host completion
  facts into their existing publication records only after generation 2 retirement.
  The read-only `iggy_host_completion_evidence` projection preserves the original
  full completion shape. Events must hold its profile fence and require persisted
  Outbox; publication UUIDs, hashes, replay floor and all other owner/neutral
  receipts remain permanent. Runtime verification is pending.

- Journal publication rejects UUIDs reserved by optional historical Outbox identity
  storage, including after source-row pruning; it does not require an Outbox runtime.
  Checkpoint finality freezes the retired checkpoint and rejects identity or WAL
  regression. Startup and per-publication scope checks fail closed on filtered
  retirement evidence. PostgreSQL/runtime verification is pending.

- `fence_consumer_operation_on` holds the journal maintenance relation fence
  for one admitted consumer-side broker operation. It requires READ COMMITTED,
  the current route and pinned generation, and an unretired journal; a closed
  writer drain remains consumable. The caller retains the transaction through
  the actual ACK or DLQ send, not through idle polling.
