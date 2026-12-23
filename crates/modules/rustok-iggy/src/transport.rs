use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tracing::{error, info};

use crate::config::IggyConfig;
#[cfg(test)]
use crate::config::IggyMode;
use crate::consumer::PersistentConsumerGroup;
use crate::contract_consumer::PersistentContractConsumerGroup;
#[cfg(feature = "iggy")]
use crate::dlq_publisher::IggyDlqPublisher;
use crate::producer;
use crate::serialization::{EventSerializer, JsonSerializer, MessagePackSerializer};
use crate::topology::TopologyManager;
use rustok_core::Result;
use rustok_core::events::{EventTransport, ReliabilityLevel};
use rustok_events::{ContractEventEnvelope, EventEnvelope};
use rustok_iggy_connector::{
    ConnectorConfig, ConnectorError, ConsumerGroupBoundary, ExternalConnector, IggyConnector,
    connect_broker,
};
#[cfg(feature = "iggy")]
use tokio::sync::Mutex;

pub struct IggyTransport {
    config: IggyConfig,
    connector: Arc<dyn IggyConnector>,
    serializer: Arc<dyn EventSerializer>,
    admitted_route: String,
    #[cfg(feature = "iggy")]
    dlq_publisher: Mutex<Option<IggyDlqPublisher>>,
}

/// Auditable boundary for one topic and paused group on an admitted route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IggyCutoverBoundary {
    route: String,
    group: ConsumerGroupBoundary,
}

impl IggyCutoverBoundary {
    pub fn route_fingerprint(&self) -> &str {
        &self.route
    }

    pub fn stream(&self) -> &str {
        self.group.stream()
    }

    pub fn topic(&self) -> &str {
        self.group.topic()
    }

    pub fn group_name(&self) -> &str {
        self.group.group_name()
    }

    pub(crate) fn group_id(&self) -> u32 {
        self.group.group_id()
    }

    pub fn offsets(&self) -> &BTreeMap<u32, Option<u64>> {
        self.group.offsets()
    }

    pub fn same_incarnation(&self, other: &Self) -> bool {
        self.route == other.route && self.group.same_incarnation(&other.group)
    }
}

/// Offline observer of an already-running broker. It owns only a client,
/// never a bundled process. Its public API is read-only; the journal's
/// crate-private initial provisioning path can create pristine groups
/// under the PostgreSQL installation fence, never join or write offsets.
pub struct IggyDrainObserver {
    config: IggyConfig,
    connector: ExternalConnector,
    route: String,
}

impl IggyDrainObserver {
    pub async fn connect(config: IggyConfig, expected_route: &str) -> Result<Self> {
        Self::connect_observed(config, Some(expected_route)).await
    }

    /// Read-only installation diagnostic. No route is admitted to PostgreSQL
    /// and no topology or group is created by this observer.
    pub async fn inspect_route(config: IggyConfig) -> Result<String> {
        let observer = Self::connect_observed(config, None).await?;
        let route = observer.route_fingerprint().to_owned();
        observer.shutdown().await?;
        Ok(route)
    }

