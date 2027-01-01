# rustok-iggy-connector / CRATE_API

## Platform Capability Bindings
- Implements `RusToKModule` via `IggyConnectorModule`.
- Implements low-level connection lifecycle management for bundled and external Iggy servers.

The `ExternalConnectorConfig::validate_connection_settings` method validates
SDK connection-string preconditions without network I/O or returning a
credential-bearing string. The actual connection-string builder uses the same
method.

## Domain Collaborations
- Collaborates with `rustok-iggy` as the low-level connection and socket streaming layer.
- Collaborates with `rustok-iggy-connector-admin` for administrative mode selection.

## Public Modules
- API is declared in `lib.rs`.
- Feature `migrations` exposes connector migrations, the neutral consumer-poison receipt store, and read-only aggregate inspection through `rustok_iggy_connector::migrations`.

## Primary Public Types and Signatures
- `pub enum ConnectorMode { Bundled, External }`
- `pub struct BundledConnectorConfig`, `ExternalConnectorConfig`, `ConnectorConfig`
- `pub enum TopicDurability { Replicated, Persisted }` selects the broker message/consumer-offset durability mode.
- `pub struct TopicTopologyOptions` carries per-topic message expiry, maximum topic size, message durability, and consumer-offset durability.
- `connect_broker` starts or connects to the configured broker and returns an `IggyConnector`.
- `BrokerSession` connects to an existing broker. With the `iggy` feature it supplies read-only group positions, manual-commit explicit-offset polling and direct publication to an existing partition.
- `pub trait IggyConnector`
- `rustok_iggy_connector_ports::IggyConnectorControl`
- `pub struct IggyConnectorConfigurationSnapshot`, `IggyConnectorSettingsInput`
- `pub trait MessageSubscriber`, `pub trait ConsumerCursor`
- `IggyConnector::committed_group_offsets` observes stored group offsets on the admitted broker connection and rejects topic-incarnation changes during the read.
- `IggyConnector::capture_group_boundary` captures the existing paused group's partition tails as a `ConsumerGroupBoundary`. `initialize_group_boundary` uses a temporary exclusive membership and commits broker-issued checkpoints at those exact positions.
- `ExternalConnector::admit_existing_topology` reads and admits only existing
  topics with matching policy and incarnation, without creating or updating
  broker resources. It is used by the offline observer.
- `IggyConnector::verify_paused_group_drain` is a separate read-only check
  requiring zero group members, complete retained history, exact committed
  offsets (including absent offsets on empty partitions), and stable topic,
  partition and group observations. It neither joins nor seeds the group.
- `IggyConnector::verify_initialized_group_boundary` checks a running group's saved identity and verifies that each initial position is covered by its stored offset.
- `pub struct SubscriberMessage`, `SubscriberMessageMetadata`
- `pub enum ConnectorError`
- `migrations::ConsumerPoisonIdentity`
- `migrations::ConsumerPoisonReceiptStore`
- `migrations::ConsumerPoisonReceiptState { Reserved, Publishing, Published, Acknowledged }`
- `migrations::ConsumerPoisonPublishClaim`
- `migrations::ConsumerPoisonReceiptInspector`
- `migrations::ConsumerPoisonReceiptSummary`
- Implementations: `ExternalConnector`, `BundledConnector` and subscriber structs.

## Topic topology policy
- `ConnectorConfig.topic_options` maps exact topic names to their desired retention and durability policy.
- Missing topic entries default to no expiry, unlimited size, and persisted message/consumer-offset durability.
- Topology setup provisions the stream and topics explicitly, applies mutable expiry/size settings, and verifies partition count, replication factor, message durability, and consumer-offset durability.
- Replication factor and durability are create-only; incompatible existing topics fail closed and require a deliberate migration.
- The observed topic incarnation includes the effective policy fingerprint; changes invalidate the admitted route.

