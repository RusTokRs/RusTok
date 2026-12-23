//! # rustok-iggy-connector
//!
//! Connector layer for Iggy transports.
//!
//! This module provides two connector implementations:
//! - `ExternalConnector`: connects to an external Iggy server via TCP
//! - `BundledConnector`: manages the bundled Iggy server process
//!
//! The connector handles connection lifecycle, message publishing, and graceful shutdown.
//!
//! # Usage
//!
//! ```rust,no_run
//! use rustok_iggy_connector::{ConnectorConfig, ConnectorMode, IggyConnector, ExternalConnector};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let connector = ExternalConnector::new();
//!
//!     let config = ConnectorConfig::default();
//!     connector.connect(&config).await?;
//!
//!     // Publish messages...
//!
//!     connector.shutdown().await?;
//!     Ok(())
//! }
//! ```

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[cfg(all(feature = "iggy", not(target_os = "windows")))]
use std::path::Path;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
#[cfg(all(feature = "iggy", not(target_os = "windows")))]
use tokio::{net::TcpStream, process::Command, time::sleep};
use tokio::{
    process::Child,
    sync::{Mutex, RwLock},
    time::timeout,
};

mod control;
mod cutover;
#[cfg(feature = "iggy")]
mod session;
#[cfg(feature = "iggy")]
pub use session::{BrokerMessage, BrokerPartitionPosition, BrokerSession, BrokerTopicReader};
pub mod module;
pub use module::IggyConnectorModule;
#[cfg(feature = "migrations")]
pub mod migrations;
#[cfg(feature = "migrations")]
pub mod settings_store;

pub use control::{
    IggyConnectorConfigurationSnapshot, IggyConnectorControl, IggyConnectorControlError,
    IggyConnectorSettingsInput, IggyConnectorUpdateOutcome, SharedIggyConnectorControl,
};
pub use cutover::ConsumerGroupBoundary;

/// Stable broker message identity for a new neutral poison publication.
/// The physical delivery ID remains unchanged; independent groups must not
/// share the broker's duplicate-suppression identity.
pub fn consumer_poison_publication_id(delivery_id: uuid::Uuid, consumer_group: &str) -> uuid::Uuid {
    let name = format!("rustok.iggy.consumer_poison.dlq:{consumer_group}");
    uuid::Uuid::new_v5(&delivery_id, name.as_bytes())
}

/// Whether this build can supervise the bundled Iggy artifact.
pub const fn bundled_runtime_supported() -> bool {
    cfg!(all(feature = "iggy", not(target_os = "windows")))
}

#[cfg(feature = "iggy")]
use futures_util::StreamExt;
#[cfg(feature = "iggy")]
use iggy::prelude::{
    Checkpoint, Client, CommitPolicy, Consumer, ConsumerGroupClient, ConsumerKind, Durability,
    Identifier, IggyClient, IggyConsumer, IggyError, IggyExpiry, MaxTopicSize, PollOptions,
    StreamClient, StreamCreateOptions, TopicClient, TopicCreateOptions, TopicUpdateOptions,
};

/// Connection mode for Iggy connector
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectorMode {
    /// Bundled mode - manages the Iggy server artifact packaged by this module.
    #[default]
    Bundled,
    /// External mode - connects to an externally managed Iggy server.
    External,
}

impl std::fmt::Display for ConnectorMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectorMode::Bundled => write!(f, "bundled"),
            ConnectorMode::External => write!(f, "external"),
        }
    }
}

impl serde::Serialize for ConnectorMode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> serde::Deserialize<'de> for ConnectorMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        match s.to_lowercase().as_str() {
            "bundled" => Ok(ConnectorMode::Bundled),
            "external" => Ok(ConnectorMode::External),
            _ => Err(serde::de::Error::custom(format!("Unknown mode: {}", s))),
        }
    }
}

/// Configuration for the bundled Iggy server managed by this connector.
#[derive(Clone, Serialize, Deserialize)]
pub struct BundledConnectorConfig {
    /// Absolute or PATH-resolved executable for the Iggy server.
    pub executable: String,
    /// Arguments passed directly to the server process without a shell.
    #[serde(default)]
    pub arguments: Vec<String>,
    /// Explicit environment passed to the bundled server process.
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    /// Directory for durable Iggy data (streams, topics, and messages).
    pub data_dir: String,
    /// TCP port where the managed server must become reachable.
    pub tcp_port: u16,
    /// HTTP port for the managed server dashboard (0 disables it).
    pub http_port: u16,
    /// Maximum time to wait for TCP readiness.
    #[serde(default = "default_startup_timeout_ms")]
    pub startup_timeout_ms: u64,
    /// Maximum time to wait for the managed process to terminate.
    #[serde(default = "default_shutdown_timeout_ms")]
    pub shutdown_timeout_ms: u64,
}

impl Default for BundledConnectorConfig {
    fn default() -> Self {
        Self {
            executable: "iggy-server".to_string(),
            arguments: Vec::new(),
            environment: BTreeMap::new(),
            data_dir: "./data/iggy-v010".to_string(),
            tcp_port: 8090,
            http_port: 3000,
            startup_timeout_ms: default_startup_timeout_ms(),
            shutdown_timeout_ms: default_shutdown_timeout_ms(),
        }
    }
}

impl std::fmt::Debug for BundledConnectorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BundledConnectorConfig")
            .field("executable", &self.executable)
            .field("arguments_count", &self.arguments.len())
            .field(
                "environment_keys",
                &self.environment.keys().collect::<Vec<_>>(),
            )
            .field("data_dir", &self.data_dir)
            .field("tcp_port", &self.tcp_port)
            .field("http_port", &self.http_port)
            .field("startup_timeout_ms", &self.startup_timeout_ms)
            .field("shutdown_timeout_ms", &self.shutdown_timeout_ms)
            .finish()
    }
}

const fn default_startup_timeout_ms() -> u64 {
    30_000
}

const fn default_shutdown_timeout_ms() -> u64 {
    10_000
}

/// Configuration for an external Iggy server connection.
#[derive(Clone, Serialize, Deserialize)]
pub struct ExternalConnectorConfig {
    /// Server addresses (ip:port)
    pub addresses: Vec<String>,
    /// Protocol to use (tcp, http)
    pub protocol: String,
    /// Username for authentication
    pub username: String,
    /// Password for authentication
    pub password: String,
    /// TLS enabled
    pub tls_enabled: bool,
    /// Optional TLS server name override.
    #[serde(default)]
    pub tls_domain: Option<String>,
    /// Optional PEM CA certificate path for TLS validation.
    #[serde(default)]
    pub tls_ca_file: Option<String>,
}

impl ExternalConnectorConfig {
    /// Validate the settings used by the SDK connection-string builder without
    /// connecting to a broker or returning a credential-bearing string.
    pub fn validate_connection_settings(&self) -> Result<(), ConnectorError> {
        if self.protocol != "tcp" {
            return Err(ConnectorError::Config(
                "persistent Iggy consumer groups require the tcp protocol".to_string(),
            ));
        }
        if self.addresses.is_empty() {
            return Err(ConnectorError::Config(
                "Iggy external configuration requires at least one address".to_string(),
            ));
        }

        if self.username.is_empty() != self.password.is_empty() {
            return Err(ConnectorError::Config(
                "Iggy username and password must either both be set or both be empty".to_string(),
            ));
        }
        validate_connection_string_component(&self.username, "username", &[':', '@'])?;
        validate_connection_string_component(&self.password, "password", &[':', '@'])?;
        if let Some(domain) = self.tls_domain.as_deref() {
            validate_connection_string_component(domain, "tls_domain", &['?', '&', '='])?;
        }
        if let Some(ca_file) = self.tls_ca_file.as_deref() {
            validate_connection_string_component(ca_file, "tls_ca_file", &['?', '&', '='])?;
        }
        for address in &self.addresses {
            if address.is_empty() {
                return Err(ConnectorError::Config(
                    "Iggy external addresses must not contain an empty value".to_string(),
                ));
            }
            validate_connection_string_component(address, "address", &['@', '?', '#'])?;
        }
        Ok(())
    }
}

impl Default for ExternalConnectorConfig {
    fn default() -> Self {
        Self {
            addresses: vec!["127.0.0.1:8090".to_string()],
            protocol: "tcp".to_string(),
            username: "iggy".to_string(),
            password: "iggy".to_string(),
            tls_enabled: false,
            tls_domain: None,
            tls_ca_file: None,
        }
    }
}

impl std::fmt::Debug for ExternalConnectorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalConnectorConfig")
            .field("addresses_configured", &!self.addresses.is_empty())
            .field("protocol", &self.protocol)
            .field("username_configured", &!self.username.is_empty())
            .field("password_configured", &!self.password.is_empty())
            .field("tls_enabled", &self.tls_enabled)
            .field("tls_domain_configured", &self.tls_domain.is_some())
            .field("tls_ca_file_configured", &self.tls_ca_file.is_some())
            .finish()
    }
}

/// Durability requested for Iggy topic messages and explicit consumer offsets.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TopicDurability {
    /// Quorum commit without an additional stable-storage barrier.
    Replicated,
    /// Quorum commit backed by recoverable stable-storage copies.
    // An Outbox primary checkpoint is only safe when the broker's
    // successful produce acknowledgement has a stable-storage barrier.
    #[default]
    Persisted,
}

/// Effective retention and durability policy for one Iggy topic.
///
/// Missing expiry means never expire; missing size means unlimited. Durability
/// defaults to persisted because Outbox publication and consumer offsets must
/// survive broker restarts before they are treated as confirmed.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopicTopologyOptions {
    #[serde(default)]
    pub message_expiry_micros: Option<u64>,
    #[serde(default)]
    pub max_topic_size_bytes: Option<u64>,
    #[serde(default)]
    pub durability: TopicDurability,
    #[serde(default)]
    pub consumer_offset_durability: TopicDurability,
}

impl TopicTopologyOptions {
    /// Validate that the broker's zero-valued server-default sentinel is not
    /// confused with an explicit no-expiry/unlimited policy.
    pub fn validate(&self) -> Result<(), String> {
        if self.message_expiry_micros == Some(0) {
            return Err("message_expiry_micros must be positive; use None to never expire".into());
        }
        if self.max_topic_size_bytes == Some(0) {
            return Err(
                "max_topic_size_bytes must be positive; use None for unlimited size".into(),
            );
        }
        Ok(())
    }
}

#[cfg(feature = "iggy")]
impl From<TopicDurability> for Durability {
    fn from(value: TopicDurability) -> Self {
        match value {
            TopicDurability::Replicated => Self::Replicated,
            TopicDurability::Persisted => Self::Persisted,
        }
    }
}

/// Main connector configuration combining bundled and external modes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectorConfig {
    /// Connection mode: Bundled or External.
    pub mode: ConnectorMode,
    /// Configuration for bundled managed mode.
    pub bundled: BundledConnectorConfig,
    /// Configuration for external mode.
    pub external: ExternalConnectorConfig,
    /// Stream name for message routing
    pub stream_name: String,
    /// Topic name for message routing
    pub topic_name: String,
    /// Number of partitions
    pub partitions: u32,
    /// Replication factor for newly created topics.
    pub replication_factor: u8,
    /// Per-topic retention and durability policy. Missing entries use the
    /// safe defaults in TopicTopologyOptions.
    #[serde(default)]
    pub topic_options: BTreeMap<String, TopicTopologyOptions>,
}

impl Default for ConnectorConfig {
    fn default() -> Self {
        Self {
            mode: ConnectorMode::Bundled,
            bundled: BundledConnectorConfig::default(),
            external: ExternalConnectorConfig::default(),
            stream_name: "rustok".to_string(),
            topic_name: "domain".to_string(),
            partitions: 8,
            replication_factor: 1,
            topic_options: BTreeMap::new(),
        }
    }
}

/// Connects using the deployment's selected broker mode.
pub async fn connect_broker(
    config: &ConnectorConfig,
) -> Result<Arc<dyn IggyConnector>, ConnectorError> {
    let connector: Arc<dyn IggyConnector> = match config.mode {
        ConnectorMode::External => Arc::new(ExternalConnector::new()),
        ConnectorMode::Bundled => Arc::new(BundledConnector::new()),
    };
    connector.connect(config).await?;
    Ok(connector)
}

/// Request for publishing a message to Iggy
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublishRequest {
    /// Stream identifier
    pub stream: String,
    /// Topic identifier
    pub topic: String,
    /// Partition key for routing
    pub partition_key: String,
    /// Message payload
    pub payload: Vec<u8>,
    /// Stable publication identity. Reuse only for the same logical message.
    /// Canonical event UUIDs become the exact broker header ID; legacy opaque
    /// identities (including deliberate replay keys) are namespaced UUIDv5.
    pub event_id: String,
}

impl PublishRequest {
    /// Creates a new publish request
    pub fn new(
        stream: impl Into<String>,
        topic: impl Into<String>,
        partition_key: impl Into<String>,
        payload: Vec<u8>,
        event_id: impl Into<String>,
    ) -> Self {
        Self {
            stream: stream.into(),
            topic: topic.into(),
            partition_key: partition_key.into(),
            payload,
            event_id: event_id.into(),
        }
    }

    /// Derives the same nonzero broker ID across retries and processes.
    /// The namespace is part of the wire contract and must never be changed.
    pub fn broker_message_id(&self) -> Result<u128, ConnectorError> {
        use uuid::Uuid;
        const LEGACY_PUBLICATION_NAMESPACE: Uuid =
            Uuid::from_u128(0xa6864831_77a3_5d8b_9c41_e6c355ec71f2);
        if self.event_id.trim().is_empty() {
            return Err(ConnectorError::Config(
                "publication identity must not be empty".to_string(),
            ));
        }
        let id = match Uuid::parse_str(&self.event_id) {
            Ok(id) => id,
            Err(_) => Uuid::new_v5(&LEGACY_PUBLICATION_NAMESPACE, self.event_id.as_bytes()),
        };
        if id.is_nil() {
            return Err(ConnectorError::Config(
                "publication identity must not be nil".to_string(),
            ));
        }
        Ok(id.as_u128())
    }

    /// Creates a simple request with default stream/topic
    pub fn simple(
        partition_key: impl Into<String>,
        payload: Vec<u8>,
        event_id: impl Into<String>,
    ) -> Self {
        Self::new("rustok", "domain", partition_key, payload, event_id)
    }
}