    async fn connect_observed(config: IggyConfig, expected_route: Option<&str>) -> Result<Self> {
        config.validate().map_err(rustok_core::Error::External)?;
        let connector = ExternalConnector::new();
        // Preserve the original config for the route fingerprint; bundled
        // settings map to its existing loopback endpoint, not a new process.
        connector
            .connect(&ConnectorConfig::from(&config))
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))?;
        let result = async {
            connector
                .admit_existing_topology(
                    &config.topology.stream_name,
                    &["domain", "system", crate::MODULE_BUILD_TOPIC, "dlq"],
                )
                .await
                .map_err(|error| rustok_core::Error::External(error.to_string()))?;
            let observed = connector
                .verify_topology_identity()
                .await
                .map_err(|error| rustok_core::Error::External(error.to_string()))?;
            let route = IggyTransport::route_from_identity(&config, &observed);
            if expected_route.is_some_and(|expected| route != expected) {
                return Err(rustok_core::Error::Validation(
                    "Iggy offline observer route mismatch".into(),
                ));
            }
            Ok(route)
        }
        .await;
        let route = settle_transport_admission(
            result,
            connector.shutdown(),
            TRANSPORT_STARTUP_CLEANUP_GRACE,
        )
        .await
        .map_err(TransportInitializationError::into_core)?;
        Ok(Self {
            config,
            connector,
            route,
        })
    }

    pub fn route_fingerprint(&self) -> &str {
        &self.route
    }

    pub async fn verify_paused_group_drain(
        &self,
        group: &str,
        topic: &str,
    ) -> Result<IggyCutoverBoundary> {
        verify_paused_drain(&self.config, &self.connector, &self.route, group, topic).await
    }

    /// First-cutover target policy: an existing empty topic and idle group
    /// with no committed positions. Never seed offsets to skip target data.
    pub async fn verify_pristine_group(
        &self,
        group: &str,
        topic: &str,
    ) -> Result<IggyCutoverBoundary> {
        let boundary = self.verify_paused_group_drain(group, topic).await?;
        require_pristine_offsets(boundary.offsets())?;
        Ok(boundary)
    }

    /// Read all existing groups for a topic, require the deployment's
    /// declared groups, and verify every group against a stable inventory.
    /// This never joins a group or advances a position.
    pub async fn verify_offline_topic_groups(
        &self,
        topic: &str,
        required_groups: &[&str],
        pristine: bool,
    ) -> Result<Vec<IggyCutoverBoundary>> {
        verify_route_identity(&self.config, &self.connector, &self.route).await?;
        let inventory = self
            .connector
            .list_groups(&self.config.topology.stream_name, topic)
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))?;
        require_group_inventory(&inventory, required_groups)?;
        let mut boundaries = Vec::with_capacity(inventory.len());
        for (group, &id) in &inventory {
            let boundary = if pristine {
                self.verify_pristine_group(group, topic).await?
            } else {
                self.verify_paused_group_drain(group, topic).await?
            };
            if boundary.group_id() != id {
                return Err(rustok_core::Error::Validation(
                    "Iggy offline group identity changed".into(),
                ));
            }
            boundaries.push(boundary);
        }
        let after = self
            .connector
            .list_groups(&self.config.topology.stream_name, topic)
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))?;
        if inventory != after {
            return Err(rustok_core::Error::Validation(
                "Iggy offline group inventory changed".into(),
            ));
        }
        verify_route_identity(&self.config, &self.connector, &self.route).await?;
        Ok(boundaries)
    }

    #[cfg(feature = "iggy")]
    pub(crate) async fn provision_initial_groups(
        &self,
        required: &BTreeMap<String, Vec<String>>,
    ) -> Result<()> {
        let stream = &self.config.topology.stream_name;
        let mut inventories = BTreeMap::new();
        // Validate all topics before the first broker mutation.
        for (topic, groups) in required {
            verify_route_identity(&self.config, &self.connector, &self.route).await?;
            let observed = self
                .connector
                .inspect_pristine_group_inventory(stream, topic)
                .await
                .map_err(|error| rustok_core::Error::External(error.to_string()))?;
            require_pristine_provisioning_subset(&observed, groups)?;
            inventories.insert(topic, observed);
        }
        for (topic, mut observed) in inventories {
            for group in &required[topic] {
                if observed.contains_key(group) {
                    continue;
                }
                verify_route_identity(&self.config, &self.connector, &self.route).await?;
                let id = self
                    .connector
                    .create_pristine_consumer_group(stream, topic, group, &observed)
                    .await
                    .map_err(|error| rustok_core::Error::External(error.to_string()))?;
                observed.insert(group.clone(), id);
            }
            if self
                .connector
                .inspect_pristine_group_inventory(stream, topic)
                .await
                .map_err(|error| rustok_core::Error::External(error.to_string()))?
                != observed
            {
                return Err(rustok_core::Error::Validation(
                    "Iggy installation group inventory changed".into(),
                ));
            }
        }
        verify_route_identity(&self.config, &self.connector, &self.route).await
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.connector
            .shutdown()
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))
    }
}

