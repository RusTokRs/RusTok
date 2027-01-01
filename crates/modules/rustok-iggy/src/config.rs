use rustok_iggy_connector::{
    BundledConnectorConfig, ConnectorConfig, ConnectorMode, ExternalConnectorConfig,
    TopicDurability, TopicTopologyOptions,
};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, Clone, Default)]
pub struct IggyConfig {
    #[serde(default)]
    pub mode: IggyMode,
    #[serde(default)]
    pub serialization: SerializationFormat,
    #[serde(default)]
    pub bundled: BundledConfig,
    #[serde(default)]
    pub external: ExternalConfig,
    #[serde(default)]
    pub topology: TopologyConfig,
    #[serde(default)]
    pub retention: RetentionConfig,
}

#[derive(Debug, Deserialize, Serialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum IggyMode {
    #[default]
    Bundled,
    External,
}

impl std::fmt::Display for IggyMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IggyMode::Bundled => write!(f, "bundled"),
            IggyMode::External => write!(f, "external"),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SerializationFormat {
    #[default]
    Json,
    MessagePack,
}

impl std::fmt::Display for SerializationFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SerializationFormat::Json => write!(f, "json"),
            SerializationFormat::MessagePack => write!(f, "messagepack"),
        }
    }
}

#[derive(Deserialize, Serialize, Clone)]
pub struct BundledConfig {
    #[serde(default = "default_local_executable")]
    pub executable: String,
    #[serde(default)]
    pub arguments: Vec<String>,
    #[serde(default)]
    pub environment: std::collections::BTreeMap<String, String>,
    pub data_dir: String,
    pub tcp_port: u16,
    pub http_port: u16,
    #[serde(default = "default_startup_timeout_ms")]
    pub startup_timeout_ms: u64,
    #[serde(default = "default_shutdown_timeout_ms")]
    pub shutdown_timeout_ms: u64,
}

impl Default for BundledConfig {
    fn default() -> Self {
        let connector = BundledConnectorConfig::default();
        Self {
            executable: connector.executable,
            arguments: connector.arguments,
            environment: connector.environment,
            data_dir: connector.data_dir,
            tcp_port: connector.tcp_port,
            http_port: connector.http_port,
            startup_timeout_ms: connector.startup_timeout_ms,
            shutdown_timeout_ms: connector.shutdown_timeout_ms,
        }
    }
}

fn default_local_executable() -> String {
    "iggy-server".to_string()
}

const fn default_startup_timeout_ms() -> u64 {
    30_000
}

const fn default_shutdown_timeout_ms() -> u64 {
    10_000
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
pub struct ExternalConfig {
    pub addresses: Vec<String>,
    pub protocol: String,
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub tls_enabled: bool,
    #[serde(default)]
    pub tls_domain: Option<String>,
    #[serde(default)]
    pub tls_ca_file: Option<String>,
}

impl Default for ExternalConfig {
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

impl std::fmt::Debug for IggyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IggyConfig")
            .field("mode", &self.mode)
            .field("serialization", &self.serialization)
            .field("bundled", &self.bundled)
            .field("external", &self.external)
            .field("topology", &self.topology)
            .field("retention", &self.retention)
            .finish()
    }
}

impl std::fmt::Debug for BundledConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BundledConfig")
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

impl std::fmt::Debug for ExternalConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalConfig")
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

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct TopologyConfig {
    #[serde(default = "default_stream_name")]
    pub stream_name: String,
    #[serde(default = "default_domain_partitions")]
    pub domain_partitions: u32,
    #[serde(default = "default_replication_factor")]
    pub replication_factor: u8,
    /// Message durability for all application topics. Persisted is required
    /// before an Outbox primary checkpoint can represent a stable broker ACK.
    #[serde(default)]
    pub durability: TopicDurability,
    /// Durability of persistent consumer-group offsets.
    #[serde(default)]
    pub consumer_offset_durability: TopicDurability,
}

impl Default for TopologyConfig {
    fn default() -> Self {
        Self {
            stream_name: "rustok".to_string(),
            domain_partitions: 8,
            replication_factor: 1,
            durability: TopicDurability::Persisted,
            consumer_offset_durability: TopicDurability::Persisted,
        }
    }
}