/// Trait for Iggy connectors - handles managed bundled and external modes.
#[async_trait]
pub trait IggyConnector: Send + Sync + 'static {
    /// Connect to Iggy server (or start the managed bundled server).
    async fn connect(&self, config: &ConnectorConfig) -> Result<(), ConnectorError>;

    /// Check if connector is connected
    fn is_connected(&self) -> bool;

    /// Publish a message to Iggy
    async fn publish(&self, request: PublishRequest) -> Result<(), ConnectorError>;

    /// Subscribe to messages (for consuming)
    async fn subscribe(
        &self,
        stream: &str,
        topic: &str,
        partition: u32,
    ) -> Result<Box<dyn MessageSubscriber>, ConnectorError>;

    /// Opens a persistent consumer-group cursor. A cursor owns both message
    /// receipt and acknowledgement so an offset can only be committed by the
    /// exact backend consumer that observed it.
    ///
    /// This is intentionally separate from the legacy per-partition subscriber
    /// API. A real broker consumer group must not create one cursor to receive
    /// an event and another cursor to commit its offset.
    async fn open_consumer_group(
        &self,
        stream: &str,
        topic: &str,
        group_name: &str,
    ) -> Result<Box<dyn ConsumerCursor>, ConnectorError> {
        Err(ConnectorError::Config(format!(
            "persistent consumer groups are not supported for {stream}/{topic} ({group_name})"
        )))
    }

    /// Ensures that the stream and all required topics exist before producers
    /// or consumer groups are opened.
    async fn ensure_topology(
        &self,
        stream: &str,
        topics: &[&str],
        partitions: u32,
        replication_factor: u8,
    ) -> Result<(), ConnectorError> {
        let _ = (stream, topics, partitions, replication_factor);
        Err(ConnectorError::Config(
            "broker topology management is not supported by this connector".to_string(),
        ))
    }

    /// Re-observe the admitted topic incarnations. The returned canonical
    /// evidence excludes mutable offsets and message counts.
    async fn verify_topology_identity(&self) -> Result<String, ConnectorError> {
        Err(ConnectorError::Config(
            "broker topology identity is unavailable".into(),
        ))
    }

    /// Reads stored offsets using this connection's admitted topic incarnation.
    /// The keys are one-based connector partition numbers. An absent offset is omitted.
    async fn committed_group_offsets(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<BTreeMap<u32, u64>, ConnectorError> {
        Err(ConnectorError::Config(format!(
            "committed group offsets are unavailable for {stream}/{topic} ({group})"
        )))
    }

    /// Capture the topic boundary for a paused consumer group.
    async fn capture_group_boundary(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<ConsumerGroupBoundary, ConnectorError> {
        Err(ConnectorError::Config(format!(
            "consumer cutover is unavailable for {stream}/{topic} ({group})"
        )))
    }

    /// Observes a drain boundary while consumers may still hold membership.
    async fn observe_drain_group(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<ConsumerGroupBoundary, ConnectorError> {
        Err(ConnectorError::Config(format!(
            "drain observation is unavailable for {stream}/{topic} ({group})"
        )))
    }

    /// Read-only strict drain observation of a group with no live members.
    /// No offset initialization or group creation is permitted.
    async fn verify_paused_group_drain(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<ConsumerGroupBoundary, ConnectorError> {
        Err(ConnectorError::Config(format!(
            "paused drain verification is unavailable for {stream}/{topic} ({group})"
        )))
    }

    /// Lists the durable groups on an admitted topic for a drain observation.
    async fn list_groups(
        &self,
        stream: &str,
        topic: &str,
    ) -> Result<BTreeMap<String, u32>, ConnectorError> {
        Err(ConnectorError::Config(format!(
            "consumer group inventory is unavailable for {stream}/{topic}"
        )))
    }

    /// Initialize a paused group from an already reviewed boundary.
    async fn initialize_group_boundary(
        &self,
        boundary: &ConsumerGroupBoundary,
    ) -> Result<(), ConnectorError> {
        Err(ConnectorError::Config(format!(
            "consumer cutover is unavailable for {}",
            boundary.stream()
        )))
    }

    /// Verifies the saved group identity and the minimum committed positions.
    async fn verify_initialized_group_boundary(
        &self,
        boundary: &ConsumerGroupBoundary,
    ) -> Result<(), ConnectorError> {
        Err(ConnectorError::Config(format!(
            "consumer cutover verification is unavailable for {}",
            boundary.stream()
        )))
    }

    /// Graceful shutdown
    async fn shutdown(&self) -> Result<(), ConnectorError>;
}

/// Persistent external-broker cursor with explicit acknowledgement.
///
/// Callers must acknowledge a returned message before requesting another one.
/// This preserves at-least-once delivery when owner-side processing fails or a
/// worker becomes unavailable before its result is persisted.
#[async_trait]
pub trait ConsumerCursor: Send {
    /// Receives one message without committing its broker offset.
    async fn receive(&mut self) -> Result<Option<SubscriberMessage>, ConnectorError>;

    /// Commits the opaque token from the most recently received message.
    async fn acknowledge(&mut self, ack_token: &str) -> Result<(), ConnectorError>;

    /// Leaves the broker group without committing an outstanding delivery.
    async fn shutdown(&mut self) -> Result<(), ConnectorError>;
}

/// Metadata attached to a consumed connector message.
///
/// This type intentionally models only low-level connector facts that are
/// needed by higher transport layers for offset tracking, retries, DLQ and
/// replay coordination. It does not define retry limits, DLQ routing, replay
/// policy or any other transport-level behavior.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriberMessageMetadata {
    /// Stream the message was read from.
    pub stream: String,
    /// Topic the message was read from.
    pub topic: String,
    /// Partition the message was read from.
    pub partition: u32,
    /// Connector/backend offset when available.
    pub offset: Option<u64>,
    /// Connector/backend message identifier when available.
    pub message_id: Option<String>,
    /// Delivery attempt observed by the connector when available.
    pub delivery_attempt: Option<u32>,
    /// Opaque connector-owned acknowledgement token.
    pub ack_token: Option<String>,
}

impl std::fmt::Debug for SubscriberMessageMetadata {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubscriberMessageMetadata")
            .field("stream", &self.stream)
            .field("topic", &self.topic)
            .field("partition", &self.partition)
            .field("offset", &self.offset)
            .field("message_id", &self.message_id)
            .field("delivery_attempt", &self.delivery_attempt)
            .field("ack_token_configured", &self.ack_token.is_some())
            .finish()
    }
}

impl SubscriberMessageMetadata {
    /// Builds metadata for subscribers that know only stream/topic/partition.
    pub fn new(stream: impl Into<String>, topic: impl Into<String>, partition: u32) -> Self {
        Self {
            stream: stream.into(),
            topic: topic.into(),
            partition,
            offset: None,
            message_id: None,
            delivery_attempt: None,
            ack_token: None,
        }
    }

    /// Adds an offset, preserving builder ergonomics for tests/adapters.
    pub fn with_offset(mut self, offset: u64) -> Self {
        self.offset = Some(offset);
        self
    }

    /// Adds a backend message identifier.
    pub fn with_message_id(mut self, message_id: impl Into<String>) -> Self {
        self.message_id = Some(message_id.into());
        self
    }

    /// Adds the observed delivery attempt.
    pub fn with_delivery_attempt(mut self, delivery_attempt: u32) -> Self {
        self.delivery_attempt = Some(delivery_attempt);
        self
    }

    /// Adds an opaque acknowledgement token.
    pub fn with_ack_token(mut self, ack_token: impl Into<String>) -> Self {
        self.ack_token = Some(ack_token.into());
        self
    }

    /// Builds the canonical simulated acknowledgement token for an offset.
    ///
    /// Real SDK adapters expose their own opaque token format; legacy
    /// subscriber test doubles use this helper so ack/replay tests do not copy
    /// token formatting logic.
    pub fn simulated_ack_token(
        mode: &str,
        stream: &str,
        topic: &str,
        partition: u32,
        offset: u64,
    ) -> String {
        ConnectorAckToken::simulated(mode, stream, topic, partition, offset).encode()
    }

    /// Attaches the canonical simulated acknowledgement token for this metadata.
    pub fn with_simulated_ack_token(mut self, mode: &str, offset: u64) -> Self {
        self.ack_token = Some(Self::simulated_ack_token(
            mode,
            &self.stream,
            &self.topic,
            self.partition,
            offset,
        ));
        self
    }
}

/// Connector-owned acknowledgement token scope.
///
/// Tokens stay opaque to transport users, but connector implementations keep a
/// structured builder/parser internally so simulated and real SDK subscribers
/// validate stream/topic/partition/offset scope before acknowledging.
#[derive(Clone, PartialEq, Eq)]
pub enum ConnectorAckToken {
    /// Canonical no-SDK simulation token used by legacy subscriber test doubles.
    Simulated {
        mode: String,
        stream: String,
        topic: String,
        partition: u32,
        offset: u64,
    },
    /// Canonical real Iggy SDK cursor token.
    ///
    /// The nonce identifies one delivery from one live cursor. Redelivery of
    /// the same broker position issues a fresh nonce.
    IggySdk {
        stream: String,
        topic: String,
        partition: u32,
        offset: u64,
        delivery_nonce: uuid::Uuid,
    },
}

impl std::fmt::Debug for ConnectorAckToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Simulated {
                mode,
                stream,
                topic,
                partition,
                offset,
            } => f
                .debug_struct("ConnectorAckToken::Simulated")
                .field("mode", mode)
                .field("stream", stream)
                .field("topic", topic)
                .field("partition", partition)
                .field("offset", offset)
                .finish(),
            Self::IggySdk {
                stream,
                topic,
                partition,
                offset,
                delivery_nonce: _,
            } => f
                .debug_struct("ConnectorAckToken::IggySdk")
                .field("stream", stream)
                .field("topic", topic)
                .field("partition", partition)
                .field("offset", offset)
                .finish(),
        }
    }
}

impl ConnectorAckToken {
    const SIMULATED_PREFIX: &'static str = "sim";
    const IGGY_SDK_PREFIX: &'static str = "iggy-sdk";

    pub fn simulated(mode: &str, stream: &str, topic: &str, partition: u32, offset: u64) -> Self {
        Self::Simulated {
            mode: mode.to_string(),
            stream: stream.to_string(),
            topic: topic.to_string(),
            partition,
            offset,
        }
    }

    pub fn iggy_sdk(
        stream: &str,
        topic: &str,
        partition: u32,
        offset: u64,
        delivery_nonce: uuid::Uuid,
    ) -> Self {
        Self::IggySdk {
            stream: stream.to_string(),
            topic: topic.to_string(),
            partition,
            offset,
            delivery_nonce,
        }
    }

    pub fn encode(&self) -> String {
        match self {
            Self::Simulated {
                mode,
                stream,
                topic,
                partition,
                offset,
            } => {
                format!(
                    "{}:{mode}:{stream}:{topic}:{partition}:{offset}",
                    Self::SIMULATED_PREFIX
                )
            }
            Self::IggySdk {
                stream,
                topic,
                partition,
                offset,
                delivery_nonce,
            } => {
                format!(
                    "{}:{stream}:{topic}:{partition}:{offset}:{delivery_nonce}",
                    Self::IGGY_SDK_PREFIX
                )
            }
        }
    }

    pub fn decode(token: &str) -> Result<Self, ConnectorError> {
        let parts: Vec<&str> = token.split(':').collect();
        match parts.as_slice() {
            [
                Self::SIMULATED_PREFIX,
                mode,
                stream,
                topic,
                partition,
                offset,
            ] => Ok(Self::simulated(
                mode,
                stream,
                topic,
                partition.parse().map_err(|_| {
                    ConnectorError::Config("invalid simulated ack partition".to_string())
                })?,
                offset.parse().map_err(|_| {
                    ConnectorError::Config("invalid simulated ack offset".to_string())
                })?,
            )),
            [
                Self::IGGY_SDK_PREFIX,
                stream,
                topic,
                partition,
                offset,
                delivery_nonce,
            ] => Ok(Self::iggy_sdk(
                stream,
                topic,
                partition
                    .parse()
                    .map_err(|_| ConnectorError::Config("invalid SDK ack partition".to_string()))?,
                offset
                    .parse()
                    .map_err(|_| ConnectorError::Config("invalid SDK ack offset".to_string()))?,
                delivery_nonce.parse().map_err(|_| {
                    ConnectorError::Config("invalid SDK ack delivery nonce".to_string())
                })?,
            )),
            _ => Err(ConnectorError::Config(
                "unsupported connector ack token".to_string(),
            )),
        }
    }

    pub fn matches_scope(&self, stream: &str, topic: &str, partition: u32) -> bool {
        match self {
            Self::Simulated {
                stream: token_stream,
                topic: token_topic,
                partition: token_partition,
                ..
            }
            | Self::IggySdk {
                stream: token_stream,
                topic: token_topic,
                partition: token_partition,
                ..
            } => token_stream == stream && token_topic == topic && *token_partition == partition,
        }
    }
}

/// Consumed connector message with payload and low-level metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriberMessage {
    /// Message payload bytes.
    pub payload: Vec<u8>,
    /// Low-level connector metadata.
    pub metadata: SubscriberMessageMetadata,
}

impl SubscriberMessage {
    /// Creates a consumed message with explicit metadata.
    pub fn new(payload: Vec<u8>, metadata: SubscriberMessageMetadata) -> Self {
        Self { payload, metadata }
    }
}

/// Message subscriber for consuming messages from Iggy
#[async_trait]
pub trait MessageSubscriber: Send + Sync {
    /// Receive next payload. Legacy payload-only consumers may keep using this
    /// method; transport layers that need offset/ack/retry facts should prefer
    /// `recv_with_metadata`.
    async fn recv(&mut self) -> Result<Option<Vec<u8>>, ConnectorError>;

    /// Receive next message with connector-owned metadata.
    async fn recv_with_metadata(&mut self) -> Result<Option<SubscriberMessage>, ConnectorError> {
        Ok(self.recv().await?.map(|payload| {
            SubscriberMessage::new(payload, SubscriberMessageMetadata::new("", "", 0))
        }))
    }

    /// Acknowledge a message by opaque connector token.
    ///
    /// The default no-op keeps simulated/test subscribers policy-free while real
    /// SDK adapters can override this to commit offsets or acknowledge backend
    /// messages.
    async fn ack(&mut self, _ack_token: &str) -> Result<(), ConnectorError> {
        Ok(())
    }
}

/// Iggy connector errors
#[derive(Debug, thiserror::Error)]
pub enum ConnectorError {
    #[error("connection error: {0}")]
    Connection(String),

    /// Connector creation failed after acquiring a managed resource, and
    /// compensating shutdown did not prove that resource was released.
    #[error("connection admission failed: {primary}; connector cleanup incomplete: {cleanup}")]
    ConnectCleanup {
        #[source]
        primary: Box<ConnectorError>,
        cleanup: Box<ConnectorError>,
    },

    #[error("not connected")]
    NotConnected,

    #[error("publish error: {0}")]
    Publish(String),

    #[error("subscribe error: {0}")]
    Subscribe(String),

    #[error("receive error: {0}")]
    Receive(String),

    #[error("topology error: {0}")]
    Topology(String),

    #[error("authentication error: {0}")]
    Auth(String),

    #[error("timeout: {0}")]
    Timeout(String),

    #[error("configuration error: {0}")]
    Config(String),