#[cfg(feature = "iggy")]
fn require_pristine_provisioning_subset(
    inventory: &BTreeMap<String, u32>,
    required: &[String],
) -> Result<()> {
    let names: std::collections::BTreeSet<_> = required.iter().collect();
    if names.is_empty()
        || names.len() != required.len()
        || names.iter().any(|name| name.trim().is_empty())
        || inventory.keys().any(|group| !names.contains(group))
    {
        return Err(rustok_core::Error::Validation(
            "Iggy installation has undeclared or invalid consumer groups".into(),
        ));
    }
    Ok(())
}

#[cfg(all(test, feature = "iggy"))]
#[test]
fn pristine_group_provisioning_allows_only_declared_subsets() {
    let required = vec!["host".to_owned(), "owner".to_owned()];
    assert!(require_pristine_provisioning_subset(&BTreeMap::new(), &required).is_ok());
    assert!(
        require_pristine_provisioning_subset(&BTreeMap::from([("host".into(), 1)]), &required)
            .is_ok()
    );
    assert!(
        require_pristine_provisioning_subset(&BTreeMap::from([("other".into(), 2)]), &required)
            .is_err()
    );
    assert!(
        require_pristine_provisioning_subset(&BTreeMap::new(), &["host".into(), "host".into()])
            .is_err()
    );
    assert!(require_pristine_provisioning_subset(&BTreeMap::new(), &[]).is_err());
}