fn default_stream_name() -> String {
    "rustok".to_string()
}

fn default_domain_partitions() -> u32 {
    8
}

fn default_replication_factor() -> u8 {
    1
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(default)]
pub struct RetentionConfig {
    pub domain_max_age_days: u32,
    pub domain_max_size_gb: u32,
    pub system_max_age_days: u32,
    pub dlq_max_age_days: u32,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            domain_max_age_days: 30,
            domain_max_size_gb: 10,
            system_max_age_days: 7,
            dlq_max_age_days: 365,
        }
    }
}

impl IggyConfig {
    const MICROS_PER_DAY: u64 = 86_400_000_000;
    const BYTES_PER_GB: u64 = 1_073_741_824;

    /// Reject settings that cannot be represented or would create an invalid
    /// broker topology before opening a connection or mutating the broker.
    pub fn validate(&self) -> Result<(), String> {
        if self.topology.stream_name.trim().is_empty() {
            return Err("Iggy stream name must not be empty".into());
        }
        if self.topology.domain_partitions == 0 {
            return Err("Iggy domain_partitions must be greater than zero".into());
        }
        if self.topology.replication_factor == 0 {
            return Err("Iggy replication_factor must be greater than zero".into());
        }
        for (name, days) in [
            ("domain_max_age_days", self.retention.domain_max_age_days),
            ("system_max_age_days", self.retention.system_max_age_days),
            ("dlq_max_age_days", self.retention.dlq_max_age_days),
        ] {
            if u64::from(days).checked_mul(Self::MICROS_PER_DAY).is_none() {
                return Err(format!(
                    "Iggy retention setting {name} exceeds the broker duration range"
                ));
            }
        }
        if u64::from(self.retention.domain_max_size_gb)
            .checked_mul(Self::BYTES_PER_GB)
            .is_none()
        {
            return Err("Iggy domain_max_size_gb exceeds the broker size range".into());
        }
        Ok(())
    }

    /// Materialize the configured policy for every application topic.
    /// A zero age means never expire; a zero size means unlimited.
    pub fn topic_options(&self) -> std::collections::BTreeMap<String, TopicTopologyOptions> {
        let expiry =
            |days: u32| (days > 0).then(|| u64::from(days).saturating_mul(Self::MICROS_PER_DAY));
        let size = (self.retention.domain_max_size_gb > 0).then(|| {
            u64::from(self.retention.domain_max_size_gb).saturating_mul(Self::BYTES_PER_GB)
        });
        let policy = |days: u32, max_topic_size_bytes: Option<u64>| TopicTopologyOptions {
            message_expiry_micros: expiry(days),
            max_topic_size_bytes,
            durability: self.topology.durability,
            consumer_offset_durability: self.topology.consumer_offset_durability,
        };

        let mut options = std::collections::BTreeMap::new();
        options.insert(
            "domain".to_string(),
            policy(self.retention.domain_max_age_days, size),
        );
        options.insert(
            "system".to_string(),
            policy(self.retention.system_max_age_days, None),
        );
        options.insert("module-build".to_string(), policy(0, None));
        options.insert(
            "dlq".to_string(),
            policy(self.retention.dlq_max_age_days, None),
        );
        options
    }

    /// Configured routing identity, not proof of broker cluster identity.
    /// Do not include passwords, URL userinfo/query, or process arguments.
    pub fn outbox_route_fingerprint(&self) -> String {
        let endpoint = match self.mode {
            IggyMode::External => serde_json::json!({
                "addresses": self.external.addresses.iter().map(|address| {
                    let endpoint = address.split(['?', '#']).next().unwrap_or_default();
                    endpoint.rsplit('@').next().unwrap_or_default()
                }).collect::<Vec<_>>(),
                "protocol": self.external.protocol,
                "tls": self.external.tls_enabled,
                "tls_domain": self.external.tls_domain,
            }),
            IggyMode::Bundled => serde_json::json!({
                "data_dir": self.bundled.data_dir,
                "tcp_port": self.bundled.tcp_port,
            }),
        };
        let route = serde_json::json!({
            "mode": self.mode,
            "serialization": self.serialization,
            "stream": self.topology.stream_name,
            "partitions": self.topology.domain_partitions,
            "replication_factor": self.topology.replication_factor,
            "topic_options": self.topic_options(),
            "endpoint": endpoint,
        });
        sha256_hex(route.to_string().as_bytes())
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;

    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(hex, "{byte:02x}").expect("writing hex digits to String is infallible");
    }
    hex
}