    #[error("iggy SDK error: {0}")]
    #[cfg(feature = "iggy")]
    Iggy(#[from] IggyError),

    #[error("iggy SDK error: {0}")]
    #[cfg(not(feature = "iggy"))]
    Iggy(String),
}

#[cfg(any(test, all(feature = "iggy", not(target_os = "windows"))))]
async fn compensate_failed_connect(
    primary: ConnectorError,
    close: impl std::future::Future<Output = Result<(), ConnectorError>>,
) -> ConnectorError {
    match close.await {
        Ok(()) => primary,
        Err(cleanup) => ConnectorError::ConnectCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        },
    }
}

impl From<std::io::Error> for ConnectorError {
    fn from(err: std::io::Error) -> Self {
        ConnectorError::Connection(err.to_string())
    }
}

impl From<tokio::time::error::Elapsed> for ConnectorError {
    fn from(err: tokio::time::error::Elapsed) -> Self {
        ConnectorError::Timeout(err.to_string())
    }
}

// ============================================================================
// ExternalConnector - connects to external Iggy server
// ============================================================================

/// Observed topic and partition incarnations, not a cluster UUID or proof
/// that the broker retained its deduplication history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct TopicIncarnation {
    id: u32,
    created_at: u64,
    partitions: Vec<(u32, u64)>,
    /// Stable fingerprint of replication, retention and durability policy.
    /// Default keeps pre-policy persisted route identities readable so they
    /// fail comparison closed instead of failing JSON deserialization.
    #[serde(default)]
    policy_fingerprint: String,
}

#[cfg(any(feature = "iggy", test))]
impl TopicIncarnation {
    fn new(
        id: u32,
        created_at: u64,
        mut partitions: Vec<(u32, u64)>,
        expected: u32,
    ) -> Result<Self, ConnectorError> {
        partitions.sort_unstable();
        if expected == 0
            || partitions.len() != expected as usize
            || partitions.windows(2).any(|pair| pair[0].0 == pair[1].0)
        {
            return Err(ConnectorError::Topology(
                "Iggy observed partition set differs from configured topology".into(),
            ));
        }
        Ok(Self {
            id,
            created_at,
            partitions,
            policy_fingerprint: String::new(),
        })
    }
}

/// External connector - connects to an external Iggy server via TCP.
#[derive(Debug)]
pub struct ExternalConnector {
    #[cfg(feature = "iggy")]
    client: Arc<RwLock<Option<IggyClient>>>,
    #[cfg(feature = "iggy")]
    config: Arc<RwLock<Option<ExternalConnectorConfig>>>,
    #[cfg(feature = "iggy")]
    stream_name: Arc<RwLock<String>>,
    #[cfg(feature = "iggy")]
    topic_name: Arc<RwLock<String>>,
    #[cfg(feature = "iggy")]
    partitions: Arc<RwLock<u32>>,
    #[cfg(feature = "iggy")]
    replication_factor: Arc<RwLock<u8>>,
    #[cfg(feature = "iggy")]
    topic_options: Arc<RwLock<BTreeMap<String, TopicTopologyOptions>>>,
    #[cfg(feature = "iggy")]
    admitted_topics: Arc<RwLock<BTreeMap<(String, String), TopicIncarnation>>>,
    #[cfg(feature = "iggy")]
    admitted_groups: RwLock<BTreeMap<(String, String, String), u32>>,
    connected: Arc<RwLock<bool>>,
}

impl Default for ExternalConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl ExternalConnector {
    /// Creates a new external connector
    pub fn new() -> Self {
        Self {
            #[cfg(feature = "iggy")]
            client: Arc::new(RwLock::new(None)),
            #[cfg(feature = "iggy")]
            config: Arc::new(RwLock::new(None)),
            #[cfg(feature = "iggy")]
            stream_name: Arc::new(RwLock::new("rustok".to_string())),
            #[cfg(feature = "iggy")]
            topic_name: Arc::new(RwLock::new("domain".to_string())),
            #[cfg(feature = "iggy")]
            partitions: Arc::new(RwLock::new(8)),
            #[cfg(feature = "iggy")]
            replication_factor: Arc::new(RwLock::new(1)),
            #[cfg(feature = "iggy")]
            topic_options: Arc::new(RwLock::new(BTreeMap::new())),
            #[cfg(feature = "iggy")]
            admitted_topics: Arc::new(RwLock::new(BTreeMap::new())),
            #[cfg(feature = "iggy")]
            admitted_groups: RwLock::new(BTreeMap::new()),
            connected: Arc::new(RwLock::new(false)),
        }
    }

    #[cfg(feature = "iggy")]
    async fn observe_topic(
        client: &IggyClient,
        stream: &str,
        topic: &str,
        partitions: u32,
    ) -> Result<TopicIncarnation, ConnectorError> {
        Ok(
            Self::observe_topic_details(client, stream, topic, partitions)
                .await?
                .0,
        )
    }

    #[cfg(feature = "iggy")]
    async fn observe_topic_details(
        client: &IggyClient,
        stream: &str,
        topic: &str,
        partitions: u32,
    ) -> Result<(TopicIncarnation, iggy::prelude::TopicDetails), ConnectorError> {
        use iggy::prelude::{Identifier, TopicClient};
        let stream_id: Identifier = stream
            .to_owned()
            .try_into()
            .map_err(|error: IggyError| ConnectorError::Topology(error.to_string()))?;
        let topic_id: Identifier = topic
            .to_owned()
            .try_into()
            .map_err(|error: IggyError| ConnectorError::Topology(error.to_string()))?;
        let observed = client
            .get_topic(&stream_id, &topic_id)
            .await
            .map_err(|error| ConnectorError::Topology(error.to_string()))?
            .ok_or_else(|| ConnectorError::Topology("admitted Iggy topic is missing".into()))?;
        if observed.partitions_count != partitions {
            return Err(ConnectorError::Topology(
                "Iggy observed partition count differs from configured topology".into(),
            ));
        }
        let parsed = TopicCreateOptions::from_resource_options(&observed.options);
        let resolved = observed.resolved_options();
        let policy_fingerprint = serde_json::to_string(&serde_json::json!({
            "replication_factor": parsed.replication_factor,
            "message_expiry": resolved.message_expiry,
            "max_topic_size": resolved.max_topic_size,
            "durability": resolved.runtime.durability,
            "consumer_offset_durability": resolved.runtime.consumer_offset_durability,
        }))
        .map_err(|error| ConnectorError::Topology(error.to_string()))?;
        let mut incarnation = TopicIncarnation::new(
            observed.id,
            observed.created_at.into(),
            observed
                .partitions
                .iter()
                .map(|partition| (partition.id, partition.created_at.into()))
                .collect(),
            partitions,
        )?;
        incarnation.policy_fingerprint = policy_fingerprint;
        Ok((incarnation, observed))
    }

    #[cfg(feature = "iggy")]
    async fn ensure_stream(
        client: &IggyClient,
        stream: &str,
    ) -> Result<Identifier, ConnectorError> {
        let stream_id: Identifier = stream
            .to_owned()
            .try_into()
            .map_err(|error: IggyError| ConnectorError::Topology(error.to_string()))?;
        if client
            .get_stream(&stream_id)
            .await
            .map_err(|error| ConnectorError::Topology(error.to_string()))?
            .is_none()
            && let Err(create_error) = client
                .create_stream(stream, &StreamCreateOptions::default())
                .await
        {
            // Another application replica may have created the stream
            // after our read. Treat that race as success only when the
            // resource can now be observed.
            if client
                .get_stream(&stream_id)
                .await
                .map_err(|error| ConnectorError::Topology(error.to_string()))?
                .is_none()
            {
                return Err(ConnectorError::Topology(create_error.to_string()));
            }
        }
        Ok(stream_id)
    }

    #[cfg(feature = "iggy")]
    async fn ensure_topic(
        client: &IggyClient,
        stream_id: &Identifier,
        stream: &str,
        topic: &str,
        partitions: u32,
        replication_factor: u8,
        policy: &TopicTopologyOptions,
    ) -> Result<(), ConnectorError> {
        let topic_id: Identifier = topic
            .to_owned()
            .try_into()
            .map_err(|error: IggyError| ConnectorError::Topology(error.to_string()))?;
        policy.validate().map_err(ConnectorError::Topology)?;
        let expected_message_expiry = policy
            .message_expiry_micros
            .map(IggyExpiry::from)
            .unwrap_or(IggyExpiry::NeverExpire);
        let expected_max_topic_size = policy
            .max_topic_size_bytes
            .map(MaxTopicSize::from)
            .unwrap_or(MaxTopicSize::Unlimited);
        let expected_durability: Durability = policy.durability.into();
        let expected_offset_durability: Durability = policy.consumer_offset_durability.into();

        if client
            .get_topic(stream_id, &topic_id)
            .await
            .map_err(|error| ConnectorError::Topology(error.to_string()))?
            .is_none()
        {
            let create_options = TopicCreateOptions {
                partitions_count: Some(partitions),
                message_expiry: Some(expected_message_expiry),
                max_topic_size: Some(expected_max_topic_size),
                replication_factor: Some(u32::from(replication_factor)),
                durability: expected_durability,
                consumer_offset_durability: expected_offset_durability,
                ..TopicCreateOptions::default()
            };
            if let Err(create_error) = client.create_topic(stream_id, topic, &create_options).await
            {
                // A concurrent replica may have won topic creation. Re-read
                // below and verify every immutable and mutable policy field.
                if client
                    .get_topic(stream_id, &topic_id)
                    .await
                    .map_err(|error| ConnectorError::Topology(error.to_string()))?
                    .is_none()
                {
                    return Err(ConnectorError::Topology(create_error.to_string()));
                }
            }
        }

        let existing = client
            .get_topic(stream_id, &topic_id)
            .await
            .map_err(|error| ConnectorError::Topology(error.to_string()))?
            .ok_or_else(|| ConnectorError::Topology("created Iggy topic is missing".into()))?;
        if existing.partitions_count != partitions {
            return Err(ConnectorError::Topology(format!(
                "Iggy topic {stream}/{topic} has {} partitions; configured topology requires {partitions}",
                existing.partitions_count
            )));
        }

        let parsed = TopicCreateOptions::from_resource_options(&existing.options);
        let resolved = existing.resolved_options();
        if parsed.replication_factor != Some(u32::from(replication_factor))
            || resolved.runtime.durability != expected_durability
            || resolved.runtime.consumer_offset_durability != expected_offset_durability
        {
            return Err(ConnectorError::Topology(format!(
                "Iggy topic {stream}/{topic} has create-only replication/durability settings that differ from configuration; recreate or explicitly migrate the topic before startup"
            )));
        }

        if resolved.message_expiry != expected_message_expiry
            || resolved.max_topic_size != expected_max_topic_size
        {
            let update_options = TopicUpdateOptions {
                message_expiry: Some(expected_message_expiry),
                max_topic_size: Some(expected_max_topic_size),
                ..TopicUpdateOptions::default()
            };
            client
                .update_topic(stream_id, &topic_id, &update_options)
                .await
                .map_err(|error| ConnectorError::Topology(error.to_string()))?;
        }

        let verified = client
            .get_topic(stream_id, &topic_id)
            .await
            .map_err(|error| ConnectorError::Topology(error.to_string()))?
            .ok_or_else(|| ConnectorError::Topology("configured Iggy topic disappeared".into()))?;
        let parsed = TopicCreateOptions::from_resource_options(&verified.options);
        let resolved = verified.resolved_options();
        if verified.partitions_count != partitions
            || parsed.replication_factor != Some(u32::from(replication_factor))
            || resolved.message_expiry != expected_message_expiry
            || resolved.max_topic_size != expected_max_topic_size
            || resolved.runtime.durability != expected_durability
            || resolved.runtime.consumer_offset_durability != expected_offset_durability
        {
            return Err(ConnectorError::Topology(format!(
                "Iggy topic {stream}/{topic} did not admit the requested retention and durability policy"
            )));
        }
        Ok(())
    }

    /// Admit only already-existing topology. Unlike ensure_topology, this
    /// never creates streams/topics or updates retention. The caller must
    /// keep topology administration quiescent for an offline observation.
    pub async fn admit_existing_topology(
        &self,
        stream: &str,
        topics: &[&str],
    ) -> Result<(), ConnectorError> {
        #[cfg(feature = "iggy")]
        {
            if topics.is_empty() {
                return Err(ConnectorError::Config(
                    "existing topology requires topics".into(),
                ));
            }
            let client = self.client.read().await;
            let client = client.as_ref().ok_or(ConnectorError::NotConnected)?;
            let partitions = *self.partitions.read().await;
            let replication = *self.replication_factor.read().await;
            let policies = self.topic_options.read().await.clone();
            let mut admitted = self.admitted_topics.write().await;
            let mut observed = BTreeMap::new();
            for topic in topics {
                let policy = policies.get(*topic).cloned().unwrap_or_default();
                let (identity, details) =
                    Self::observe_topic_details(client, stream, topic, partitions).await?;
                let parsed = TopicCreateOptions::from_resource_options(&details.options);
                let resolved = details.resolved_options();
                if parsed.replication_factor != Some(u32::from(replication))
                    || resolved.message_expiry
                        != policy
                            .message_expiry_micros
                            .map(IggyExpiry::from)
                            .unwrap_or(IggyExpiry::NeverExpire)
                    || resolved.max_topic_size
                        != policy
                            .max_topic_size_bytes
                            .map(MaxTopicSize::from)
                            .unwrap_or(MaxTopicSize::Unlimited)
                    || resolved.runtime.durability != Durability::from(policy.durability)
                    || resolved.runtime.consumer_offset_durability
                        != Durability::from(policy.consumer_offset_durability)
                {
                    return Err(ConnectorError::Topology(format!(
                        "Existing Iggy topic {stream}/{topic} differs from configured policy"
                    )));
                }
                let key = (stream.to_owned(), (*topic).to_owned());
                if admitted
                    .get(&key)
                    .is_some_and(|previous| previous != &identity)
                {
                    return Err(ConnectorError::Topology(
                        "Existing Iggy topic incarnation changed".into(),
                    ));
                }
                observed.insert(key, identity);
            }
            admitted.extend(observed);
            Ok(())
        }
        #[cfg(not(feature = "iggy"))]
        {
            let _ = (stream, topics);
            Err(ConnectorError::Config(
                "existing topology observation requires the iggy feature".into(),
            ))
        }
    }

    #[cfg(feature = "iggy")]
    async fn verify_topic(
        &self,
        client: &IggyClient,
        stream: &str,
        topic: &str,
        partitions: u32,
    ) -> Result<(), ConnectorError> {
        let expected = self
            .admitted_topics
            .read()
            .await
            .get(&(stream.to_owned(), topic.to_owned()))
            .cloned()
            .ok_or_else(|| {
                ConnectorError::Topology("Iggy topic was not admitted at startup".into())
            })?;
        if Self::observe_topic(client, stream, topic, partitions).await? != expected {
            return Err(ConnectorError::Topology(
                "Iggy topic incarnation changed; reconcile broker before publication".into(),
            ));
        }
        Ok(())
    }