## Events
- Publishes/consumes Iggy binary messages within the connector; it does not interpret domain authorization.
- The neutral poison receipt stores exact undecodable bytes and immutable broker coordinates only after a higher transport layer supplies the deterministic connector delivery UUID.
- Aggregate inspection is scoped to one validated consumer-group identifier and returns counts only.

## Dependencies on Other RusToK Crates
- No direct dependencies on other `rustok-*`.
- Feature `migrations` uses SeaORM storage primitives for connector control-plane persistence.

## Common AI Mistakes
- Confuses `Bundled` and `External` configs during initialization.
- Considers the connector as a full EventBus rather than a connection/IO layer.
- Adds tenant or domain event identity to a receipt for bytes that have not decoded successfully.
- Rejects an empty payload even though zero bytes are a valid exact broker delivery that can fail decoding.
- Treats error classification or observed retry count as part of immutable poison identity.
- Publishes a DLQ entry or acknowledges an offset from `ConsumerPoisonReceiptStore`; the store owns durable result states only.
- Uses `ConsumerPoisonReceiptInspector` to reclaim, delete, acknowledge, or choose alert policy; it is read-only aggregate storage inspection.
- Exposes delivery IDs, source coordinates, payloads, error classifications, publisher identities, or timestamps through operational summaries.
- Treats `published` as proof of source acknowledgement or as broker exactly-once.

## Minimum Contract Set

### Input DTOs/Commands
- Connector DTO changes remain breaking changes and require synchronized transport adapters.
- `ConsumerPoisonReceiptStore::has_receipts_for_group_on` is a transaction-local
  existence check for physical receipt history. It does not infer route identity,
  authorize adoption, or mutate receipts.
- `lock_receipts_for_offline_reconciliation_on` acquires a PostgreSQL
  transaction-scoped non-waiting table lock that excludes neutral receipt
  writes during offline owner reconciliation. It is not runtime admission or
  broker quiescence proof; callers must arrange the maintenance window.
- `has_unacknowledged_receipts_for_group_on` checks for any non-acknowledged
  neutral result, including published but unsettled bookkeeping, under the
  offline caller's receipt write exclusion. It is not broker drain proof.
- `ConsumerPoisonIdentity` requires a non-nil deterministic delivery UUID, bounded consumer group/stream/topic, positive partition, representable offset, and exact payload bytes; an empty payload is valid. Its fields are private after construction and exposed read-only.
- `reserve_and_claim` requires one stable bounded error code, positive observed delivery-attempt count, non-nil publisher identity, and a whole-second lease between 1 and 86400 seconds.
- `ConsumerPoisonReceiptInspector::summarize` requires the same bounded, trimmed, control-character-free consumer-group identity used by durable receipts.

### Domain Invariants
- `Bundled` accepts exactly one loopback TCP address matching its configured TCP port and launches the configured executable directly, without a shell.
- `Bundled` is unavailable on Windows because upstream `iggy-server` does not support that operating system; Windows deployments use `External`.
- Persistent consumer groups require TCP. `External` supports SDK TLS options; `Bundled` keeps broker/client loopback-only and rejects TLS bootstrap.
- Initial TCP connection attempts follow configured address order with a three-second limit per address. The admitted client keeps its SDK reconnect policy.
- A persistent cursor commits the SDK checkpoint associated with the exact token issued for its outstanding delivery. Redelivery at the same partition and offset issues a fresh token. Durable owner receipts continue to use the stable broker position and event identity. Persistent cursor initialization checks the admitted topic before and after SDK initialization; each delivered message and ACK requires a fresh matching topic observation. A failed cursor observation invalidates the cursor until closed/reopened. This does not establish group incarnation, a broker-issued fence, or a non-replayable offset.
- Persisted external credentials are resolver/key references; plaintext passwords are resolved only inside server runtime.
- Poison receipt source coordinates are unique. Reuse with another deterministic delivery UUID or exact payload fails closed as an identity conflict. The UUID itself is also globally bound to one set of source coordinates and bytes.
- Stable error code and delivery-attempt count are first-observed diagnostics retained on initial reservation. Later decoder classification or retry-count changes do not redefine the connector delivery identity.
- Receipt transitions are `reserved -> publishing -> published -> acknowledged`; expired publication leases may be reclaimed.
- The receipt stores no tenant, decoded event, actor, claims, locale, credential, acknowledgement token, or authorization fact.
- `ConsumerPoisonReceiptSummary` exposes only total, reserved, publishing, expired-publishing, published, and acknowledged counts. Expired publishing is a subset of publishing.
- Inspection fails closed when known-state counts do not equal total or an expired-publishing count exceeds publishing.

