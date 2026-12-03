---
id: doc://docs/references/iggy/README.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---

# Iggy Reference Package (RusToK)

Last updated: **2026-12-02**.

> This package captures the working Iggy integration layer in RusToK (`rustok-iggy`, `rustok-iggy-connector`, `rustok-outbox`) and protects against incorrect migrations from Kafka/NATS.

In the modular host, Iggy is selected by the global `outbox_iggy` event-delivery profile. The
single-node `outbox` profile does not start, require, or fall back to
Iggy. Operators select the profile in the global admin control plane; Iggy
endpoints and credentials remain deployment configuration.
For a separate owner database, the [standalone relay](../../../crates/modules/rustok-outbox/README.md#standalone-relay)
connects directly to the same external Iggy deployment as its consumers.

## Versions

| Component | Version |
|-----------|--------|
| Rust SDK (`iggy` crate) | `0.12.0` |
| Iggy Server (Docker and bundled runtime) | `0.10.0` |

## 1) Minimal working example: bring up transport

```rust
use rustok_iggy::{IggyConfig, IggyTransport};

let config = IggyConfig::default();
let transport = IggyTransport::new(config).await?;

if transport.is_connected() {
    // transport ready for EventTransport::publish
}

transport.shutdown().await?;
```

## 2) Minimal working example: write + event through transaction

```rust
let txn = db.begin().await?;

// ... write to domain tables

transactional_bus
    .publish_in_tx(&txn, tenant_id, Some(actor_id), event)
    .await?;

txn.commit().await?;
```

This is the canonical RusToK path for write-flow with events.

## 3) Current high-level API (iggy SDK 0.12.0)

SDK 0.12.0 uses the high-level Producer/Consumer API based on the builder pattern.
Low-level methods (`send_messages`, `get_stream`, `create_topic`) are available, but for
production code the high-level approach is preferred.

```rust
use iggy::prelude::{IggyClient, IggyDuration, Message, Partitioning};
use std::str::FromStr;

// Create client
let client = IggyClient::from_connection_string("iggy://iggy:iggy@localhost:8090")?;
client.connect().await?;

// Create producer for stream/topic
let mut producer = client
    .producer("rustok", "domain")?
    .partitioning(Partitioning::balanced())
    .batch_size(100)
    .send_interval(IggyDuration::from_str("5ms")?)
    .build();

producer.init().await?;

// Send messages
let messages = vec![Message::from_str("payload")?];
producer.send(messages).await?;
```

## 4) Current API signatures (in repository)

### `rustok-iggy`
- `pub async fn new(config: IggyConfig) -> Result<Self>`
- `pub async fn shutdown(&self) -> Result<()>`
- `pub async fn open_persistent_consumer_group(&self, group_name: &str, topic: &str) -> Result<PersistentConsumerGroup>`
- `pub async fn open_persistent_contract_consumer_group(&self, group_name: &str, topic: &str) -> Result<PersistentContractConsumerGroup>`
- `pub fn config(&self) -> &IggyConfig`
- `pub fn is_connected(&self) -> bool`

There is intentionally no replay API yet. The previous API could report
success without reading or republishing broker records; a replacement requires
bounded broker reads, durable progress, idempotency, and real-broker evidence.

`IggyConfig.serialization` accepts `json` (default) or `messagepack`.
MessagePack is implemented with `rmp-serde`; `postcard` is not a supported
value because it cannot decode the internally tagged published event enums.
JSON timestamps are RFC 3339 strings and MessagePack timestamps are UTC
microseconds; both decode into the same validated envelope contract.

### `rustok-iggy-connector`
- `pub async fn connect(&self, config: &ConnectorConfig) -> Result<(), ConnectorError>`
- `pub async fn publish(&self, request: PublishRequest) -> Result<(), ConnectorError>`
- `pub async fn subscribe(&self, stream: &str, topic: &str, partition: u32) -> Result<Box<dyn MessageSubscriber>, ConnectorError>`
- `pub async fn shutdown(&self) -> Result<(), ConnectorError>`
- `pub async fn recv(&mut self) -> Result<Option<Vec<u8>>, ConnectorError>`

### `rustok-outbox`
- `pub async fn publish_in_tx<C>(&self, txn: &C, tenant_id: Uuid, actor_id: Option<Uuid>, event: DomainEvent) -> Result<()> where C: ConnectionTrait`

## 5) What not to do (typical incorrect patterns from Kafka/NATS)

1. **Do not acknowledge a broker delivery through a different cursor or direct SDK call.**
   - Anti-pattern: receiving through a partition subscriber and opening another subscriber to commit an offset.
   - Correct: retain `PersistentConsumerGroup` for the complete receive/process/acknowledge cycle.

2. **Do not use fire-and-forget publish for write-flow requiring consistency.**
   - Anti-pattern: `publish(...)` before/instead of the transactional path.
   - Correct: `publish_in_tx(...)` for write + event.

3. **Do not migrate the NATS subject model as-is onto Iggy stream/topic/partition.**
   - Anti-pattern: designing routing only by string `subject` without considering `stream/topic/partition_key`.

4. **Do not invent configuration fields and connector modes.**
   - In the current code, modes are only `Bundled | External`, and config goes through `IggyConfig -> ConnectorConfig`.
   - `Bundled` starts the module-installed native `iggy-server` process,
     keeps its TCP listener on loopback, and uses the normal Iggy SDK. It is a
     durable single-node deployment option, not an in-memory test double.
   - `External` connects to independently managed Iggy over TCP and supports SDK
     TLS options. Persistent consumer groups do not support HTTP in RusToK.

5. **Do not use low-level SDK methods where a high-level Producer API exists.**
   - Anti-pattern: calling `client.send_messages(...)` directly in business code.
   - Correct: use `client.producer(...).build()` → `producer.send(...)`.

## 6) Bundled native deployment (without Docker)

The connector does not download or compile Iggy at runtime. Provision a pinned
`iggy-server` binary through the module installer or host image on a platform
supported by upstream Iggy, then configure the deployment-owned bundled path:

```yaml
iggy:
  mode: bundled
  bundled:
    executable: "<instance-root>/bin/iggy-server"
    data_dir: "<instance-root>/data/iggy-v010"
    tcp_port: 8090
    http_port: 0
    startup_timeout_ms: 30000
    shutdown_timeout_ms: 10000
  external:
    addresses: ["127.0.0.1:8090"]
    protocol: tcp
    username: ${IGGY_ROOT_USERNAME}
    password: ${IGGY_ROOT_PASSWORD}
```

Replace `<instance-root>` with the operator-selected installation directory;
these are instance-relative placement paths, not required Linux locations.

`Bundled` creates and retains the configured data directory. It only accepts one
loopback TCP address matching `bundled.tcp_port`. Root credentials must be set
before first initialization of that directory; rotate them through Iggy
administration rather than changing the process environment afterwards. Use a
supervisor and durable Iggy configuration appropriate for the deployment's
crash-recovery requirements.

Upstream `iggy-server` does not support Windows. On Windows, the connector
rejects `bundled` mode before spawning a process; use `external` mode with Iggy on
a supported Linux host instead.

## 7) Docker Compose

The `iggy` service in `docker-compose.yml` is enabled by the `iggy` profile.
Enable that profile with `docker compose --profile iggy up` for `outbox_iggy`.
The default Compose services support the single-node `outbox` profile.

```yaml
iggy:
  profiles: [iggy]
  image: apache/iggy:0.10.0
  security_opt:
    - seccomp:unconfined
  ports:
    - "8090:8090"
  environment:
    - IGGY_ROOT_USERNAME=iggy
    - IGGY_ROOT_PASSWORD=iggy
    - IGGY_TCP_ENABLED=true
    - IGGY_TCP_ADDRESS=0.0.0.0:8090
    - IGGY_PATH=/app/local_data
    - IGGY_NODE_ADVERTISED_ADDRESS=127.0.0.1
    - IGGY_SHARDING_CPU_ALLOCATION=all
  volumes:
    - iggy_v010_data:/app/local_data
```

Compose uses a fresh `iggy_v010_data` volume. The bundled connector defaults to
`./data/iggy-v010`. Keep the 0.9 volume or directory available for export with
a matching 0.9 server when it contains retained messages. Apache Iggy 0.10
uses a new on-disk format and a new wire protocol. See the
[0.9 to 0.10 upgrade guide](https://iggy.apache.org/docs/server/upgrading/).
When reusing an Outbox database, reconcile its existing route bindings before
delivery to the new volume. See the
[Outbox broker topology contract](../../../crates/modules/rustok-outbox/docs/README.md#observed-broker-topic-incarnation-source-only).

The connector translates between zero-based Iggy SDK IDs and the one-based
partition numbers recorded in RusToK receipts, offsets and operator tooling.

## 8) Standalone relay configuration

Mount the Iggy JSON config where the relay process can read it. Use the same
stream and partition configuration as the receiver. Supply the broker account
credentials through the mounted file.

```json
{
  "mode": "external",
  "serialization": "json",
  "external": {
    "addresses": ["127.0.0.1:8090"],
    "protocol": "tcp",
    "username": "relay-account",
    "password": "<broker password>"
  },
  "topology": {
    "stream_name": "rustok",
    "domain_partitions": 8,
    "replication_factor": 1,
    "durability": "persisted",
    "consumer_offset_durability": "persisted"
  },
  "retention": {
    "domain_max_age_days": 30,
    "domain_max_size_gb": 10,
    "system_max_age_days": 7,
    "dlq_max_age_days": 365
  }
}
```

Iggy topic settings are applied during topology setup. The defaults use
persisted message and consumer-offset durability, replication factor 1,
30-day domain retention with a 10 GiB domain topic cap, 7-day system
retention, and 365-day DLQ retention. Set an age or size to zero for no
expiry or unlimited size. Existing topic replication factor and durability
are create-only; a mismatch fails startup and requires a deliberate topic
migration. Retention/size changes are applied to existing topics and can make
old segments eligible for deletion.

## 9) Synchronization with code (procedure)

- When changes are made to `crates/modules/rustok-iggy/**`, `crates/modules/rustok-iggy-connector/**`, `crates/modules/rustok-outbox/**`:
  1) update examples and signatures in this reference;
  2) update the date in the header;
  3) verify that the anti-patterns are still relevant.
- When updating the version of the `iggy` SDK or Docker server image — update the version table in the "Versions" section.