    #[cfg(any(feature = "iggy", test))]
    fn connection_strings(config: &ExternalConnectorConfig) -> Result<Vec<String>, ConnectorError> {
        config.validate_connection_settings()?;
        let mut options = Vec::new();
        if config.tls_enabled {
            options.push("tls=true".to_string());
        }
        if let Some(domain) = config
            .tls_domain
            .as_deref()
            .filter(|domain| !domain.is_empty())
        {
            options.push(format!("tls_domain={domain}"));
        }
        if let Some(ca_file) = config
            .tls_ca_file
            .as_deref()
            .filter(|ca_file| !ca_file.is_empty())
        {
            options.push(format!("tls_ca_file={ca_file}"));
        }
        config
            .addresses
            .iter()
            .map(|address| {
                let mut connection_string = if !config.username.is_empty() {
                    format!("iggy://{}:{}@{}", config.username, config.password, address)
                } else {
                    format!("iggy://{}", address)
                };
                if !options.is_empty() {
                    connection_string.push('?');
                    connection_string.push_str(&options.join("&"));
                }
                Ok(connection_string)
            })
            .collect()
    }

    #[cfg(feature = "iggy")]
    async fn create_and_connect(
        config: &ExternalConnectorConfig,
    ) -> Result<IggyClient, ConnectorError> {
        const ADDRESS_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
        let connection_strings = Self::connection_strings(config)?;
        let mut failures = Vec::new();

        for (address, connection_string) in config.addresses.iter().zip(connection_strings) {
            tracing::info!(address = %address, protocol = %config.protocol, "Connecting to Iggy server");
            let client = match IggyClient::from_connection_string(&connection_string) {
                Ok(client) => client,
                Err(error) => {
                    failures.push(format!("{address}: {error}"));
                    continue;
                }
            };

            // The SDK can retry the first endpoint indefinitely. Bound initial
            // admission here so a failed address cannot starve the next one.
            match timeout(ADDRESS_CONNECT_TIMEOUT, client.connect()).await {
                Ok(Ok(())) => return Ok(client),
                Ok(Err(error)) => failures.push(format!("{address}: {error}")),
                Err(_) => failures.push(format!("{address}: connection attempt timed out")),
            }
        }

        Err(ConnectorError::Connection(format!(
            "failed to connect to every configured Iggy address: {}",
            failures.join("; ")
        )))
    }
}

#[async_trait]
impl IggyConnector for ExternalConnector {
    async fn connect(&self, config: &ConnectorConfig) -> Result<(), ConnectorError> {
        #[cfg(not(feature = "iggy"))]
        {
            let _ = config;
            Err(ConnectorError::Config(
                "external Iggy connection requires the `iggy` feature".to_string(),
            ))
        }
        #[cfg(feature = "iggy")]
        {
            if *self.connected.read().await {
                return Err(ConnectorError::Config(
                    "Iggy connector is already connected; shut it down before reconnecting".into(),
                ));
            }
            if config.partitions == 0 {
                return Err(ConnectorError::Config(
                    "Iggy topic partitions must be greater than zero".to_string(),
                ));
            }
            if config.replication_factor == 0 {
                return Err(ConnectorError::Config(
                    "Iggy topic replication_factor must be greater than zero".to_string(),
                ));
            }
            for (topic, policy) in &config.topic_options {
                policy.validate().map_err(|error| {
                    ConnectorError::Config(format!(
                        "invalid Iggy topic policy for {topic}: {error}"
                    ))
                })?;
            }
            let remote_config = config.external.clone();

            *self.config.write().await = Some(remote_config.clone());
            *self.stream_name.write().await = config.stream_name.clone();
            *self.topic_name.write().await = config.topic_name.clone();
            *self.partitions.write().await = config.partitions;
            *self.replication_factor.write().await = config.replication_factor;
            *self.topic_options.write().await = config.topic_options.clone();
            self.admitted_topics.write().await.clear();
            self.admitted_groups.write().await.clear();

            let client = Self::create_and_connect(&remote_config).await?;
            *self.client.write().await = Some(client);

            *self.connected.write().await = true;

            tracing::info!(
                mode = "external",
                address = ?remote_config.addresses,
                stream = %config.stream_name,
                topic = %config.topic_name,
                "Iggy external connector initialized"
            );

            Ok(())
        }
    }

    fn is_connected(&self) -> bool {
        self.connected
            .try_read()
            .map(|connected| *connected)
            .unwrap_or(false)
    }

    async fn publish(&self, request: PublishRequest) -> Result<(), ConnectorError> {
        if !*self.connected.read().await {
            return Err(ConnectorError::NotConnected);
        }
        #[cfg(not(feature = "iggy"))]
        {
            let _ = request;
            Err(ConnectorError::Config(
                "real Iggy publication requires the `iggy` feature".to_string(),
            ))
        }
        #[cfg(feature = "iggy")]
        {
            use iggy::prelude::{DirectConfig, IggyMessage, Partitioning};

            let partitions = *self.partitions.read().await;
            if partitions == 0 {
                return Err(ConnectorError::Config(
                    "Iggy partition count must be positive".to_string(),
                ));
            }
            let broker_partition = tenant_partition_index(&request.partition_key, partitions)
                .ok_or_else(|| {
                    ConnectorError::Config("Iggy partition count must be positive".into())
                })?;
            let partition = connector_partition_number(broker_partition)
                .ok_or_else(|| ConnectorError::Publish("invalid broker partition index".into()))?;
            let message_id = request.broker_message_id()?;
            let client_guard = self.client.read().await;
            let client: &IggyClient = client_guard.as_ref().ok_or(ConnectorError::NotConnected)?;

            self.verify_topic(client, &request.stream, &request.topic, partitions)
                .await?;

            // Explicit direct sending: successful admission to a background
            // queue is not a successful broker publication. The broker's
            // configured topic durability determines the server ACK strength.
            let producer = client
                .producer(&request.stream, &request.topic)
                .map_err(|e: IggyError| ConnectorError::Publish(e.to_string()))?
                .direct(DirectConfig::builder().batch_length(1).build())
                .partitioning(Partitioning::partition_id(broker_partition))
                .do_not_create_stream_if_not_exists()
                .do_not_create_topic_if_not_exists()
                .build();

            producer
                .init()
                .await
                .map_err(|e: IggyError| ConnectorError::Publish(e.to_string()))?;
            let message = IggyMessage::builder()
                .id(message_id)
                .payload(request.payload.into())
                .build()
                .map_err(|e: IggyError| ConnectorError::Publish(e.to_string()))?;

            // An empty confirmation list can be a valid duplicate reply.
            // Never fabricate a broker offset or physical durability proof.
            // Producer setup can await network work after relay admission.
            // Re-observe the exact admitted topic before the final lease check.
            self.verify_topic(client, &request.stream, &request.topic, partitions)
                .await?;
            // Revalidate immediately before the last controllable send.
            rustok_core::events::check_event_dispatch(&request.event_id)
                .await
                .map_err(|error| ConnectorError::Publish(error.to_string()))?;
            producer
                .send(vec![message])
                .await
                .map_err(|e: IggyError| ConnectorError::Publish(e.to_string()))?;

            tracing::debug!(
                mode = "external",
                stream = %request.stream,
                topic = %request.topic,
                partition = partition,
                event_id = %request.event_id,
                "Direct Iggy publication acknowledged by configured broker"
            );
            Ok(())
        }
    }

    async fn subscribe(
        &self,
        stream: &str,
        topic: &str,
        partition: u32,
    ) -> Result<Box<dyn MessageSubscriber>, ConnectorError> {
        if !*self.connected.read().await {
            return Err(ConnectorError::NotConnected);
        }

        tracing::info!(
            mode = "external",
            stream = stream,
            topic = topic,
            partition = partition,
            "Subscribed to messages"
        );

        Ok(Box::new(ExternalMessageSubscriber::new(
            stream.to_string(),
            topic.to_string(),
            partition,
        )))
    }

    async fn open_consumer_group(
        &self,
        stream: &str,
        topic: &str,
        group_name: &str,
    ) -> Result<Box<dyn ConsumerCursor>, ConnectorError> {
        if !*self.connected.read().await {
            return Err(ConnectorError::NotConnected);
        }

        #[cfg(feature = "iggy")]
        {
            let client_guard = self.client.read().await;
            let client: &IggyClient = client_guard.as_ref().ok_or(ConnectorError::NotConnected)?;
            let expected = self
                .admitted_topics
                .read()
                .await
                .get(&(stream.to_owned(), topic.to_owned()))
                .cloned()
                .ok_or_else(|| {
                    ConnectorError::Topology("Iggy consumer topic has not been admitted".into())
                })?;
            let partitions = *self.partitions.read().await;
            verify_consumer_topic(client, stream, topic, partitions, &expected).await?;
            let group_key = (stream.to_owned(), topic.to_owned(), group_name.to_owned());
            let previous_group =
                observe_consumer_group_id(client, stream, group_name, partitions, &expected)
                    .await?;
            if let Some(pinned) = self.admitted_groups.read().await.get(&group_key).copied() {
                require_joined_group(Some(pinned), previous_group)?;
            }
            let mut consumer = client
                .consumer_group(group_name, stream, topic)
                .map_err(|error: IggyError| ConnectorError::Subscribe(error.to_string()))?
                .poll_options(PollOptions {
                    commit: CommitPolicy::Manual,
                    ..PollOptions::default()
                })
                .build();
            consumer
                .init()
                .await
                .map_err(|error: IggyError| ConnectorError::Subscribe(error.to_string()))?;

            let checked = async {
                verify_consumer_topic(client, stream, topic, partitions, &expected).await?;
                let joined_group =
                    observe_consumer_group_id(client, stream, group_name, partitions, &expected)
                        .await?;
                require_joined_group(previous_group, joined_group)?;
                let joined_group = joined_group.ok_or_else(|| {
                    ConnectorError::Topology(
                        "Iggy consumer group missing after cursor initialization".into(),
                    )
                })?;
                verify_consumer_topic(client, stream, topic, partitions, &expected).await?;
                // Serialize only admission publication, not remote I/O.
                // A concurrent join must agree with the first admitted ID.
                let mut groups = self.admitted_groups.write().await;
                pin_consumer_group(&mut groups, group_key, joined_group)?;
                Ok::<u32, ConnectorError>(joined_group)
            }
            .await;
            let group_id = match checked {
                Ok(group_id) => group_id,
                Err(error) => {
                    if let Err(close_error) = consumer.shutdown().await {
                        return Err(ConnectorError::Subscribe(format!(
                            "{error}; failed to close unadmitted Iggy consumer cursor: {close_error}"
                        )));
                    }
                    return Err(error);
                }
            };
            tracing::info!(
                mode = "external",
                stream,
                topic,
                consumer_group = group_name,
                "Opened persistent Iggy consumer-group cursor"
            );

            return Ok(Box::new(ExternalConsumerGroupCursor::new(
                consumer,
                stream,
                topic,
                group_name,
                group_id,
                Arc::clone(&self.client),
                partitions,
                expected,
            )));
        }

        #[cfg(not(feature = "iggy"))]
        {
            let _ = (stream, topic, group_name);
            Err(ConnectorError::Config(
                "external Iggy consumer groups require the `iggy` feature".to_string(),
            ))
        }
    }

    async fn ensure_topology(
        &self,
        stream: &str,
        topics: &[&str],
        partitions: u32,
        replication_factor: u8,
    ) -> Result<(), ConnectorError> {
        if !*self.connected.read().await {
            return Err(ConnectorError::NotConnected);
        }
        if partitions == 0 || replication_factor == 0 {
            return Err(ConnectorError::Config(
                "Iggy topology requires non-zero partitions and replication_factor".to_string(),
            ));
        }

        #[cfg(feature = "iggy")]
        {
            let client_guard = self.client.read().await;
            let client: &IggyClient = client_guard.as_ref().ok_or(ConnectorError::NotConnected)?;
            if partitions != *self.partitions.read().await {
                return Err(ConnectorError::Topology(
                    "Iggy topology partition count differs from connector configuration".into(),
                ));
            }
            if replication_factor != *self.replication_factor.read().await {
                return Err(ConnectorError::Topology(
                    "Iggy topology replication factor differs from connector configuration".into(),
                ));
            }
            let stream_id = Self::ensure_stream(client, stream).await?;
            let topic_options = self.topic_options.read().await.clone();
            let mut admitted = self.admitted_topics.write().await;
            let mut observed = BTreeMap::new();
            for topic in topics {
                let key = (stream.to_owned(), (*topic).to_owned());
                if let Some(expected) = admitted.get(&key) {
                    let actual = Self::observe_topic(client, stream, topic, partitions).await?;
                    if &actual != expected {
                        return Err(ConnectorError::Topology(
                            "Iggy topic incarnation or durability policy changed; restart requires reconciliation"
                                .into(),
                        ));
                    }
                    observed.insert(key, actual);
                    continue;
                }

                let policy = topic_options.get(*topic).cloned().unwrap_or_default();
                Self::ensure_topic(
                    client,
                    &stream_id,
                    stream,
                    topic,
                    partitions,
                    replication_factor,
                    &policy,
                )
                .await?;
                observed.insert(
                    key,
                    Self::observe_topic(client, stream, topic, partitions).await?,
                );
            }
            admitted.extend(observed);
            return Ok(());
        }

        #[cfg(not(feature = "iggy"))]
        {
            let _ = (stream, topics, partitions, replication_factor);
            Err(ConnectorError::Config(
                "broker topology management requires the `iggy` feature".to_string(),
            ))
        }
    }

    async fn verify_topology_identity(&self) -> Result<String, ConnectorError> {
        #[cfg(feature = "iggy")]
        {
            let client_guard = self.client.read().await;
            let client = client_guard.as_ref().ok_or(ConnectorError::NotConnected)?;
            let admitted = self.admitted_topics.read().await.clone();
            if admitted.is_empty() {
                return Err(ConnectorError::Topology(
                    "Iggy topology has not been admitted".into(),
                ));
            }
            let partitions = *self.partitions.read().await;
            for ((stream, topic), expected) in &admitted {
                if &Self::observe_topic(client, stream, topic, partitions).await? != expected {
                    return Err(ConnectorError::Topology(
                        "Iggy topic incarnation changed; reconcile broker before delivery".into(),
                    ));
                }
            }
            let evidence: Vec<_> = admitted.iter().collect();
            return serde_json::to_string(&evidence)
                .map_err(|error| ConnectorError::Topology(error.to_string()));
        }
        #[cfg(not(feature = "iggy"))]
        Err(ConnectorError::Config(
            "broker topology identity requires the iggy feature".into(),
        ))
    }