impl From<&IggyConfig> for ConnectorConfig {
    fn from(config: &IggyConfig) -> Self {
        let mode = match config.mode {
            IggyMode::Bundled => ConnectorMode::Bundled,
            IggyMode::External => ConnectorMode::External,
        };

        let bundled = BundledConnectorConfig {
            executable: config.bundled.executable.clone(),
            arguments: config.bundled.arguments.clone(),
            environment: config.bundled.environment.clone(),
            data_dir: config.bundled.data_dir.clone(),
            tcp_port: config.bundled.tcp_port,
            http_port: config.bundled.http_port,
            startup_timeout_ms: config.bundled.startup_timeout_ms,
            shutdown_timeout_ms: config.bundled.shutdown_timeout_ms,
        };

        let mut external = ExternalConnectorConfig {
            addresses: config.external.addresses.clone(),
            protocol: config.external.protocol.clone(),
            username: config.external.username.clone(),
            password: config.external.password.clone(),
            tls_enabled: config.external.tls_enabled,
            tls_domain: config.external.tls_domain.clone(),
            tls_ca_file: config.external.tls_ca_file.clone(),
        };
        if mode == ConnectorMode::Bundled {
            external.addresses = vec![format!("127.0.0.1:{}", bundled.tcp_port)];
            external.protocol = "tcp".to_string();
            external.tls_enabled = false;
            external.tls_domain = None;
            external.tls_ca_file = None;
        }

        ConnectorConfig {
            mode,
            bundled,
            external,
            stream_name: config.topology.stream_name.clone(),
            topic_name: "domain".to_string(),
            partitions: config.topology.domain_partitions,
            replication_factor: config.topology.replication_factor,
            topic_options: config.topic_options(),
        }
    }
}

/// Config conversion at the native infrastructure boundary. This adapter
/// neither reads storage nor constructs a connector; host selects the owner.
pub struct IggySettingsAdapter {
    owner: rustok_iggy_connector_ports::SharedIggyConnectorSettingsPort<ConnectorConfig>,
}

impl IggySettingsAdapter {
    pub fn new(
        owner: rustok_iggy_connector_ports::SharedIggyConnectorSettingsPort<ConnectorConfig>,
    ) -> Self {
        Self { owner }
    }
}