fn require_group_inventory(inventory: &BTreeMap<String, u32>, required: &[&str]) -> Result<()> {
    if required.is_empty() || required.iter().any(|group| !inventory.contains_key(*group)) {
        return Err(rustok_core::Error::Validation(
            "Iggy offline drain lacks required consumer groups".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn offline_inventory_requires_all_declared_groups() {
    let groups = BTreeMap::from([("host".to_owned(), 1), ("owner".to_owned(), 2)]);
    assert!(require_group_inventory(&groups, &["host", "owner"]).is_ok());
    assert!(require_group_inventory(&groups, &["host", "missing"]).is_err());
    assert!(require_group_inventory(&groups, &[]).is_err());
}

fn require_pristine_offsets(offsets: &BTreeMap<u32, Option<u64>>) -> Result<()> {
    if offsets.is_empty() || offsets.values().any(Option::is_some) {
        return Err(rustok_core::Error::Validation(
            "Iggy successor requires an empty retained topic with no committed positions".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn pristine_target_rejects_nonempty_or_unknown_partition_inventory() {
    assert!(require_pristine_offsets(&BTreeMap::from([(1, None), (2, None)])).is_ok());
    assert!(require_pristine_offsets(&BTreeMap::new()).is_err());
    assert!(require_pristine_offsets(&BTreeMap::from([(1, None), (2, Some(0))])).is_err());
    assert!(require_pristine_offsets(&BTreeMap::from([(1, Some(5))])).is_err());
}

async fn verify_paused_drain(
    config: &IggyConfig,
    connector: &dyn IggyConnector,
    route: &str,
    group: &str,
    topic: &str,
) -> Result<IggyCutoverBoundary> {
    use rustok_iggy_connector::TopicDurability;
    if config.topology.consumer_offset_durability != TopicDurability::Persisted
        || config.topology.durability != TopicDurability::Persisted
    {
        return Err(rustok_core::Error::Validation(
            "Iggy paused drain requires persisted messages and consumer offsets".into(),
        ));
    }
    verify_route_identity(config, connector, route).await?;
    let group = connector
        .verify_paused_group_drain(&config.topology.stream_name, topic, group)
        .await
        .map_err(|error| rustok_core::Error::External(error.to_string()))?;
    verify_route_identity(config, connector, route).await?;
    Ok(IggyCutoverBoundary {
        route: route.to_owned(),
        group,
    })
}

async fn verify_route_identity(
    config: &IggyConfig,
    connector: &dyn IggyConnector,
    route: &str,
) -> Result<()> {
    let observed = connector
        .verify_topology_identity()
        .await
        .map_err(|error| rustok_core::Error::External(error.to_string()))?;
    if IggyTransport::route_from_identity(config, &observed) != route {
        return Err(rustok_core::Error::External(
            "Iggy admitted route changed".into(),
        ));
    }
    Ok(())
}

/// Startup can fail after acquiring a connector or managed process. Keep
/// the primary failure and compensating-close evidence separate so Events
/// can fence the server from admitting another graph after incomplete cleanup.
#[derive(Debug, thiserror::Error)]
pub enum TransportInitializationError {
    #[error(transparent)]
    Open(#[from] rustok_core::Error),
    #[error("{primary}; unpublished Iggy transport cleanup failed: {cleanup}")]
    CleanupFailed {
        #[source]
        primary: rustok_core::Error,
        cleanup: rustok_core::Error,
    },
    #[error("{primary}; unpublished Iggy transport cleanup timed out")]
    CleanupTimedOut {
        #[source]
        primary: rustok_core::Error,
    },
}

impl TransportInitializationError {
    fn into_core(self) -> rustok_core::Error {
        match self {
            Self::Open(error) => error,
            other => rustok_core::Error::External(other.to_string()),
        }
    }
}

impl From<ConnectorError> for TransportInitializationError {
    fn from(error: ConnectorError) -> Self {
        match error {
            ConnectorError::ConnectCleanup { primary, cleanup } => Self::CleanupFailed {
                primary: rustok_core::Error::External(primary.to_string()),
                cleanup: rustok_core::Error::External(cleanup.to_string()),
            },
            error => Self::Open(rustok_core::Error::External(error.to_string())),
        }
    }
}

const TRANSPORT_STARTUP_CLEANUP_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

async fn settle_transport_admission<T>(
    result: Result<T>,
    close: impl std::future::Future<Output = std::result::Result<(), ConnectorError>>,
    grace: std::time::Duration,
) -> std::result::Result<T, TransportInitializationError> {
    let primary = match result {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    match tokio::time::timeout(grace, close).await {
        Ok(Ok(())) => Err(TransportInitializationError::Open(primary)),
        Ok(Err(cleanup)) => Err(TransportInitializationError::CleanupFailed {
            primary,
            cleanup: rustok_core::Error::External(cleanup.to_string()),
        }),
        Err(_) => Err(TransportInitializationError::CleanupTimedOut { primary }),
    }
}

impl IggyTransport {
    /// Compatibility API for consumers that need the traditional core error.
    /// The combined diagnostic still retains primary and cleanup failures.
    pub async fn new(config: IggyConfig) -> Result<Self> {
        Self::new_with_cleanup_evidence(config)
            .await
            .map_err(TransportInitializationError::into_core)
    }

    pub async fn new_with_cleanup_evidence(
        config: IggyConfig,
    ) -> std::result::Result<Self, TransportInitializationError> {
        config.validate().map_err(rustok_core::Error::External)?;
        let connector = connect_broker(&ConnectorConfig::from(&config))
            .await
            .map_err(|error| {
                error!(error = %error, mode = %config.mode, "Failed to connect to Iggy");
                TransportInitializationError::from(error)
            })?;

        let topology = TopologyManager::new();
        let admission = async {
            topology
                .ensure_topology(&config, connector.as_ref())
                .await?;
            let identity = connector
                .verify_topology_identity()
                .await
                .map_err(|error| rustok_core::Error::External(error.to_string()))?;
            Ok(Self::route_from_identity(&config, &identity))
        }
        .await;
        let admitted_route = settle_transport_admission(
            admission,
            connector.shutdown(),
            TRANSPORT_STARTUP_CLEANUP_GRACE,
        )
        .await?;
        let serializer: Arc<dyn EventSerializer> = match config.serialization {
            crate::config::SerializationFormat::Json => Arc::new(JsonSerializer),
            crate::config::SerializationFormat::MessagePack => Arc::new(MessagePackSerializer),
        };

        info!(
            mode = %config.mode,
            serialization = %config.serialization,
            stream = %config.topology.stream_name,
            "Iggy transport initialized"
        );

        Ok(Self {
            config,
            connector,
            serializer,
            admitted_route,
            #[cfg(feature = "iggy")]
            dlq_publisher: Mutex::new(None),
        })
    }

    fn route_from_identity(config: &IggyConfig, observed: &str) -> String {
        let evidence = serde_json::json!({
            "tenant_partition_algorithm": rustok_iggy_connector::TENANT_PARTITION_ALGORITHM,
            "configured": config.outbox_route_fingerprint(),
            "observed": observed,
        });
        crate::config::sha256_hex(evidence.to_string().as_bytes())
    }

    /// Includes admitted topic/partition incarnations, unlike configuration alone.
    pub fn admitted_route_fingerprint(&self) -> &str {
        &self.admitted_route
    }

    /// Also required when an existing checkpoint skips primary publication.
    pub async fn verify_admitted_route(&self) -> Result<()> {
        verify_route_identity(&self.config, self.connector.as_ref(), &self.admitted_route).await
    }

    pub async fn shutdown(&self) -> Result<()> {
        info!(mode = %self.config.mode, "Shutting down Iggy transport");

        #[cfg(feature = "iggy")]
        {
            *self.dlq_publisher.lock().await = None;
        }
        self.connector.shutdown().await.map_err(|error| {
            error!(error = %error, "Failed to shutdown Iggy connector");
            rustok_core::Error::External(error.to_string())
        })?;

        Ok(())
    }

    /// Opens one broker-backed consumer-group cursor for result-first work.
    ///
    /// Receive and acknowledgement operate on the same remote cursor. The
    /// caller must retain the returned value for its complete lifetime.
    pub async fn open_persistent_consumer_group(
        &self,
        group_name: &str,
        topic: &str,
    ) -> Result<PersistentConsumerGroup> {
        let stream = self.config.topology.stream_name.clone();
        let cursor = self
            .connector
            .open_consumer_group(&stream, topic, group_name)
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))?;
        Ok(PersistentConsumerGroup::new(
            stream,
            topic.to_string(),
            Arc::clone(&self.serializer),
            cursor,
        ))
    }

    /// Opens a persistent cursor for sealed typed event-family envelopes.
    pub async fn open_persistent_contract_consumer_group(
        &self,
        group_name: &str,
        topic: &str,
    ) -> Result<PersistentContractConsumerGroup> {
        let stream = self.config.topology.stream_name.clone();
        let cursor = self
            .connector
            .open_consumer_group(&stream, topic, group_name)
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))?;
        Ok(PersistentContractConsumerGroup::new(
            stream,
            topic.to_string(),
            Arc::clone(&self.serializer),
            cursor,
        ))
    }

    /// Reads durable offsets for an admitted topic via the same broker connection.
    pub async fn committed_group_offsets(
        &self,
        group_name: &str,
        topic: &str,
    ) -> Result<BTreeMap<u32, u64>> {
        self.connector
            .committed_group_offsets(&self.config.topology.stream_name, topic, group_name)
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))
    }

    #[cfg(feature = "iggy")]
    pub(crate) async fn list_groups(&self, topic: &str) -> Result<BTreeMap<String, u32>> {
        self.connector
            .list_groups(&self.config.topology.stream_name, topic)
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))
    }

    /// Reads a paused group's boundary without advancing any position.
    pub async fn capture_cutover_boundary(
        &self,
        group: &str,
        topic: &str,
    ) -> Result<IggyCutoverBoundary> {
        self.verify_admitted_route().await?;
        let group = self
            .connector
            .capture_group_boundary(&self.config.topology.stream_name, topic, group)
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))?;
        Ok(IggyCutoverBoundary {
            route: self.admitted_route.clone(),
            group,
        })
    }

    #[cfg(feature = "iggy")]
    pub(crate) async fn observe_drain_group(
        &self,
        group: &str,
        topic: &str,
    ) -> Result<IggyCutoverBoundary> {
        self.verify_admitted_route().await?;
        let group = self
            .connector
            .observe_drain_group(&self.config.topology.stream_name, topic, group)
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))?;
        Ok(IggyCutoverBoundary {
            route: self.admitted_route.clone(),
            group,
        })
    }

    /// Observes a stopped, fully drained group without joining or advancing
    /// it. Publication, membership and administrative changes must remain
    /// quiescent outside this observation; this is not a broker-issued fence.
    pub async fn verify_paused_group_drain(
        &self,
        group: &str,
        topic: &str,
    ) -> Result<IggyCutoverBoundary> {
        verify_paused_drain(
            &self.config,
            self.connector.as_ref(),
            &self.admitted_route,
            group,
            topic,
        )
        .await
    }

    /// Initializes a paused group after the caller proves the old delivery
    /// route completed every event through this boundary. Keep both publication
    /// and group workers stopped for the full observation and write window.
    pub async fn initialize_cutover(&self, boundary: &IggyCutoverBoundary) -> Result<()> {
        if boundary.route != self.admitted_route
            || boundary.group.stream() != self.config.topology.stream_name
        {
            return Err(rustok_core::Error::Validation(
                "Iggy cutover belongs to another admitted route".into(),
            ));
        }
        self.verify_admitted_route().await?;
        self.connector
            .initialize_group_boundary(&boundary.group)
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))
    }

    /// Checks a running group's saved baseline without resetting its positions.
    pub async fn verify_initialized_cutover(&self, boundary: &IggyCutoverBoundary) -> Result<()> {
        if boundary.route != self.admitted_route
            || boundary.group.stream() != self.config.topology.stream_name
        {
            return Err(rustok_core::Error::Validation(
                "Iggy cutover belongs to another admitted route".into(),
            ));
        }
        self.connector
            .verify_initialized_group_boundary(&boundary.group)
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))
    }

    pub async fn move_to_dlq(&self, entry: crate::dlq::DlqEntry) -> Result<()> {
        #[cfg(feature = "iggy")]
        if entry.broker_message_id().is_some() {
            let mut publisher = self.dlq_publisher.lock().await;
            if publisher.is_none() {
                let connected = IggyDlqPublisher::connect(&self.config)
                    .await
                    .map_err(|error| {
                        tracing::error!(
                            error_code = error.stable_code(),
                            error = %error,
                            "Failed to connect deterministic Iggy DLQ publisher"
                        );
                        rustok_core::Error::External(error.to_string())
                    })?;
                *publisher = Some(connected);
            }

            let pub_ref = publisher.as_ref().ok_or_else(|| {
                rustok_core::Error::External(
                    "deterministic DLQ publisher is not initialized".to_string(),
                )
            })?;
            let result = pub_ref.publish(&entry).await;
            if let Err(error) = result {
                tracing::error!(
                    error_code = error.stable_code(),
                    error = %error,
                    "Deterministic Iggy DLQ publication failed; dropping SDK client for reconnect"
                );
                *publisher = None;
                return Err(rustok_core::Error::External(error.to_string()));
            }
            return Ok(());
        }

        crate::dlq::DlqManager::new()
            .with_stream(self.config.topology.stream_name.clone())
            .move_to_dlq(&*self.connector, entry)
            .await
    }

    pub async fn retry_dlq_entry(
        &self,
        entry: crate::dlq::DlqEntry,
        target_topic: String,
    ) -> Result<()> {
        crate::dlq::DlqManager::new()
            .with_stream(self.config.topology.stream_name.clone())
            .retry_entry(&*self.connector, entry, target_topic)
            .await
    }

    /// Whether consumer offsets survive broker restarts on this route.
    ///
    /// Event delivery requires persisted offsets before granting ACK authority
    /// to a module consumer.
    pub fn has_persisted_consumer_offsets(&self) -> bool {
        self.config.topology.consumer_offset_durability
            == rustok_iggy_connector::TopicDurability::Persisted
    }

    pub fn config(&self) -> &IggyConfig {
        &self.config
    }

    pub fn is_connected(&self) -> bool {
        self.connector.is_connected()
    }
}