### Events / Outbox Side Effects
- Domain modules publish through Events. The connector manages the bundled or external broker connection.
- The poison receipt store performs no publish, subscribe, DLQ routing, offset commit, or acknowledgement operation.
- Aggregate inspection performs one read-only query and has no claim, release, publish, acknowledge, repair, retention, or deletion side effect.
- A consumer may acknowledge only after it has persisted or recognized a terminal result and completed any required external publication.

### Errors / Failure Codes
- Receipt and inspection errors expose bounded codes under `iggy.connector.poison_*` for invalid identity, identity conflict, invalid stored state, lost claim, and storage failure.
- Only lost-claim and storage outcomes are classified retryable.
- Infrastructure details must not leak into domain-facing owner errors.

- `ConsumerPoisonReceiptStore::verify_global_rebind_receipts_on` is a
  conservative first-route global drain component under offline receipt
  write exclusion. All neutral decisions must be acknowledged and covered
  by observed old group/stream/topic/partition tails. Unknown history or
  reuse of any group with physical neutral history on the target fails
  closed. It neither deletes receipts nor grants route activation.

The defining `rustok-iggy-connector-ports` package publishes control DTOs,
`IggyConnectorSettingsPort` and singleton read/write projections. The native
`settings_store::NativeIggyConnectorSettings` owns the actual settings table,
serialized update/readback, external config validation and probe cleanup.
The opaque config adapter in `rustok-iggy` only performs the canonical
configuration conversion; the host selects the actual owner.

### Selected neutral receipt runtime

`rustok_iggy_connector_ports::ConsumerPoisonReceiptPort` defines the portable
lookup, reserve/claim, published and acknowledged operations. The selected
native `ConsumerPoisonReceiptStore` implements this authority and returns a
validated `ConsumerPoisonClaimProjection` bound to the exact identity,
persisted first diagnostic, publication ID and publisher attempt. The claim
projection is verified in the same native transaction before commit; no
consumer may infer a fresh claim from expiration. `ConsumerPoisonLookupProjection`
also binds an absent result to the exact requested identity.

The defining portable inspection API is `ConsumerPoisonInspectionPort`
and immutable `ConsumerPoisonReceiptSummary`, which validates the exact
consumer group even for zero counts. Only the native inspector owns the
aggregate query. `ConsumerPoisonClaimGuard<Transaction>` is a portable
owner decision participant checked after the existing physical source lock
and before neutral reservation; the exact admitted source identity must
match. Its implementation borrows the existing transaction.

`NeutralReceiptReconciliationPort<Transaction>` and
`ConsumerPoisonSourceFencePort<Transaction>` define the selected borrowed
global reconciliation and reverse choice checks; `NativeConsumerPoisonTransaction`
owns actual SQL lock/visibility/terminal and physical-source evidence.
The proofs are scoped to the request and the caller's transaction, not
durable receipt or broker authority.

The defining `NeutralGroupReceiptPort<Transaction>` and
`NeutralGroupReceiptBinding` select per-group history/pending, write exclusion
and boundary checks. Native `NativeConsumerPoisonTransaction` implements
the sole SQL authority. Both false and true query results bind exact request;
a group check cannot claim, publish, acknowledge or repair a receipt.