#[async_trait::async_trait]
impl rustok_iggy_connector_ports::IggyConnectorSettingsPort for IggySettingsAdapter {
    type Config = IggyConfig;
    async fn read(
        &self,
        context: rustok_api::PortContext,
    ) -> Result<rustok_iggy_connector_ports::ConnectorSettingsReadProjection, rustok_api::PortError>
    {
        self.owner.read(context).await
    }
    async fn save(
        &self,
        context: rustok_api::PortContext,
        request: rustok_iggy_connector_ports::ConnectorSettingsWriteRequest,
    ) -> Result<rustok_iggy_connector_ports::ConnectorSettingsWriteProjection, rustok_api::PortError>
    {
        self.owner.save(context, request).await
    }
    fn bundled_supported(&self) -> bool {
        self.owner.bundled_supported()
    }
    fn validate_external(&self, config: &IggyConfig) -> Result<(), rustok_api::PortError> {
        self.owner.validate_external(&ConnectorConfig::from(config))
    }
    async fn probe_external(&self, config: &IggyConfig) -> Result<(), rustok_api::PortError> {
        self.owner
            .probe_external(&ConnectorConfig::from(config))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_fingerprint_tracks_routing_not_credentials() {
        let mut config = IggyConfig {
            mode: IggyMode::External,
            ..Default::default()
        };
        config.external.addresses = vec!["iggy://alice:secret@broker.example:8090".into()];
        let before = config.outbox_route_fingerprint();
        config.external.password = "rotated".into();
        config.external.addresses = vec!["iggy://bob:new-secret@broker.example:8090".into()];
        assert_eq!(before, config.outbox_route_fingerprint());
        config.topology.stream_name = "other-stream".into();
        assert_ne!(before, config.outbox_route_fingerprint());
    }

    #[test]
    fn route_fingerprint_tracks_replication_and_retention_policy() {
        let mut config = IggyConfig::default();
        let original = config.outbox_route_fingerprint();
        config.topology.replication_factor = 2;
        assert_ne!(original, config.outbox_route_fingerprint());

        config.topology.replication_factor = 1;
        config.retention.domain_max_age_days += 1;
        assert_ne!(original, config.outbox_route_fingerprint());

        config.retention.domain_max_age_days -= 1;
        config.topology.durability = TopicDurability::Replicated;
        assert_ne!(original, config.outbox_route_fingerprint());

        config.topology.durability = TopicDurability::Persisted;
        config.topology.consumer_offset_durability = TopicDurability::Replicated;
        assert_ne!(original, config.outbox_route_fingerprint());
    }

    #[test]
    fn zero_retention_means_unbounded() {
        let mut config = IggyConfig::default();
        config.retention.domain_max_age_days = 0;
        config.retention.domain_max_size_gb = 0;
        config.retention.system_max_age_days = 0;
        config.retention.dlq_max_age_days = 0;

        let options = config.topic_options();
        assert_eq!(options["domain"].message_expiry_micros, None);
        assert_eq!(options["domain"].max_topic_size_bytes, None);
        assert_eq!(options["system"].message_expiry_micros, None);
        assert_eq!(options["dlq"].message_expiry_micros, None);
    }

    #[test]
    fn topology_config_defaults_to_persisted_durability() {
        let topology: TopologyConfig = serde_json::from_str(
            r#"{"stream_name":"rustok","domain_partitions":8,"replication_factor":1}"#,
        )
        .unwrap();
        assert_eq!(topology.durability, TopicDurability::Persisted);
        assert_eq!(
            topology.consumer_offset_durability,
            TopicDurability::Persisted
        );
    }

    #[test]
    fn retention_duration_overflow_is_rejected() {
        let mut config = IggyConfig::default();
        config.retention.domain_max_age_days = u32::MAX;
        assert!(config.validate().is_err());
    }

    #[test]
    fn partial_retention_config_uses_documented_defaults() {
        let parsed: RetentionConfig =
            serde_json::from_str(r#"{"domain_max_age_days":12}"#).unwrap();
        assert_eq!(parsed.domain_max_age_days, 12);
        assert_eq!(parsed.domain_max_size_gb, 10);
        assert_eq!(parsed.system_max_age_days, 7);
        assert_eq!(parsed.dlq_max_age_days, 365);
    }

    #[test]
    fn validate_rejects_invalid_topology() {
        let mut config = IggyConfig::default();
        config.topology.domain_partitions = 0;
        assert!(config.validate().is_err());

        config.topology.domain_partitions = 8;
        config.topology.replication_factor = 0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn iggy_config_defaults() {
        let config = IggyConfig::default();

        assert_eq!(config.mode, IggyMode::Bundled);
        assert_eq!(config.serialization, SerializationFormat::Json);
        assert_eq!(config.topology.stream_name, "rustok");
        assert_eq!(config.topology.domain_partitions, 8);
    }

    #[test]
    fn iggy_mode_display() {
        assert_eq!(IggyMode::Bundled.to_string(), "bundled");
        assert_eq!(IggyMode::External.to_string(), "external");
    }

    #[test]
    fn serialization_format_display() {
        assert_eq!(SerializationFormat::Json.to_string(), "json");
        assert_eq!(SerializationFormat::MessagePack.to_string(), "messagepack");
    }

    #[test]
    fn local_config_defaults() {
        let config = BundledConfig::default();

        assert_eq!(config.executable, "iggy-server");
        assert_eq!(config.data_dir, "./data/iggy-v010");
        assert_eq!(config.tcp_port, 8090);
        assert_eq!(config.http_port, 3000);
    }

    #[test]
    fn debug_output_redacts_external_and_bundled_credentials() {
        let mut config = IggyConfig::default();
        config.external.addresses =
            vec!["iggy://address-user:address-password@broker.example:8090".to_string()];
        config.external.username = "iggy-user-secret".to_string();
        config.external.password = "iggy-password-secret".to_string();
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
            "address-user",
            "address-password",
            "iggy-user-secret",
            "iggy-password-secret",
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
    fn remote_config_defaults() {
        let config = ExternalConfig::default();

        assert_eq!(config.addresses, vec!["127.0.0.1:8090"]);
        assert_eq!(config.protocol, "tcp");
        assert_eq!(config.username, "iggy");
        assert!(!config.tls_enabled);
    }

    #[test]
    fn config_to_connector_config_local() {
        let iggy_config = IggyConfig {
            mode: IggyMode::Bundled,
            bundled: BundledConfig {
                tcp_port: 18090,
                ..Default::default()
            },
            external: ExternalConfig {
                addresses: vec!["external.example:4443".into()],
                protocol: "quic".into(),
                tls_enabled: true,
                tls_domain: Some("external.example".into()),
                ..Default::default()
            },
            ..Default::default()
        };

        let connector_config: ConnectorConfig = (&iggy_config).into();

        assert_eq!(connector_config.mode, ConnectorMode::Bundled);
        assert_eq!(connector_config.external.addresses, ["127.0.0.1:18090"]);
        assert_eq!(connector_config.external.protocol, "tcp");
        assert!(!connector_config.external.tls_enabled);
        assert!(connector_config.external.tls_domain.is_none());
        assert!(connector_config.external.tls_ca_file.is_none());
        assert_eq!(connector_config.stream_name, "rustok");
        assert_eq!(connector_config.partitions, 8);
        let domain = connector_config.topic_options.get("domain").unwrap();
        assert_eq!(
            domain.message_expiry_micros,
            Some(30 * IggyConfig::MICROS_PER_DAY)
        );
        assert_eq!(
            domain.max_topic_size_bytes,
            Some(10 * IggyConfig::BYTES_PER_GB)
        );
        assert_eq!(domain.durability, TopicDurability::Persisted);
        assert_eq!(
            domain.consumer_offset_durability,
            TopicDurability::Persisted
        );
        assert_eq!(
            connector_config.topic_options["system"].message_expiry_micros,
            Some(7 * IggyConfig::MICROS_PER_DAY)
        );
        assert_eq!(
            connector_config.topic_options["dlq"].message_expiry_micros,
            Some(365 * IggyConfig::MICROS_PER_DAY)
        );
        assert_eq!(
            connector_config.topic_options["module-build"].message_expiry_micros,
            None
        );
    }

    #[test]
    fn config_to_connector_config_remote() {
        let iggy_config = IggyConfig {
            mode: IggyMode::External,
            external: ExternalConfig {
                addresses: vec!["192.168.1.1:8090".to_string()],
                username: "admin".to_string(),
                password: "secret".to_string(),
                tls_enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };

        let connector_config: ConnectorConfig = (&iggy_config).into();

        assert_eq!(connector_config.mode, ConnectorMode::External);
        assert_eq!(
            connector_config.external.addresses,
            vec!["192.168.1.1:8090"]
        );
        assert!(connector_config.external.tls_enabled);
    }

    #[test]
    fn config_serialization_roundtrip() {
        let config = IggyConfig {
            mode: IggyMode::External,
            serialization: SerializationFormat::MessagePack,
            topology: TopologyConfig {
                stream_name: "custom-stream".to_string(),
                domain_partitions: 16,
                replication_factor: 3,
                durability: TopicDurability::Persisted,
                consumer_offset_durability: TopicDurability::Persisted,
            },
            ..Default::default()
        };

        let json = serde_json::to_string(&config).unwrap();
        let parsed: IggyConfig = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.mode, IggyMode::External);
        assert_eq!(parsed.serialization, SerializationFormat::MessagePack);
        assert_eq!(parsed.topology.stream_name, "custom-stream");
        assert_eq!(parsed.topology.domain_partitions, 16);
    }
}