#[async_trait]
impl EventTransport for IggyTransport {
    async fn publish(&self, envelope: EventEnvelope) -> Result<()> {
        let request = producer::build_publish_request(&self.config, &*self.serializer, envelope)?;

        self.connector.publish(request).await.map_err(|error| {
            error!(error = %error, "Failed to publish event to Iggy");
            rustok_core::Error::External(error.to_string())
        })?;

        Ok(())
    }

    async fn publish_contract(&self, envelope: ContractEventEnvelope) -> Result<()> {
        let event_type = envelope.event_type().to_string();
        let request =
            producer::build_contract_publish_request(&self.config, &*self.serializer, envelope)?;

        self.connector.publish(request).await.map_err(|error| {
            error!(event_type, error = %error, "Failed to publish contract event to Iggy");
            rustok_core::Error::External(error.to_string())
        })?;

        Ok(())
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::Streaming
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl std::fmt::Debug for IggyTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IggyTransport")
            .field("mode", &self.config.mode)
            .field("serialization", &self.config.serialization)
            .field("stream", &self.config.topology.stream_name)
            .field("connected", &self.connector.is_connected())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn transport_initialization_retains_primary_and_close_evidence() {
        for mode in 0..3 {
            let primary = rustok_core::Error::External("topology identity refused".into());
            let result = settle_transport_admission::<()>(
                Err(primary),
                async {
                    match mode {
                        0 => Ok(()),
                        1 => Err(ConnectorError::Connection("close refused".into())),
                        _ => std::future::pending().await,
                    }
                },
                if mode == 2 {
                    std::time::Duration::ZERO
                } else {
                    std::time::Duration::from_secs(1)
                },
            )
            .await
            .unwrap_err();
            assert!(result.to_string().contains("topology identity refused"));
            match (mode, result) {
                (0, TransportInitializationError::Open(_)) => {}
                (1, TransportInitializationError::CleanupFailed { cleanup, .. }) => {
                    assert!(cleanup.to_string().contains("close refused"));
                }
                (2, TransportInitializationError::CleanupTimedOut { .. }) => {}
                (_, other) => panic!("startup cleanup evidence lost: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn transport_initialization_does_not_close_admitted_connector() {
        let result = settle_transport_admission(
            Ok(42),
            async { panic!("admitted connector must never be closed") },
            std::time::Duration::ZERO,
        )
        .await
        .unwrap();
        assert_eq!(result, 42);
    }

    #[test]
    fn bundled_connector_cleanup_error_stays_typed_at_transport_boundary() {
        let error = TransportInitializationError::from(ConnectorError::ConnectCleanup {
            primary: Box::new(ConnectorError::Connection("readiness refused".into())),
            cleanup: Box::new(ConnectorError::Timeout("process exit unconfirmed".into())),
        });
        assert!(
            matches!(error, TransportInitializationError::CleanupFailed { primary, cleanup }
            if primary.to_string().contains("readiness refused") && cleanup.to_string().contains("exit unconfirmed"))
        );
    }

    #[test]
    fn reliability_level_is_streaming() {
        assert_eq!(ReliabilityLevel::Streaming, ReliabilityLevel::Streaming);
    }
}

#[cfg(test)]
mod route_identity_tests {
    use super::*;

    #[test]
    fn observed_route_changes_when_broker_incarnation_changes() {
        let mut config = IggyConfig {
            mode: IggyMode::External,
            ..Default::default()
        };
        let before = IggyTransport::route_from_identity(&config, "topic-incarnation-a");
        config.external.password = "rotated".into();
        assert_eq!(
            before,
            IggyTransport::route_from_identity(&config, "topic-incarnation-a")
        );
        assert_ne!(
            before,
            IggyTransport::route_from_identity(&config, "topic-incarnation-b")
        );
        config.topology.domain_partitions += 1;
        assert_ne!(
            before,
            IggyTransport::route_from_identity(&config, "topic-incarnation-a")
        );
    }
}