    #[cfg(feature = "iggy")]
    async fn committed_group_offsets(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<BTreeMap<u32, u64>, ConnectorError> {
        let client = self.client.read().await;
        let client = client.as_ref().ok_or(ConnectorError::NotConnected)?;
        let expected = self
            .admitted_topics
            .read()
            .await
            .get(&(stream.to_owned(), topic.to_owned()))
            .cloned()
            .ok_or_else(|| {
                ConnectorError::Topology("Iggy consumer topic has not been admitted".into())
            })?;
        let partitions = *self.partitions.read().await;
        if Self::observe_topic(client, stream, topic, partitions).await? != expected {
            return Err(ConnectorError::Topology(
                "Iggy consumer topic incarnation changed".into(),
            ));
        }
        let identifier = |name: &str| {
            Identifier::try_from(name.to_owned())
                .map_err(|error| ConnectorError::Config(error.to_string()))
        };
        let stream_id = identifier(stream)?;
        let topic_id = identifier(topic)?;
        let consumer = Consumer {
            kind: ConsumerKind::ConsumerGroup,
            id: identifier(group)?,
        };
        let mut offsets = BTreeMap::new();
        for &(partition, _) in &expected.partitions {
            let Some(offset) =
                cutover::stored_offset(client, &consumer, &stream_id, &topic_id, partition).await?
            else {
                continue;
            };
            let number = connector_partition_number(partition).ok_or_else(|| {
                ConnectorError::Receive("invalid Iggy broker partition ID".into())
            })?;
            offsets.insert(number, offset);
        }
        if Self::observe_topic(client, stream, topic, partitions).await? != expected {
            return Err(ConnectorError::Topology(
                "Iggy consumer topic changed during offset observation".into(),
            ));
        }
        Ok(offsets)
    }

    #[cfg(feature = "iggy")]
    async fn capture_group_boundary(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<ConsumerGroupBoundary, ConnectorError> {
        self.capture_boundary(stream, topic, group).await
    }

    #[cfg(feature = "iggy")]
    async fn observe_drain_group(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<ConsumerGroupBoundary, ConnectorError> {
        self.observe_drain_boundary(stream, topic, group).await
    }

    #[cfg(feature = "iggy")]
    async fn verify_paused_group_drain(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<ConsumerGroupBoundary, ConnectorError> {
        self.verify_paused_drain_boundary(stream, topic, group)
            .await
    }

    #[cfg(feature = "iggy")]
    async fn list_groups(
        &self,
        stream: &str,
        topic: &str,
    ) -> Result<BTreeMap<String, u32>, ConnectorError> {
        self.list_admitted_groups(stream, topic).await
    }

    #[cfg(feature = "iggy")]
    async fn initialize_group_boundary(
        &self,
        boundary: &ConsumerGroupBoundary,
    ) -> Result<(), ConnectorError> {
        self.initialize_boundary(boundary).await
    }

    #[cfg(feature = "iggy")]
    async fn verify_initialized_group_boundary(
        &self,
        boundary: &ConsumerGroupBoundary,
    ) -> Result<(), ConnectorError> {
        self.verify_initialized_boundary(boundary).await
    }

    async fn shutdown(&self) -> Result<(), ConnectorError> {
        #[cfg(feature = "iggy")]
        {
            *self.client.write().await = None;
        }
        *self.connected.write().await = false;

        tracing::info!(mode = "external", "Iggy external connector shutdown");
        Ok(())
    }
}

/// Real external Iggy consumer-group cursor. It permits only one outstanding
/// delivery: Iggy SDK offsets are cursor-scoped, so receiving again before an
/// acknowledgement could commit the wrong partition or skip a redelivery.
#[cfg(feature = "iggy")]
pub struct ExternalConsumerGroupCursor {
    consumer: IggyConsumer,
    stream: String,
    topic: String,
    group_name: String,
    group_id: u32,
    client: Arc<RwLock<Option<IggyClient>>>,
    partitions: u32,
    expected: TopicIncarnation,
    invalidated: bool,
    pending: Option<(PendingIggyDelivery, Checkpoint)>,
}

#[cfg(feature = "iggy")]
impl ExternalConsumerGroupCursor {
    fn new(
        consumer: IggyConsumer,
        stream: &str,
        topic: &str,
        group_name: &str,
        group_id: u32,
        client: Arc<RwLock<Option<IggyClient>>>,
        partitions: u32,
        expected: TopicIncarnation,
    ) -> Self {
        Self {
            consumer,
            stream: stream.to_string(),
            topic: topic.to_string(),
            group_name: group_name.to_owned(),
            group_id,
            client,
            partitions,
            expected,
            invalidated: false,
            pending: None,
        }
    }

    async fn verify_subscription(&mut self) -> Result<(), ConnectorError> {
        if self.invalidated {
            return Err(ConnectorError::Topology(
                "Iggy consumer cursor lost subscription admission; reopen after reconciliation"
                    .into(),
            ));
        }
        let result = {
            let client = self.client.read().await;
            match client.as_ref() {
                Some(client) => {
                    async {
                        verify_consumer_topic(
                            client,
                            &self.stream,
                            &self.topic,
                            self.partitions,
                            &self.expected,
                        )
                        .await?;
                        let group = observe_consumer_group_id(
                            client,
                            &self.stream,
                            &self.group_name,
                            self.partitions,
                            &self.expected,
                        )
                        .await?;
                        require_joined_group(Some(self.group_id), group)
                    }
                    .await
                }
                None => Err(ConnectorError::NotConnected),
            }
        };
        // A failed observation after polling may have advanced SDK-local
        // state. Never expose another delivery or ACK on this cursor.
        if result.is_err() {
            self.invalidated = true;
        }
        result
    }
}

// Observe the actual group ID on the pinned physical topic. A missing group
// before first join is permitted by the existing deployment contract; a
// known group must not be replaced while the SDK initializes the cursor.
#[cfg(feature = "iggy")]
async fn observe_consumer_group_id(
    client: &IggyClient,
    stream: &str,
    group: &str,
    partitions: u32,
    expected: &TopicIncarnation,
) -> Result<Option<u32>, ConnectorError> {
    let stream = Identifier::try_from(stream.to_owned())
        .map_err(|error| ConnectorError::Config(error.to_string()))?;
    let topic = Identifier::numeric(expected.id)
        .map_err(|error| ConnectorError::Config(error.to_string()))?;
    let group_name = Identifier::try_from(group.to_owned())
        .map_err(|error| ConnectorError::Config(error.to_string()))?;
    let observed = client
        .get_consumer_group(&stream, &topic, &group_name)
        .await
        .map_err(|error| ConnectorError::Subscribe(error.to_string()))?;
    match observed {
        Some(observed) if observed.name == group && observed.partitions_count == partitions => {
            Ok(Some(observed.id))
        }
        Some(_) => Err(ConnectorError::Topology(
            "Iggy consumer group name or partition inventory changed".into(),
        )),
        None => Ok(None),
    }
}

// Process-local identity only. A new connector/process still needs the
// journal's durable admission evidence to distinguish a lost group.
#[cfg(any(feature = "iggy", test))]
fn pin_consumer_group(
    groups: &mut BTreeMap<(String, String, String), u32>,
    key: (String, String, String),
    group_id: u32,
) -> Result<(), ConnectorError> {
    match groups.entry(key) {
        std::collections::btree_map::Entry::Occupied(entry) => {
            require_joined_group(Some(*entry.get()), Some(group_id))
        }
        std::collections::btree_map::Entry::Vacant(entry) => {
            entry.insert(group_id);
            Ok(())
        }
    }
}

#[cfg(any(feature = "iggy", test))]
fn require_joined_group(previous: Option<u32>, joined: Option<u32>) -> Result<(), ConnectorError> {
    match (previous, joined) {
        (None, Some(_)) => Ok(()),
        (Some(expected), Some(actual)) if expected == actual => Ok(()),
        _ => Err(ConnectorError::Topology(
            "Iggy consumer group missing or changed during cursor initialization".into(),
        )),
    }
}

#[cfg(feature = "iggy")]
async fn verify_consumer_topic(
    client: &IggyClient,
    stream: &str,
    topic: &str,
    partitions: u32,
    expected: &TopicIncarnation,
) -> Result<(), ConnectorError> {
    let observed = ExternalConnector::observe_topic(client, stream, topic, partitions).await?;
    require_consumer_topic(expected, &observed)
}

#[cfg(any(feature = "iggy", test))]
fn require_consumer_topic(
    expected: &TopicIncarnation,
    observed: &TopicIncarnation,
) -> Result<(), ConnectorError> {
    if expected != observed {
        return Err(ConnectorError::Topology(
            "Iggy consumer topic incarnation or policy changed".into(),
        ));
    }
    Ok(())
}

#[cfg(feature = "iggy")]
struct PendingIggyDelivery {
    partition: u32,
    offset: u64,
    ack_token: String,
}

#[cfg(feature = "iggy")]
impl PendingIggyDelivery {
    fn new(stream: &str, topic: &str, partition: u32, offset: u64) -> Self {
        let ack_token =
            ConnectorAckToken::iggy_sdk(stream, topic, partition, offset, uuid::Uuid::new_v4())
                .encode();
        Self {
            partition,
            offset,
            ack_token,
        }
    }

    fn acknowledged_position(&self, ack_token: &str) -> Result<(u32, u64), ConnectorError> {
        if ack_token != self.ack_token {
            return Err(ConnectorError::Config(
                "ack token does not match the outstanding Iggy consumer-group delivery".to_string(),
            ));
        }
        Ok((self.partition, self.offset))
    }
}

#[cfg(feature = "iggy")]
#[async_trait]
impl ConsumerCursor for ExternalConsumerGroupCursor {
    async fn receive(&mut self) -> Result<Option<SubscriberMessage>, ConnectorError> {
        if self.pending.is_some() {
            return Err(ConnectorError::Receive(
                "acknowledge the outstanding consumer-group delivery before receiving another"
                    .to_string(),
            ));
        }

        if self.invalidated {
            return Err(ConnectorError::Topology(
                "Iggy consumer cursor lost subscription admission; reopen after reconciliation"
                    .into(),
            ));
        }
        let received = match self.consumer.next().await {
            Some(Ok(message)) => message,
            Some(Err(error)) => return Err(ConnectorError::Receive(error.to_string())),
            None => return Ok(None),
        };
        // Do not expose polled bytes to an owner if the broker's admitted
        // topic, partition or group identity changed while this cursor was open.
        self.verify_subscription().await?;
        // `current_offset` tracks the cursor's polling state. Commit the
        // message header offset instead, because that is the exact delivery
        // acknowledged by this cursor.
        let offset = received.message.header.offset;
        let partition = connector_partition_number(received.partition_id).ok_or_else(|| {
            ConnectorError::Receive("invalid Iggy broker partition ID".to_owned())
        })?;
        let pending = PendingIggyDelivery::new(&self.stream, &self.topic, partition, offset);
        let message = SubscriberMessage::new(
            received.message.payload.to_vec(),
            SubscriberMessageMetadata::new(&self.stream, &self.topic, partition)
                .with_offset(offset)
                .with_ack_token(pending.ack_token.clone()),
        );
        self.pending = Some((pending, received.checkpoint()));
        Ok(Some(message))
    }

    async fn acknowledge(&mut self, ack_token: &str) -> Result<(), ConnectorError> {
        let (pending, checkpoint) = self.pending.as_ref().ok_or_else(|| {
            ConnectorError::Config("consumer-group cursor has no outstanding delivery".to_string())
        })?;
        let (partition, offset) = pending.acknowledged_position(ack_token)?;
        let checkpoint = *checkpoint;
        let broker_partition = broker_partition_id(partition).ok_or_else(|| {
            ConnectorError::Receive("invalid connector partition number".to_owned())
        })?;
        self.verify_subscription().await?;
        self.consumer
            .commit(checkpoint)
            .await
            .map_err(|error: IggyError| ConnectorError::Receive(error.to_string()))?;
        if self
            .consumer
            .get_last_stored_offset(broker_partition)
            .is_none_or(|stored| stored < offset)
        {
            return Err(ConnectorError::Receive(
                "Iggy did not confirm the delivered checkpoint for this cursor".into(),
            ));
        }
        self.pending = None;
        Ok(())
    }

    async fn shutdown(&mut self) -> Result<(), ConnectorError> {
        self.pending = None;
        self.consumer.shutdown().await.map_err(ConnectorError::from)
    }
}

/// External message subscriber implementation
#[derive(Debug)]
pub struct ExternalMessageSubscriber {
    stream: String,
    topic: String,
    partition: u32,
}

impl ExternalMessageSubscriber {
    pub fn new(stream: String, topic: String, partition: u32) -> Self {
        Self {
            stream,
            topic,
            partition,
        }
    }

    #[cfg(test)]
    fn metadata_for_offset(&self, offset: u64) -> SubscriberMessageMetadata {
        SubscriberMessageMetadata::new(&self.stream, &self.topic, self.partition)
            .with_offset(offset)
            .with_simulated_ack_token("external", offset)
    }
}

#[async_trait]
impl MessageSubscriber for ExternalMessageSubscriber {
    async fn recv(&mut self) -> Result<Option<Vec<u8>>, ConnectorError> {
        Ok(None)
    }

    async fn recv_with_metadata(&mut self) -> Result<Option<SubscriberMessage>, ConnectorError> {
        Ok(None)
    }

    async fn ack(&mut self, ack_token: &str) -> Result<(), ConnectorError> {
        let token = ConnectorAckToken::decode(ack_token)?;
        if !token.matches_scope(&self.stream, &self.topic, self.partition) {
            return Err(ConnectorError::Config(
                "ack token scope does not match external subscriber".to_string(),
            ));
        }
        tracing::debug!(
            mode = "external",
            stream = %self.stream,
            topic = %self.topic,
            partition = self.partition,
            ack_token = %ack_token,
            "Acknowledged connector message"
        );
        Ok(())
    }
}

// ============================================================================
// BundledConnector - manages a native Iggy server process
// ============================================================================

// Serialize native startup across this process, including the interval between
// port preflight and the child binding its listener.
#[cfg(all(feature = "iggy", not(target_os = "windows")))]
static BUNDLED_STARTUP: Mutex<()> = Mutex::const_new(());

/// A durable single-node Iggy deployment managed by the host application.
///
/// The server itself remains a separate native process. This connector owns
/// only its lifecycle and delegates all broker I/O to `ExternalConnector`, so
/// bundled and external deployments share the same real SDK behaviour.
#[derive(Debug)]
pub struct BundledConnector {
    lifecycle: Mutex<()>,
    admitted: AtomicBool,
    external: ExternalConnector,
    child: Arc<Mutex<Option<Child>>>,
    config: Arc<RwLock<Option<BundledConnectorConfig>>>,
}

impl Default for BundledConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl BundledConnector {
    /// Creates a connector that starts one configured native Iggy server.
    pub fn new() -> Self {
        Self {
            lifecycle: Mutex::new(()),
            admitted: AtomicBool::new(false),
            external: ExternalConnector::new(),
            child: Arc::new(Mutex::new(None)),
            config: Arc::new(RwLock::new(None)),
        }
    }

    fn require_admitted(&self) -> Result<(), ConnectorError> {
        if self.admitted.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(ConnectorError::NotConnected)
        }
    }

    #[cfg(any(test, feature = "iggy"))]
    fn bundled_address(config: &ConnectorConfig) -> Result<String, ConnectorError> {
        if config.external.protocol != "tcp" {
            return Err(ConnectorError::Config(
                "bundled Iggy mode requires the tcp protocol".to_string(),
            ));
        }
        if config.external.tls_enabled {
            return Err(ConnectorError::Config(
                "bundled Iggy mode uses a loopback plaintext TCP connection; configure TLS with external mode"
                    .to_string(),
            ));
        }
        if config.external.addresses.len() != 1 {
            return Err(ConnectorError::Config(
                "bundled Iggy mode requires exactly one loopback external address".to_string(),
            ));
        }

        let address = &config.external.addresses[0];
        let (host, port) = address.rsplit_once(':').ok_or_else(|| {
            ConnectorError::Config("bundled Iggy address must be host:port".to_string())
        })?;
        let host = host.trim_matches(['[', ']']);
        let port: u16 = port.parse().map_err(|_| {
            ConnectorError::Config("bundled Iggy address has an invalid port".to_string())
        })?;

        if !matches!(host, "127.0.0.1" | "localhost" | "::1") || port != config.bundled.tcp_port {
            return Err(ConnectorError::Config(format!(
                "bundled Iggy address must be a loopback address on TCP port {}",
                config.bundled.tcp_port
            )));
        }

        if port == 0 {
            return Err(ConnectorError::Config(
                "bundled Iggy requires a nonzero TCP port".into(),
            ));
        }

        // The native child binds IPv4 only. Never let localhost resolution or
        // an IPv6 loopback service select a different process.
        Ok(format!("127.0.0.1:{port}"))
    }

    #[cfg(all(feature = "iggy", not(target_os = "windows")))]
    fn require_free_native_ports(config: &ConnectorConfig) -> Result<(), ConnectorError> {
        let tcp = config.bundled.tcp_port;
        let http = config.bundled.http_port;
        if tcp == 0 || (http != 0 && tcp == http) {
            return Err(ConnectorError::Config(
                "bundled Iggy ports must be nonzero and distinct when enabled".into(),
            ));
        }
        // Binding instead of probing a connection also rejects listeners that
        // accept no connections, and avoids sending credentials to an unrelated
        // server. Hold both reservations until the preflight completes.
        let _tcp = std::net::TcpListener::bind(("127.0.0.1", tcp)).map_err(|error| {
            ConnectorError::Config(format!(
                "bundled Iggy TCP port {tcp} is unavailable: {error}"
            ))
        })?;
        let _http = if http != 0 {
            Some(
                std::net::TcpListener::bind(("127.0.0.1", http)).map_err(|error| {
                    ConnectorError::Config(format!(
                        "bundled Iggy HTTP port {http} is unavailable: {error}"
                    ))
                })?,
            )
        } else {
            None
        };
        Ok(())
    }

    #[cfg(all(feature = "iggy", not(target_os = "windows")))]
    fn start_process(config: &ConnectorConfig) -> Result<Child, ConnectorError> {
        if config.bundled.executable.trim().is_empty() {
            return Err(ConnectorError::Config(
                "bundled Iggy executable must not be empty".to_string(),
            ));
        }
        if config.external.username.trim().is_empty() || config.external.password.is_empty() {
            return Err(ConnectorError::Config(
                "bundled Iggy mode requires non-empty root credentials".to_string(),
            ));
        }

        let data_dir = Path::new(&config.bundled.data_dir);
        std::fs::create_dir_all(data_dir).map_err(|error| {
            ConnectorError::Config(format!(
                "failed to create bundled Iggy data directory: {error}"
            ))
        })?;
        let data_dir = std::fs::canonicalize(data_dir).map_err(|error| {
            ConnectorError::Config(format!(
                "failed to resolve bundled Iggy data directory: {error}"
            ))
        })?;

        let mut command = Command::new(&config.bundled.executable);
        command
            .args(&config.bundled.arguments)
            .current_dir(&data_dir)
            .kill_on_drop(true)
            .envs(&config.bundled.environment)
            .env_remove("IGGY_SYSTEM_PATH")
            .env("IGGY_PATH", &data_dir)
            .env("IGGY_TCP_ENABLED", "true")
            .env(
                "IGGY_TCP_ADDRESS",
                format!("127.0.0.1:{}", config.bundled.tcp_port),
            )
            .env("IGGY_ROOT_USERNAME", &config.external.username)
            .env("IGGY_ROOT_PASSWORD", &config.external.password);

        if config.bundled.http_port == 0 {
            command.env("IGGY_HTTP_ENABLED", "false");
        } else {
            command.env("IGGY_HTTP_ENABLED", "true").env(
                "IGGY_HTTP_ADDRESS",
                format!("127.0.0.1:{}", config.bundled.http_port),
            );
        }

        command.spawn().map_err(|error| {
            ConnectorError::Connection(format!(
                "failed to start bundled Iggy executable '{}': {error}",
                config.bundled.executable
            ))
        })
    }

    async fn stop_child(&self, shutdown_timeout_ms: u64) -> Result<(), ConnectorError> {
        let Some(mut child) = self.child.lock().await.take() else {
            return Ok(());
        };

        let pid = child.id();
        if let Err(error) = child.start_kill() {
            tracing::warn!(?pid, %error, "Failed to send kill signal to bundled Iggy child process");
        }
        match timeout(Duration::from_millis(shutdown_timeout_ms), child.wait()).await {
            Ok(Ok(status)) => {
                tracing::info!(
                    ?pid,
                    ?status,
                    mode = "bundled",
                    "Bundled Iggy process stopped"
                );
                Ok(())
            }
            Ok(Err(error)) => Err(ConnectorError::Connection(format!(
                "failed to wait for bundled Iggy process: {error}"
            ))),
            Err(_) => {
                // Child::kill().await itself waits for exit and may not
                // complete within the configured deadline. Make the fallback
                // wait explicitly bounded; kill_on_drop remains the final
                // best-effort safeguard if the process cannot be reaped.
                child.start_kill().map_err(|error| {
                    ConnectorError::Timeout(format!(
                        "bundled Iggy process did not stop and could not be terminated: {error}"
                    ))
                })?;
                let message = match timeout(Duration::from_secs(1), child.wait()).await {
                    Ok(Ok(_)) => "bundled Iggy process did not stop within the configured timeout"
                        .to_string(),
                    Ok(Err(error)) => {
                        format!("bundled Iggy process could not be reaped after kill: {error}")
                    }
                    Err(_) => "bundled Iggy process exit was not confirmed after kill".to_string(),
                };
                Err(ConnectorError::Timeout(message))
            }
        }
    }

    #[cfg(all(feature = "iggy", not(target_os = "windows")))]
    async fn running_child_pid(&self) -> Result<u32, ConnectorError> {
        let mut child = self.child.lock().await;
        let child = child.as_mut().ok_or(ConnectorError::NotConnected)?;
        if let Some(status) = child
            .try_wait()
            .map_err(|error| ConnectorError::Connection(error.to_string()))?
        {
            return Err(ConnectorError::Connection(format!(
                "bundled Iggy process exited before readiness with status {status}"
            )));
        }
        child.id().ok_or(ConnectorError::NotConnected)
    }

    // On Linux a positive TCP probe is insufficient: the native child must
    // actually own the listening socket. Inspect only its own descriptor
    // table and namespace's IPv4 listener table; never signal another process.
    #[cfg(all(feature = "iggy", target_os = "linux"))]
    fn owns_native_listener(pid: u32, port: u16) -> Result<bool, ConnectorError> {
        let table = std::fs::read_to_string(format!("/proc/{pid}/net/tcp")).map_err(|_| {
            ConnectorError::Connection(
                "bundled Iggy listener identity could not be inspected".into(),
            )
        })?;
        let loopback = format!("{:08X}", u32::from_ne_bytes([127, 0, 0, 1]));
        let mut listener_inodes = Vec::new();
        for line in table.lines().skip(1) {
            let fields: Vec<_> = line.split_ascii_whitespace().collect();
            if fields.len() < 10 || fields[3] != "0A" {
                continue;
            }
            let Some((address, encoded_port)) = fields[1].rsplit_once(':') else {
                continue;
            };
            if (address == loopback || address == "00000000")
                && u16::from_str_radix(encoded_port, 16).ok() == Some(port)
            {
                listener_inodes.push((address, fields[9]));
            }
        }
        if listener_inodes.is_empty() {
            return Ok(false);
        }
        // Every matching listener must bind the exact IPv4 loopback endpoint
        // and belong to the managed child. Multiple sockets owned by the
        // same server are fine; mixed ownership and wildcard binds are not.
        if listener_inodes
            .iter()
            .any(|(address, _)| *address != loopback)
        {
            return Err(ConnectorError::Connection(
                "bundled Iggy listener identity is ambiguous".into(),
            ));
        }
        let mut expected: std::collections::BTreeSet<_> = listener_inodes
            .into_iter()
            .map(|(_, inode)| std::path::PathBuf::from(format!("socket:[{inode}]")))
            .collect();
        let entries = std::fs::read_dir(format!("/proc/{pid}/fd")).map_err(|_| {
            ConnectorError::Connection(
                "bundled Iggy process descriptors could not be inspected".into(),
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|_| {
                ConnectorError::Connection(
                    "bundled Iggy process descriptors could not be inspected".into(),
                )
            })?;
            match std::fs::read_link(entry.path()) {
                Ok(target) => {
                    expected.remove(&target);
                    if expected.is_empty() {
                        return Ok(true);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    return Err(ConnectorError::Connection(
                        "bundled Iggy process descriptor identity could not be inspected".into(),
                    ));
                }
            }
        }
        Err(ConnectorError::Connection(
            "bundled Iggy TCP listener belongs to a different process".into(),
        ))
    }

    #[cfg(all(feature = "iggy", not(target_os = "windows")))]
    async fn native_listener_ready(&self, port: u16) -> Result<bool, ConnectorError> {
        let pid = self.running_child_pid().await?;
        #[cfg(target_os = "linux")]
        {
            Self::owns_native_listener(pid, port)
        }
        #[cfg(not(target_os = "linux"))]
        {
            // Other platforms retain the port preflight and child-liveness
            // fences. No portable socket-to-process identity proof is available.
            let _ = (pid, port);
            Ok(true)
        }
    }

    async fn shutdown_locked(&self) -> Result<(), ConnectorError> {
        self.admitted.store(false, Ordering::Release);
        let remote_result = self.external.shutdown().await;
        let shutdown_timeout_ms = self
            .config
            .write()
            .await
            .take()
            .map(|config| config.shutdown_timeout_ms)
            .unwrap_or_else(default_shutdown_timeout_ms);
        let process_result = self.stop_child(shutdown_timeout_ms).await;
        remote_result.and(process_result)
    }

    #[cfg(all(feature = "iggy", not(target_os = "windows")))]
    async fn wait_until_ready(
        &self,
        config: &ConnectorConfig,
        address: &str,
    ) -> Result<(), ConnectorError> {
        let deadline =
            tokio::time::Instant::now() + Duration::from_millis(config.bundled.startup_timeout_ms);
        let mut last_error = None;

        loop {
            if self.native_listener_ready(config.bundled.tcp_port).await?
                && TcpStream::connect(address).await.is_ok()
            {
                match self.external.connect(config).await {
                    Ok(()) => {
                        if !self.native_listener_ready(config.bundled.tcp_port).await? {
                            return Err(ConnectorError::Connection(
                                "bundled Iggy listener disappeared during connection".into(),
                            ));
                        }
                        return Ok(());
                    }
                    Err(error) => last_error = Some(error),
                }
            }

            if tokio::time::Instant::now() >= deadline {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }

        Err(ConnectorError::Timeout(format!(
            "bundled Iggy was not ready at {address} within {} ms{}",
            config.bundled.startup_timeout_ms,
            last_error
                .map(|error| format!("; last connection error: {error}"))
                .unwrap_or_default()
        )))
    }
}

#[async_trait]
impl IggyConnector for BundledConnector {
    async fn connect(&self, config: &ConnectorConfig) -> Result<(), ConnectorError> {
        #[cfg(target_os = "windows")]
        {
            let _ = config;
            return Err(ConnectorError::Config(
                "bundled Iggy mode is unavailable on Windows because upstream iggy-server does not support Windows; use external mode with an Iggy host on a supported platform"
                    .to_string(),
            ));
        }

        #[cfg(all(not(target_os = "windows"), not(feature = "iggy")))]
        {
            let _ = config;
            return Err(ConnectorError::Config(
                "bundled Iggy mode requires the `iggy` connector feature".to_string(),
            ));
        }

        #[cfg(all(not(target_os = "windows"), feature = "iggy"))]
        {
            let address = Self::bundled_address(config)?;
            let _lifecycle = self.lifecycle.lock().await;
            let _startup = BUNDLED_STARTUP.lock().await;
            if self.child.lock().await.is_some() {
                return Err(ConnectorError::Config(
                    "bundled Iggy connector is already managing a process".to_string(),
                ));
            }

            Self::require_free_native_ports(config)?;
            let mut effective_config = config.clone();
            effective_config.external.addresses = vec![address.clone()];
            let child = Self::start_process(&effective_config)?;
            let pid = child.id();
            *self.child.lock().await = Some(child);
            *self.config.write().await = Some(config.bundled.clone());

            let readiness = timeout(
                Duration::from_millis(config.bundled.startup_timeout_ms),
                self.wait_until_ready(&effective_config, &address),
            )
            .await
            .unwrap_or_else(|_| {
                Err(ConnectorError::Timeout(format!(
                    "bundled Iggy readiness exceeded {} ms",
                    config.bundled.startup_timeout_ms,
                )))
            });
            if let Err(error) = readiness {
                // Shutdown both the SDK client and tracked child. Return
                // incomplete cleanup as typed evidence, not a log only.
                return Err(compensate_failed_connect(error, self.shutdown_locked()).await);
            }

            self.admitted.store(true, Ordering::Release);
            tracing::info!(
                ?pid,
                mode = "bundled",
                address = %address,
                data_dir = %config.bundled.data_dir,
                "Bundled Iggy connector initialized"
            );
            Ok(())
        }
    }

    fn is_connected(&self) -> bool {
        self.admitted.load(Ordering::Acquire) && self.external.is_connected()
    }

    async fn publish(&self, request: PublishRequest) -> Result<(), ConnectorError> {
        self.require_admitted()?;
        self.external.publish(request).await
    }

    async fn subscribe(
        &self,
        stream: &str,
        topic: &str,
        partition: u32,
    ) -> Result<Box<dyn MessageSubscriber>, ConnectorError> {
        self.require_admitted()?;
        self.external.subscribe(stream, topic, partition).await
    }

    async fn open_consumer_group(
        &self,
        stream: &str,
        topic: &str,
        group_name: &str,
    ) -> Result<Box<dyn ConsumerCursor>, ConnectorError> {
        self.require_admitted()?;
        self.external
            .open_consumer_group(stream, topic, group_name)
            .await
    }

    async fn ensure_topology(
        &self,
        stream: &str,
        topics: &[&str],
        partitions: u32,
        replication_factor: u8,
    ) -> Result<(), ConnectorError> {
        self.require_admitted()?;
        self.external
            .ensure_topology(stream, topics, partitions, replication_factor)
            .await
    }

    async fn verify_topology_identity(&self) -> Result<String, ConnectorError> {
        self.require_admitted()?;
        self.external.verify_topology_identity().await
    }

    async fn committed_group_offsets(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<BTreeMap<u32, u64>, ConnectorError> {
        self.require_admitted()?;
        self.external
            .committed_group_offsets(stream, topic, group)
            .await
    }

    async fn capture_group_boundary(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<ConsumerGroupBoundary, ConnectorError> {
        self.require_admitted()?;
        self.external
            .capture_group_boundary(stream, topic, group)
            .await
    }

    async fn observe_drain_group(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<ConsumerGroupBoundary, ConnectorError> {
        self.require_admitted()?;
        self.external
            .observe_drain_group(stream, topic, group)
            .await
    }

    async fn verify_paused_group_drain(
        &self,
        stream: &str,
        topic: &str,
        group: &str,
    ) -> Result<ConsumerGroupBoundary, ConnectorError> {
        self.require_admitted()?;
        self.external
            .verify_paused_group_drain(stream, topic, group)
            .await
    }

    async fn list_groups(
        &self,
        stream: &str,
        topic: &str,
    ) -> Result<BTreeMap<String, u32>, ConnectorError> {
        self.require_admitted()?;
        self.external.list_groups(stream, topic).await
    }

    async fn initialize_group_boundary(
        &self,
        boundary: &ConsumerGroupBoundary,
    ) -> Result<(), ConnectorError> {
        self.require_admitted()?;
        self.external.initialize_group_boundary(boundary).await
    }

    async fn verify_initialized_group_boundary(
        &self,
        boundary: &ConsumerGroupBoundary,
    ) -> Result<(), ConnectorError> {
        self.require_admitted()?;
        self.external
            .verify_initialized_group_boundary(boundary)
            .await
    }

    async fn shutdown(&self) -> Result<(), ConnectorError> {
        let _lifecycle = self.lifecycle.lock().await;
        self.shutdown_locked().await
    }
}

// ============================================================================
// Helper functions
// ============================================================================

/// Validate a component interpolated into Iggy's SDK connection-string parser.
///
/// The SDK parser does not URL-decode values. Reject its structural delimiters
/// instead of generating a string that authenticates with unintended values.
fn validate_connection_string_component(
    value: &str,
    field: &str,
    forbidden: &[char],
) -> Result<(), ConnectorError> {
    if let Some(delimiter) = value
        .chars()
        .find(|character| forbidden.contains(character))
    {
        return Err(ConnectorError::Config(format!(
            "Iggy {field} contains unsupported connection-string delimiter '{delimiter}'"
        )));
    }

    Ok(())
}

/// Iggy SDK 0.11 addresses partitions from zero. RusToK receipts and tokens use
/// one-based partition numbers to keep their existing durable identity.
pub fn broker_partition_id(connector_number: u32) -> Option<u32> {
    connector_number.checked_sub(1)
}

pub fn connector_partition_number(broker_id: u32) -> Option<u32> {
    broker_id.checked_add(1)
}

/// Actual routing algorithm, included in the delivery identity rather than
/// an artificial route revision.
pub const TENANT_PARTITION_ALGORITHM: &str = "siphash13-zero-utf8-ff-mod";

/// Stable zero-based partition index. SipHash-1-3 with zero keys over
/// UTF-8 bytes followed by 0xff preserves the historical Rust str hashing
/// mapping on toolchains using that encoding. Do not use Hash/DefaultHasher:
/// neither the standard-library algorithm nor its encoding is a wire contract.
pub fn tenant_partition_index(key: &str, partitions: u32) -> Option<u32> {
    use std::hash::Hasher;
    if partitions == 0 {
        return None;
    }
    let mut hasher = siphasher::sip::SipHasher13::new_with_keys(0, 0);
    hasher.write(key.as_bytes());
    hasher.write(&[0xff]);
    Some((hasher.finish() % u64::from(partitions)) as u32)
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn failed_connect_preserves_primary_and_compensation_error() {
        for failed in [false, true] {
            let error = compensate_failed_connect(
                ConnectorError::Connection("readiness refused".into()),
                async {
                    if failed {
                        Err(ConnectorError::Timeout("process exit unconfirmed".into()))
                    } else {
                        Ok(())
                    }
                },
            )
            .await;
            match error {
                ConnectorError::ConnectCleanup { primary, cleanup } if failed => {
                    assert!(primary.to_string().contains("readiness refused"));
                    assert!(cleanup.to_string().contains("exit unconfirmed"));
                }
                ConnectorError::Connection(message) if !failed => {
                    assert!(message.contains("readiness refused"))
                }
                other => panic!("unexpected connect failure: {other:?}"),
            }
        }
    }

    #[cfg(all(feature = "iggy", unix))]
    #[tokio::test]
    async fn bundled_startup_refuses_existing_tcp_or_http_listener_before_spawn() {
        let tcp_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp_port = tcp_listener.local_addr().unwrap().port();
        let http_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let http_port = http_listener.local_addr().unwrap().port();
        let connector = BundledConnector::new();
        let mut config = ConnectorConfig {
            mode: ConnectorMode::Bundled,
            bundled: BundledConnectorConfig {
                executable: "/nonexistent-rustok-bundled-test".into(),
                tcp_port,
                http_port: 0,
                ..Default::default()
            },
            external: ExternalConnectorConfig {
                addresses: vec![format!("localhost:{tcp_port}")],
                ..Default::default()
            },
            ..Default::default()
        };
        let err = connector.connect(&config).await.unwrap_err();
        assert!(
            matches!(err, ConnectorError::Config(message) if message.contains("TCP port") && message.contains("unavailable"))
        );
        assert!(connector.child.lock().await.is_none());
        assert!(connector.config.read().await.is_none());
        assert!(!connector.is_connected());
        drop(tcp_listener);
        config.bundled.http_port = http_port;
        let err = connector.connect(&config).await.unwrap_err();
        assert!(
            matches!(err, ConnectorError::Config(message) if message.contains("HTTP port") && message.contains("unavailable"))
        );
        assert!(connector.child.lock().await.is_none());
        assert!(connector.config.read().await.is_none());
        assert!(!connector.is_connected());
        drop(http_listener);
    }

    #[cfg(all(feature = "iggy", target_os = "linux"))]
    #[tokio::test]
    async fn bundled_listener_identity_distinguishes_own_socket_from_unrelated_process() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(BundledConnector::owns_native_listener(std::process::id(), port).unwrap());
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exec sleep 10"])
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let child_pid = child.id().unwrap();
        let observed = BundledConnector::owns_native_listener(child_pid, port);
        child.kill().await.unwrap();
        assert!(
            matches!(observed, Err(ConnectorError::Connection(message)) if message.contains("different process"))
        );
        drop(listener);
    }

    #[cfg(all(feature = "iggy", unix))]
    #[tokio::test]
    async fn bundled_connector_does_not_publish_unadmitted_sdk_connection() {
        let connector = BundledConnector::new();
        *connector.external.connected.write().await = true;
        assert!(!connector.is_connected());
        assert!(matches!(
            connector
                .publish(PublishRequest::simple("key", vec![1], "id"))
                .await,
            Err(ConnectorError::NotConnected)
        ));
        assert!(matches!(
            connector.list_groups("stream", "topic").await,
            Err(ConnectorError::NotConnected)
        ));
        connector.shutdown().await.unwrap();
    }

    #[cfg(all(feature = "iggy", unix))]
    #[tokio::test]
    async fn bundled_readiness_failure_reaps_the_managed_child() {
        // A deterministic native executable that exits immediately, without
        // requiring a broker or credentials on the CI host.
        let dir =
            std::env::temp_dir().join(format!("rustok-iggy-startup-{}", uuid::Uuid::new_v4()));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // Release the unused port before startup; the child exits without
        // binding it, exercising the post-spawn compensation path.
        drop(listener);
        let mut config = ConnectorConfig::default();
        config.mode = ConnectorMode::Bundled;
        config.bundled.executable = "/bin/sh".into();
        config.bundled.arguments = vec![
            "-c".into(),
            "printf started > process-started; exit 1".into(),
        ];
        config.bundled.data_dir = dir.to_string_lossy().into_owned();
        config.bundled.tcp_port = port;
        config.bundled.http_port = 0;
        config.bundled.startup_timeout_ms = 1000;
        config.bundled.shutdown_timeout_ms = 1000;
        config.external.addresses = vec![format!("127.0.0.1:{port}")];
        config.external.username = "test".into();
        config.external.password = "test".into();
        config.external.tls_enabled = false;
        config.external.protocol = "tcp".into();
        let connector = BundledConnector::new();
        let error = connector.connect(&config).await.unwrap_err();
        assert!(!matches!(error, ConnectorError::ConnectCleanup { .. }));
        assert_eq!(
            std::fs::read_to_string(dir.join("process-started")).unwrap(),
            "started"
        );
        assert!(connector.child.lock().await.is_none());
        assert!(connector.config.read().await.is_none());
        assert!(!connector.is_connected());
        connector.shutdown().await.unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn connector_config_debug_redacts_bundled_and_external_credentials() {
        let mut config = ConnectorConfig::default();
        config.external.addresses =
            vec!["broker-user:broker-password@broker.example:8090".to_string()];
        config.external.username = "external-user-secret".to_string();
        config.external.password = "external-password-secret".to_string();
        config
            .bundled
            .arguments
            .push("--token=bundled-argument-secret".to_string());
        config.bundled.environment.insert(
            "PRIVATE_ENV".to_string(),
            "bundled-environment-secret".to_string(),
        );

        let debug = format!("{config:?}");
        for secret in [
            "broker-user",
            "broker-password",
            "external-user-secret",
            "external-password-secret",
            "bundled-argument-secret",
            "bundled-environment-secret",
        ] {
            assert!(
                !debug.contains(secret),
                "Debug output leaked {secret}: {debug}"
            );
        }
    }

    #[test]
    fn acknowledgement_debug_output_keeps_opaque_tokens_redacted() {
        let metadata = SubscriberMessageMetadata::new("stream", "topic", 1)
            .with_ack_token("opaque-ack-secret");
        let metadata_debug = format!("{metadata:?}");
        assert!(!metadata_debug.contains("opaque-ack-secret"));

        let delivery_nonce = uuid::Uuid::new_v4();
        let token = ConnectorAckToken::IggySdk {
            stream: "stream".to_string(),
            topic: "topic".to_string(),
            partition: 1,
            offset: 42,
            delivery_nonce,
        };
        let token_debug = format!("{token:?}");
        assert!(!token_debug.contains(&delivery_nonce.to_string()));
    }

    #[test]
    fn topic_topology_options_reject_ambiguous_zero_values() {
        let mut options = TopicTopologyOptions::default();
        assert!(options.validate().is_ok());

        options.message_expiry_micros = Some(0);
        assert!(options.validate().is_err());

        options.message_expiry_micros = None;
        options.max_topic_size_bytes = Some(0);
        assert!(options.validate().is_err());
    }

    #[test]
    fn topic_incarnation_is_order_independent_but_detects_recreation_and_resize() {
        let original = TopicIncarnation::new(1, 100, vec![(1, 101), (0, 100)], 2).unwrap();
        assert_eq!(
            original,
            TopicIncarnation::new(1, 100, vec![(0, 100), (1, 101)], 2).unwrap()
        );
        assert_ne!(
            original,
            TopicIncarnation::new(1, 200, vec![(0, 100), (1, 101)], 2).unwrap()
        );
        assert_ne!(
            original,
            TopicIncarnation::new(1, 100, vec![(0, 100), (1, 201)], 2).unwrap()
        );
        assert!(TopicIncarnation::new(1, 100, vec![(0, 100)], 2).is_err());
        assert!(TopicIncarnation::new(1, 100, vec![(0, 100), (0, 101)], 2).is_err());
        let mut changed_policy = original.clone();
        changed_policy.policy_fingerprint = "different-policy".to_string();
        assert_ne!(original, changed_policy);
    }

    #[test]
    fn recovered_subscription_cannot_replace_a_pinned_physical_group() {
        let mut groups = BTreeMap::new();
        let key = ("stream".into(), "topic".into(), "group".into());
        pin_consumer_group(&mut groups, key.clone(), 7).unwrap();
        pin_consumer_group(&mut groups, key.clone(), 7).unwrap();
        assert!(pin_consumer_group(&mut groups, key.clone(), 8).is_err());
        assert_eq!(groups.get(&key), Some(&7));
        assert!(require_joined_group(groups.get(&key).copied(), None).is_err());
        pin_consumer_group(
            &mut groups,
            ("stream".into(), "other".into(), "group".into()),
            8,
        )
        .unwrap();
    }

    #[test]
    fn cursor_join_requires_existing_group_identity_and_confirmed_membership_target() {
        assert!(require_joined_group(None, Some(7)).is_ok());
        assert!(require_joined_group(Some(7), Some(7)).is_ok());
        for (previous, joined) in [(None, None), (Some(7), None), (Some(7), Some(8))] {
            assert!(matches!(
                require_joined_group(previous, joined),
                Err(ConnectorError::Topology(_))
            ));
        }
    }

    #[test]
    fn consumer_topic_admission_rejects_recreation_and_policy_drift() {
        let expected = TopicIncarnation::new(1, 100, vec![(0, 101)], 1).unwrap();
        assert!(require_consumer_topic(&expected, &expected).is_ok());
        for observed in [
            TopicIncarnation::new(2, 100, vec![(0, 101)], 1).unwrap(),
            TopicIncarnation::new(1, 200, vec![(0, 101)], 1).unwrap(),
            TopicIncarnation::new(1, 100, vec![(0, 201)], 1).unwrap(),
            TopicIncarnation {
                policy_fingerprint: "changed".into(),
                ..expected.clone()
            },
        ] {
            assert!(matches!(
                require_consumer_topic(&expected, &observed),
                Err(ConnectorError::Topology(_))
            ));
        }
    }

    #[test]
    fn tenant_partition_routing_matches_fixed_wire_vectors() {
        for (key, count, expected) in [
            ("", 8, 7),
            ("tenant-123", 8, 5),
            ("tenant-123", 7, 0),
            ("tenant-123", 32, 29),
            ("tenant-456", 8, 7),
            ("550e8400-e29b-41d4-a716-446655440000", 8, 3),
            ("00000000-0000-0000-0000-000000000000", 8, 1),
            ("é", 8, 3),
        ] {
            assert_eq!(tenant_partition_index(key, count), Some(expected));
            assert_eq!(connector_partition_number(expected), Some(expected + 1));
            assert_eq!(broker_partition_id(expected + 1), Some(expected));
        }
        assert_eq!(tenant_partition_index("tenant", 0), None);
        assert_eq!(tenant_partition_index("tenant", 1), Some(0));
    }

    #[test]
    fn test_partition_in_range() {
        for i in 0..1000 {
            let key = format!("tenant-{}", i);
            let partition = tenant_partition_index(&key, 8).unwrap();
            assert!(partition < 8, "Partition {} out of range", partition);
        }
    }

    #[test]
    fn test_connector_mode_display() {
        assert_eq!(ConnectorMode::Bundled.to_string(), "bundled");
        assert_eq!(ConnectorMode::External.to_string(), "external");
    }

    #[test]
    fn test_connector_mode_serialization() {
        let bundled = ConnectorMode::Bundled;
        let external = ConnectorMode::External;

        assert_eq!(serde_json::to_string(&bundled).unwrap(), "\"bundled\"");
        assert_eq!(serde_json::to_string(&external).unwrap(), "\"external\"");

        assert_eq!(
            serde_json::from_str::<ConnectorMode>("\"bundled\"").unwrap(),
            ConnectorMode::Bundled
        );
        assert_eq!(
            serde_json::from_str::<ConnectorMode>("\"external\"").unwrap(),
            ConnectorMode::External
        );
    }

    #[test]
    fn test_publish_request() {
        let request = PublishRequest::new("stream1", "topic1", "key1", vec![1, 2, 3], "event1");

        assert_eq!(request.stream, "stream1");
        assert_eq!(request.topic, "topic1");
        assert_eq!(request.partition_key, "key1");
        assert_eq!(request.payload, vec![1, 2, 3]);
        assert_eq!(request.event_id, "event1");
    }

    #[test]
    fn publication_identity_is_stable_nonzero_and_preserves_canonical_uuid() {
        let id = uuid::Uuid::from_u128(42);
        let request = PublishRequest::simple("tenant", vec![1], id.to_string());
        assert_eq!(request.broker_message_id().unwrap(), 42);
        assert_eq!(request.clone().broker_message_id().unwrap(), 42);
        let retry = PublishRequest::simple("tenant", vec![1], format!("retry-1-{id}"));
        let next = PublishRequest::simple("tenant", vec![1], format!("retry-2-{id}"));
        assert_eq!(
            retry.broker_message_id().unwrap(),
            retry.clone().broker_message_id().unwrap()
        );
        assert_ne!(retry.broker_message_id().unwrap(), 42);
        assert_ne!(
            retry.broker_message_id().unwrap(),
            next.broker_message_id().unwrap()
        );
        assert!(
            PublishRequest::simple("tenant", vec![1], uuid::Uuid::nil().to_string())
                .broker_message_id()
                .is_err()
        );
        assert!(
            PublishRequest::simple("tenant", vec![1], " ")
                .broker_message_id()
                .is_err()
        );
    }

    #[cfg(feature = "iggy")]
    #[test]
    fn sdk_message_carries_canonical_header_identity() {
        let request = PublishRequest::simple(
            "tenant",
            vec![1, 2, 3],
            uuid::Uuid::from_u128(42).to_string(),
        );
        let message = iggy::prelude::IggyMessage::builder()
            .id(request.broker_message_id().unwrap())
            .payload(request.payload.into())
            .build()
            .unwrap();
        assert_eq!(message.header.id, 42);
    }

    #[cfg(not(feature = "iggy"))]
    #[tokio::test]
    async fn no_sdk_connection_and_publication_fail_closed() {
        let connector = ExternalConnector::new();
        assert!(
            connector
                .connect(&ConnectorConfig::default())
                .await
                .is_err()
        );
        assert!(!connector.is_connected());
        // Even a falsely marked connection cannot simulate publication.
        *connector.connected.write().await = true;
        assert!(
            connector
                .publish(PublishRequest::simple("tenant", vec![1], "legacy"))
                .await
                .is_err()
        );
    }

    #[test]
    fn test_publish_request_simple() {
        let request = PublishRequest::simple("key1", vec![1, 2, 3], "event1");

        assert_eq!(request.stream, "rustok");
        assert_eq!(request.topic, "domain");
    }

    #[tokio::test]
    async fn test_remote_connector_default() {
        let connector = ExternalConnector::new();
        assert!(!connector.is_connected());
    }

    #[tokio::test]
    async fn test_local_connector_default() {
        let connector = BundledConnector::new();
        assert!(!connector.is_connected());
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn local_connector_explains_the_upstream_windows_constraint() {
        let connector = BundledConnector::new();
        let error = connector
            .connect(&ConnectorConfig::default())
            .await
            .expect_err("upstream iggy-server does not support Windows");

        assert!(matches!(error, ConnectorError::Config(message) if message.contains("Windows")));
    }

    #[tokio::test]
    async fn test_remote_connector_connect() {
        let connector = ExternalConnector::new();
        let config = ConnectorConfig::default();

        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            connector.connect(&config),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(_)
                    | Ok(Ok(()))
                    | Ok(Err(ConnectorError::Connection(_)))
                    | Ok(Err(ConnectorError::Timeout(_)))
                    | Ok(Err(ConnectorError::Config(_)))
            ),
            "unexpected external connect result: {:?}",
            result
        );
        tracing::debug!("Connect result (bounded by timeout): {:?}", result);
    }

    #[test]
    fn test_local_connector_rejects_a_non_loopback_broker_address() {
        let config = ConnectorConfig {
            mode: ConnectorMode::Bundled,
            external: ExternalConnectorConfig {
                addresses: vec!["192.0.2.1:8090".to_string()],
                ..ExternalConnectorConfig::default()
            },
            ..Default::default()
        };

        let result = BundledConnector::bundled_address(&config);
        assert!(matches!(result, Err(ConnectorError::Config(_))));
    }

    #[test]
    fn bundled_mode_requires_matching_loopback_address() {
        let mut config = ConnectorConfig {
            mode: ConnectorMode::Bundled,
            bundled: BundledConnectorConfig {
                tcp_port: 18090,
                ..Default::default()
            },
            external: ExternalConnectorConfig {
                addresses: vec!["127.0.0.1:18090".into()],
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            BundledConnector::bundled_address(&config).unwrap(),
            "127.0.0.1:18090"
        );
        for alias in ["localhost:18090", "[::1]:18090"] {
            config.external.addresses = vec![alias.into()];
            assert_eq!(
                BundledConnector::bundled_address(&config).unwrap(),
                "127.0.0.1:18090"
            );
        }
        for invalid in ["192.0.2.1:18090", "127.0.0.1:18091", "[::1]:18091"] {
            config.external.addresses = vec![invalid.into()];
            assert!(matches!(
                BundledConnector::bundled_address(&config),
                Err(ConnectorError::Config(_))
            ));
        }
        config.external.addresses = vec!["localhost:18090".into(), "127.0.0.1:18090".into()];
        assert!(matches!(
            BundledConnector::bundled_address(&config),
            Err(ConnectorError::Config(_))
        ));
    }

    #[test]
    fn test_local_connector_rejects_tls_or_non_tcp_configuration() {
        let mut config = ConnectorConfig::default();
        config.external.tls_enabled = true;
        assert!(matches!(
            BundledConnector::bundled_address(&config),
            Err(ConnectorError::Config(_))
        ));

        config.external.tls_enabled = false;
        config.external.protocol = "http".to_string();
        assert!(matches!(
            BundledConnector::bundled_address(&config),
            Err(ConnectorError::Config(_))
        ));
    }

    #[tokio::test]
    async fn test_publish_not_connected() {
        let connector = ExternalConnector::new();
        let request = PublishRequest::simple("key1", vec![1, 2, 3], "event1");

        let result = connector.publish(request).await;
        assert!(matches!(result, Err(ConnectorError::NotConnected)));
    }

    #[tokio::test]
    async fn test_remote_subscriber() {
        let mut subscriber =
            ExternalMessageSubscriber::new("stream1".to_string(), "topic1".to_string(), 1);
        let result = subscriber.recv().await;
        assert!(result.is_ok());
    }

    #[test]
    fn test_subscriber_message_metadata_builder() {
        let metadata = SubscriberMessageMetadata::new("stream1", "topic1", 3)
            .with_offset(99)
            .with_ack_token("ack-99");

        assert_eq!(metadata.stream, "stream1");
        assert_eq!(metadata.topic, "topic1");
        assert_eq!(metadata.partition, 3);
        assert_eq!(metadata.offset, Some(99));
        assert_eq!(metadata.ack_token.as_deref(), Some("ack-99"));
        assert_eq!(metadata.message_id, None);
        assert_eq!(metadata.delivery_attempt, None);
    }

    #[test]
    fn test_subscriber_message_metadata_simulated_ack_token_builder() {
        let token =
            SubscriberMessageMetadata::simulated_ack_token("external", "stream1", "topic1", 3, 99);
        let metadata = SubscriberMessageMetadata::new("stream1", "topic1", 3)
            .with_offset(99)
            .with_simulated_ack_token("external", 99);

        assert_eq!(token, "sim:external:stream1:topic1:3:99");
        assert_eq!(metadata.ack_token.as_deref(), Some(token.as_str()));
    }

    #[test]
    fn test_remote_metadata_uses_canonical_simulated_ack_tokens() {
        let external =
            ExternalMessageSubscriber::new("stream1".to_string(), "topic1".to_string(), 3)
                .metadata_for_offset(99);

        assert_eq!(
            external.ack_token.as_deref(),
            Some("sim:external:stream1:topic1:3:99")
        );
    }

    #[test]
    fn remote_connection_strings_preserve_tls_configuration_and_all_addresses() {
        let connections = ExternalConnector::connection_strings(&ExternalConnectorConfig {
            addresses: vec![
                "iggy-a.internal:8090".to_string(),
                "iggy-b.internal:8090".to_string(),
            ],
            protocol: "tcp".to_string(),
            username: "service".to_string(),
            password: "secret".to_string(),
            tls_enabled: true,
            tls_domain: Some("iggy.internal".to_string()),
            tls_ca_file: Some("C:/certs/iggy-ca.pem".to_string()),
        })
        .expect("valid TCP connection configuration");

        assert_eq!(
            connections,
            vec![
                "iggy://service:secret@iggy-a.internal:8090?tls=true&tls_domain=iggy.internal&tls_ca_file=C:/certs/iggy-ca.pem".to_string(),
                "iggy://service:secret@iggy-b.internal:8090?tls=true&tls_domain=iggy.internal&tls_ca_file=C:/certs/iggy-ca.pem".to_string(),
            ]
        );
    }

    #[test]
    fn remote_connection_rejects_a_non_tcp_protocol() {
        let error = ExternalConnector::connection_strings(&ExternalConnectorConfig {
            protocol: "http".to_string(),
            ..ExternalConnectorConfig::default()
        })
        .expect_err("persistent consumer groups require TCP");

        assert!(matches!(error, ConnectorError::Config(_)));
    }

    #[test]
    fn remote_connection_rejects_an_empty_address_list() {
        let error = ExternalConnector::connection_strings(&ExternalConnectorConfig {
            addresses: Vec::new(),
            ..ExternalConnectorConfig::default()
        })
        .expect_err("an external connection needs at least one address");

        assert!(matches!(error, ConnectorError::Config(_)));
    }

    #[test]
    fn remote_connection_rejects_sdk_connection_string_delimiters() {
        let error = ExternalConnector::connection_strings(&ExternalConnectorConfig {
            password: "contains@delimiter".to_string(),
            ..ExternalConnectorConfig::default()
        })
        .expect_err("the Iggy SDK parser cannot safely parse this password");

        assert!(matches!(error, ConnectorError::Config(_)));
    }

    #[test]
    fn test_subscriber_message_carries_payload_and_metadata() {
        let metadata = SubscriberMessageMetadata::new("stream1", "topic1", 1);
        let message = SubscriberMessage::new(vec![1, 2, 3], metadata.clone());

        assert_eq!(message.payload, vec![1, 2, 3]);
        assert_eq!(message.metadata, metadata);
    }

    #[test]
    fn test_connector_ack_token_roundtrip_and_scope() {
        let simulated = ConnectorAckToken::simulated("external", "stream1", "topic1", 3, 99);
        let encoded = simulated.encode();
        assert_eq!(encoded, "sim:external:stream1:topic1:3:99");
        assert_eq!(ConnectorAckToken::decode(&encoded).unwrap(), simulated);
        assert!(simulated.matches_scope("stream1", "topic1", 3));
        assert!(!simulated.matches_scope("stream2", "topic1", 3));

        let nonce = uuid::Uuid::from_u128(42);
        let sdk = ConnectorAckToken::iggy_sdk("stream1", "topic1", 3, 100, nonce);
        let sdk_encoded = sdk.encode();
        assert_eq!(
            sdk_encoded,
            format!("iggy-sdk:stream1:topic1:3:100:{nonce}")
        );
        assert_eq!(ConnectorAckToken::decode(&sdk_encoded).unwrap(), sdk);
        assert!(sdk.matches_scope("stream1", "topic1", 3));
    }

    #[cfg(feature = "iggy")]
    #[test]
    fn consumer_group_redelivery_rejects_the_previous_ack_token() {
        let previous = PendingIggyDelivery::new("stream", "topic", 1, 42);
        let current = PendingIggyDelivery::new("stream", "topic", 1, 42);
        assert!(current.acknowledged_position(&previous.ack_token).is_err());
        assert_eq!(
            current.acknowledged_position(&current.ack_token).unwrap(),
            (1, 42)
        );
    }

    #[tokio::test]
    async fn test_subscriber_ack_rejects_wrong_scope() {
        let mut subscriber =
            ExternalMessageSubscriber::new("stream1".to_string(), "topic1".to_string(), 1);
        let wrong_scope =
            ConnectorAckToken::simulated("external", "stream2", "topic1", 1, 99).encode();

        assert!(matches!(
            subscriber.ack(&wrong_scope).await,
            Err(ConnectorError::Config(_))
        ));
    }

    #[test]
    fn test_config_defaults() {
        let config = ConnectorConfig::default();

        assert_eq!(config.mode, ConnectorMode::Bundled);
        assert_eq!(config.stream_name, "rustok");
        assert_eq!(config.topic_name, "domain");
        assert_eq!(config.partitions, 8);

        let bundled = BundledConnectorConfig::default();
        assert_eq!(bundled.executable, "iggy-server");
        assert_eq!(bundled.data_dir, "./data/iggy-v010");
        assert_eq!(bundled.tcp_port, 8090);

        let external = ExternalConnectorConfig::default();
        assert_eq!(external.addresses, vec!["127.0.0.1:8090"]);
        assert_eq!(external.protocol, "tcp");
    }
}

#[cfg(test)]
mod contract_tests;
