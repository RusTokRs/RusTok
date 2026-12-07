//! Integration tests for rustok-iggy module.
//!
//! These tests require a running Iggy backend or use mock implementations.

use rustok_iggy::config::{IggyConfig, IggyMode, SerializationFormat};
use rustok_iggy::transport::IggyTransport;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[tokio::test]
#[ignore = "Integration test requires running iggy backend"]
async fn test_iggy_transport_lifecycle() -> TestResult<()> {
    let config = IggyConfig {
        mode: IggyMode::Bundled,
        serialization: SerializationFormat::Json,
        ..IggyConfig::default()
    };

    let transport = IggyTransport::new(config).await?;
    transport.shutdown().await?;

    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated Iggy broker at RUSTOK_IGGY_EXTERNAL_TEST_ADDRESS"]
async fn test_iggy_transport_remote_mode() -> TestResult<()> {
    use std::time::Duration;

    use iggy::prelude::{Client, Identifier, IggyClient, StreamClient, TopicClient};
    use rustok_core::events::EventTransport;
    use rustok_events::{DomainEvent, EventEnvelope};
    use rustok_iggy::config::{ExternalConfig, TopologyConfig};
    use tokio::net::TcpSocket;
    use tokio::time::timeout;
    use uuid::Uuid;

    let address = std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_ADDRESS")?;
    let username =
        std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_USERNAME").unwrap_or_else(|_| "iggy".to_owned());
    let password =
        std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_PASSWORD").unwrap_or_else(|_| "iggy".to_owned());
    let stream_name = format!("route-probe-{}", Uuid::new_v4().simple());
    // Reserve an address that refuses TCP connections until this test ends.
    let unavailable = TcpSocket::new_v4()?;
    unavailable.bind("127.0.0.1:0".parse()?)?;
    let config = IggyConfig {
        mode: IggyMode::External,
        serialization: SerializationFormat::Json,
        external: ExternalConfig {
            addresses: vec![unavailable.local_addr()?.to_string(), address.clone()],
            username: username.clone(),
            password: password.clone(),
            ..ExternalConfig::default()
        },
        topology: TopologyConfig {
            stream_name: stream_name.clone(),
            ..TopologyConfig::default()
        },
        ..IggyConfig::default()
    };

    let transport = timeout(Duration::from_secs(30), IggyTransport::new(config.clone())).await??;
    assert!(transport.is_connected());
    transport.verify_admitted_route().await?;
    let original_route = transport.admitted_route_fingerprint().to_owned();
    transport.shutdown().await?;
    assert!(!transport.is_connected());

    let reopened = timeout(Duration::from_secs(30), IggyTransport::new(config.clone())).await??;
    assert_eq!(reopened.admitted_route_fingerprint(), original_route);
    reopened.verify_admitted_route().await?;

    // Replace only the topic created for this test, using the broker API to
    // simulate an operator rebuilding topology outside the transport.
    let sdk =
        IggyClient::from_connection_string(&format!("iggy://{username}:{password}@{address}"))?;
    sdk.connect().await?;
    let stream = Identifier::named(&stream_name)?;
    let topic = Identifier::named("domain")?;
    sdk.delete_topic(&stream, &topic).await?;
    let replacement = timeout(Duration::from_secs(30), IggyTransport::new(config)).await??;
    assert_ne!(replacement.admitted_route_fingerprint(), original_route);
    replacement.verify_admitted_route().await?;
    assert!(reopened.verify_admitted_route().await.is_err());
    let event = EventEnvelope::new(
        Uuid::new_v4(),
        None,
        DomainEvent::UserLoggedIn {
            user_id: Uuid::new_v4(),
        },
    );
    let refused = reopened
        .publish(event.clone())
        .await
        .expect_err("old route must refuse publication");
    assert!(refused.to_string().contains("incarnation changed"));
    replacement.publish(event).await?;
    reopened.shutdown().await?;
    replacement.shutdown().await?;
    sdk.delete_stream(&stream).await?;
    sdk.shutdown().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "Integration test requires running iggy backend"]
async fn test_iggy_transport_message_pack() -> TestResult<()> {
    let config = IggyConfig {
        mode: IggyMode::Bundled,
        serialization: SerializationFormat::MessagePack,
        ..IggyConfig::default()
    };

    let transport = IggyTransport::new(config).await?;
    transport.shutdown().await?;

    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated Iggy broker or bundled executable"]
async fn paused_cutover_initializes_only_the_reviewed_offsets() -> TestResult<()> {
    use std::time::Duration;

    use rustok_core::events::EventTransport;
    use rustok_events::{DomainEvent, EventEnvelope};
    use rustok_iggy::{
        config::{ExternalConfig, TopologyConfig},
        partition_key, tenant_partition_index,
    };
    use uuid::Uuid;

    const GROUP: &str = "cutover";
    const TOPIC: &str = "domain";
    let address = std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_ADDRESS")?;
    let mut config = IggyConfig {
        mode: IggyMode::External,
        external: ExternalConfig {
            addresses: vec![address.clone()],
            username: std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_USERNAME")
                .unwrap_or_else(|_| "iggy".to_owned()),
            password: std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_PASSWORD")
                .unwrap_or_else(|_| "iggy".to_owned()),
            ..Default::default()
        },
        topology: TopologyConfig {
            stream_name: format!("cutover-{}", Uuid::new_v4().simple()),
            domain_partitions: 2,
            ..Default::default()
        },
        ..Default::default()
    };
    if let Ok(executable) = std::env::var("RUSTOK_IGGY_RECOVERY_TEST_BUNDLED_EXECUTABLE") {
        config.mode = IggyMode::Bundled;
        config.bundled.executable = executable;
        config.bundled.data_dir = std::env::var("RUSTOK_IGGY_RECOVERY_TEST_BUNDLED_DATA_DIR")?;
        config.bundled.tcp_port = address.parse::<std::net::SocketAddr>()?.port();
        config.bundled.http_port = 0;
        config.bundled.environment.extend([
            ("IGGY_QUIC_ENABLED".into(), "false".into()),
            ("IGGY_WEBSOCKET_ENABLED".into(), "false".into()),
        ]);
    }
    let broker =
        tokio::time::timeout(Duration::from_secs(15), IggyTransport::new(config)).await??;
    let group = broker
        .open_persistent_contract_consumer_group(GROUP, TOPIC)
        .await?;
    assert!(broker.capture_cutover_boundary(GROUP, TOPIC).await.is_err());
    group.shutdown().await?;
    let empty = broker.capture_cutover_boundary(GROUP, TOPIC).await?;
    assert_eq!(empty.offsets().len(), 2);
    assert!(empty.offsets().values().all(Option::is_none));
    broker.initialize_cutover(&empty).await?;
    assert!(
        broker
            .committed_group_offsets(GROUP, TOPIC)
            .await?
            .is_empty()
    );

    let tenant = Uuid::new_v4();
    let event_for = |tenant| {
        EventEnvelope::new(
            tenant,
            None,
            DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        )
    };
    broker.publish(event_for(tenant)).await?;
    assert!(broker.initialize_cutover(&empty).await.is_err());
    assert!(
        broker
            .committed_group_offsets(GROUP, TOPIC)
            .await?
            .is_empty()
    );
    let zero = broker.capture_cutover_boundary(GROUP, TOPIC).await?;
    let (&partition, _) = zero
        .offsets()
        .iter()
        .find(|(_, offset)| **offset == Some(0))
        .unwrap();
    broker.initialize_cutover(&zero).await?;
    assert_eq!(
        broker.committed_group_offsets(GROUP, TOPIC).await?,
        [(partition, 0)].into()
    );
    let saved = serde_json::to_string(&zero)?;
    broker
        .initialize_cutover(&serde_json::from_str(&saved)?)
        .await?;

    let other_tenant = (1..=32)
        .map(Uuid::from_u128)
        .find(|tenant| tenant_partition_index(&partition_key(*tenant), 2).unwrap() + 1 != partition)
        .unwrap();
    broker.publish(event_for(other_tenant)).await?;
    let partial = broker.capture_cutover_boundary(GROUP, TOPIC).await?;
    broker.initialize_cutover(&partial).await?;
    let initialized = [(1, 0), (2, 0)].into();
    assert_eq!(
        broker.committed_group_offsets(GROUP, TOPIC).await?,
        initialized
    );

    let event = event_for(tenant);
    broker.publish(event.clone()).await?;
    let later = broker.capture_cutover_boundary(GROUP, TOPIC).await?;
    assert_eq!(later.offsets().get(&partition), Some(&Some(1)));
    assert!(broker.initialize_cutover(&later).await.is_err());
    assert_eq!(
        broker.committed_group_offsets(GROUP, TOPIC).await?,
        initialized
    );
    let resumed = broker
        .open_persistent_contract_consumer_group(GROUP, TOPIC)
        .await?;
    let consumed = tokio::time::timeout(Duration::from_secs(15), resumed.receive())
        .await??
        .unwrap();
    assert_eq!(consumed.envelope.id(), event.id);
    assert_eq!(consumed.offset(), Some(1));
    resumed.acknowledge(&consumed).await?;
    resumed.shutdown().await?;
    broker.shutdown().await?;
    Ok(())
}

mod config_tests {
    use rustok_iggy::config::{
        BundledConfig, ExternalConfig, IggyConfig, IggyMode, RetentionConfig, SerializationFormat,
        TopologyConfig,
    };

    #[test]
    fn config_serialization_roundtrip() {
        let original = IggyConfig {
            mode: IggyMode::External,
            serialization: SerializationFormat::MessagePack,
            bundled: BundledConfig {
                executable: "iggy-server".to_string(),
                arguments: Vec::new(),
                environment: Default::default(),
                data_dir: "/custom/data".to_string(),
                tcp_port: 9000,
                http_port: 4000,
                startup_timeout_ms: 1_000,
                shutdown_timeout_ms: 1_000,
            },
            external: ExternalConfig {
                addresses: vec!["10.0.0.1:8090".to_string(), "10.0.0.2:8090".to_string()],
                protocol: "http".to_string(),
                username: "admin".to_string(),
                password: "secret".to_string(),
                tls_enabled: true,
                tls_domain: Some("iggy.internal".to_string()),
                tls_ca_file: Some("/etc/iggy/ca.pem".to_string()),
            },
            topology: TopologyConfig {
                stream_name: "production".to_string(),
                domain_partitions: 32,
                replication_factor: 3,
                ..TopologyConfig::default()
            },
            retention: RetentionConfig {
                domain_max_age_days: 90,
                domain_max_size_gb: 100,
                system_max_age_days: 30,
                dlq_max_age_days: 365,
            },
        };

        let json = serde_json::to_string(&original).unwrap();
        let parsed: IggyConfig = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.mode, IggyMode::External);
        assert_eq!(parsed.serialization, SerializationFormat::MessagePack);
        assert_eq!(parsed.topology.stream_name, "production");
        assert_eq!(parsed.topology.domain_partitions, 32);
        assert_eq!(parsed.external.addresses.len(), 2);
        assert!(parsed.external.tls_enabled);
        assert_eq!(parsed.external.tls_domain.as_deref(), Some("iggy.internal"));
        assert_eq!(
            parsed.external.tls_ca_file.as_deref(),
            Some("/etc/iggy/ca.pem")
        );
    }

    #[test]
    fn config_yaml_parsing() {
        let yaml = r#"
mode: external
serialization: json
topology:
  stream_name: test-stream
  domain_partitions: 16
"#;

        let parsed: IggyConfig = serde_yaml::from_str(yaml).unwrap();

        assert_eq!(parsed.mode, IggyMode::External);
        assert_eq!(parsed.serialization, SerializationFormat::Json);
        assert_eq!(parsed.topology.stream_name, "test-stream");
        assert_eq!(parsed.topology.domain_partitions, 16);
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
    fn remote_config_defaults() {
        let config = ExternalConfig::default();

        assert_eq!(config.addresses, vec!["127.0.0.1:8090"]);
        assert_eq!(config.protocol, "tcp");
        assert!(!config.tls_enabled);
    }
}

mod serialization_tests {
    use rustok_core::events::{DomainEvent, EventEnvelope};
    use rustok_iggy::config::SerializationFormat;
    use rustok_iggy::serialization::{EventSerializer, JsonSerializer, MessagePackSerializer};
    use uuid::Uuid;

    fn create_test_envelope() -> EventEnvelope {
        EventEnvelope::new(
            Uuid::new_v4(),
            Some(Uuid::new_v4()),
            DomainEvent::NodeCreated {
                node_id: Uuid::new_v4(),
                kind: "article".to_string(),
                author_id: None,
            },
        )
    }

    #[test]
    fn json_serializer_format() {
        let serializer = JsonSerializer;
        assert_eq!(serializer.format(), SerializationFormat::Json);
    }

    #[test]
    fn message_pack_serializer_format() {
        let serializer = MessagePackSerializer;
        assert_eq!(serializer.format(), SerializationFormat::MessagePack);
    }

    #[test]
    fn json_serialization_works() {
        let serializer = JsonSerializer;
        let envelope = create_test_envelope();

        let result = serializer.serialize(&envelope);
        assert!(result.is_ok());

        let bytes = result.unwrap();
        assert!(!bytes.is_empty());
    }

    #[test]
    fn message_pack_serialization_works() {
        let serializer = MessagePackSerializer;
        let envelope = create_test_envelope();

        let result = serializer.serialize(&envelope);
        assert!(result.is_ok());

        let bytes = result.unwrap();
        assert!(!bytes.is_empty());
    }
}

mod partitioning_tests {
    use rustok_iggy::partitioning::{partition_key, tenant_partition_index};
    use uuid::Uuid;

    #[test]
    fn partition_key_uses_tenant_id() {
        let tenant_id = Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap();
        let key = partition_key(tenant_id);

        assert_eq!(key, "550e8400-e29b-41d4-a716-446655440000");
    }

    #[test]
    fn partition_calculation_is_deterministic() {
        let key = "tenant-123";
        let p1 = tenant_partition_index(key, 8);
        let p2 = tenant_partition_index(key, 8);

        assert_eq!(p1, p2);
    }

    #[test]
    fn partition_is_within_range() {
        for i in 0..1000 {
            let key = format!("tenant-{}", i);
            let partition = tenant_partition_index(&key, 16).unwrap();
            assert!(partition < 16, "Partition {} out of range", partition);
        }
    }
}
