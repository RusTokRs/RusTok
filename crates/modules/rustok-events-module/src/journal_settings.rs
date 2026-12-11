use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct IggyJournalSettings {
    pub host: String,
    #[serde(default = "default_postgres_port")]
    pub port: u16,
    pub database: String,
    pub user: String,
    pub password_env: Option<String>,
    pub slot: String,
    pub publication: String,
    pub tls_ca_file: Option<std::path::PathBuf>,
    #[serde(default)]
    pub disable_tls: bool,
    /// Additional owner groups that must complete each topic before returning to Outbox.
    #[serde(default)]
    pub required_consumer_groups: std::collections::BTreeMap<String, Vec<String>>,
}

fn default_postgres_port() -> u16 {
    5432
}

#[cfg(feature = "iggy-publisher")]
use rustok_core::{Error, Result};
#[cfg(feature = "iggy-publisher")]
use rustok_iggy::{
    IggyTransport,
    postgres_journal::{
        JOURNAL_MODULE_GROUP, PostgresEventJournal, PostgresJournalTransport, ReplicationConfig,
        TlsConfig,
    },
};

/// Construct the journal writer; broker admission remains a separate step.
#[cfg(feature = "iggy-publisher")]
pub fn journal_transport(
    db: &sea_orm::DatabaseConnection,
    settings: &IggyJournalSettings,
) -> Result<std::sync::Arc<PostgresJournalTransport>> {
    Ok(std::sync::Arc::new(PostgresJournalTransport::new(
        db.clone(),
        PostgresEventJournal::new(&settings.slot)?,
    )?))
}

/// Admit standalone journal delivery only after any existing SQL queue has
/// settled. A fresh journal installation need not create that queue at all.
#[cfg(feature = "iggy-worker")]
pub async fn verify_outbox_drain_for_iggy(
    db: &sea_orm::DatabaseConnection,
) -> rustok_core::Result<()> {
    if sea_orm_migration::SchemaManager::new(db)
        .has_table("sys_events")
        .await?
    {
        rustok_outbox_storage::drain::verify_standalone_drain(db).await?;
    }
    Ok(())
}

/// Resolve the configured PostgreSQL replication connection without exposing
/// credentials in validation errors.
#[cfg(feature = "iggy-publisher")]
pub fn iggy_journal_replication(settings: &IggyJournalSettings) -> Result<ReplicationConfig> {
    if [&settings.host, &settings.user, &settings.database]
        .iter()
        .any(|value| value.trim().is_empty() || value.trim() != *value)
        || settings.port == 0
        || (settings.disable_tls && settings.tls_ca_file.is_some())
    {
        return Err(Error::Validation(
            "invalid PostgreSQL replication connection settings".into(),
        ));
    }
    let password = settings
        .password_env
        .as_ref()
        .map(|name| {
            std::env::var(name).map_err(|_| {
                Error::Validation("replication password environment variable is unavailable".into())
            })
        })
        .transpose()?
        .unwrap_or_default();
    let tls = if settings.disable_tls {
        TlsConfig::disabled()
    } else {
        TlsConfig::verify_full(settings.tls_ca_file.clone())
    };
    let mut replication = ReplicationConfig::new(
        &settings.host,
        &settings.user,
        password,
        &settings.database,
        &settings.slot,
        settings.publication.clone(),
    )
    .with_tls(tls);
    replication.port = settings.port;
    Ok(replication)
}

/// Admit an initialized journal without opening a broker connection.
#[cfg(feature = "iggy-publisher")]
pub async fn verify_iggy_journal(
    db: &sea_orm::DatabaseConnection,
    settings: &IggyJournalSettings,
) -> Result<()> {
    if db.get_database_backend() != sea_orm::DbBackend::Postgres {
        return Err(Error::Validation(
            "The Iggy event journal requires PostgreSQL".into(),
        ));
    }
    iggy_journal_replication(settings)?;
    PostgresEventJournal::new(&settings.slot)?
        .verify_initialized_checkpoint(db, &settings.publication)
        .await?;
    Ok(())
}

/// Admit an existing journal/broker route, or allow the designated worker
/// host to initialize an empty dedicated stream. This does not start workers
/// or bind the journal; the host retains connector lifecycle ownership.
#[cfg(feature = "iggy-publisher")]
pub async fn admit_iggy_publisher_route(
    transport: &PostgresJournalTransport,
    publication: &str,
    broker: &IggyTransport,
    can_initialize: bool,
) -> Result<()> {
    let bound = transport
        .verify_publisher_route(publication, broker)
        .await?;
    if !bound {
        if !can_initialize {
            return Err(rustok_core::Error::Validation(
                "Start the Iggy journal worker before serving traffic".into(),
            ));
        }
        verify_empty_journal_stream(broker).await?;
    }
    Ok(())
}

/// Read-only readiness of the currently admitted publisher route. A configured
/// but unbound journal is not ready, even on a host that may initialize it.
#[cfg(feature = "iggy-publisher")]
pub async fn check_iggy_publisher_readiness(
    transport: &PostgresJournalTransport,
    replication: &ReplicationConfig,
    broker: &IggyTransport,
) -> std::result::Result<(), String> {
    let [publication] = replication.publication.names() else {
        return Err("Iggy journal publication is invalid".to_string());
    };
    let bound = transport
        .verify_publisher_route(publication, broker)
        .await
        .map_err(|error| {
            tracing::debug!(%error, "Iggy journal readiness check failed");
            "Iggy journal or broker route is unavailable".to_string()
        })?;
    bound
        .then_some(())
        .ok_or_else(|| "Iggy journal has no admitted broker".to_string())
}

#[cfg(feature = "iggy-publisher")]
async fn verify_empty_journal_stream(broker: &IggyTransport) -> rustok_core::Result<()> {
    use rustok_iggy::producer::event_topic;
    let topics: std::collections::BTreeSet<_> = rustok_events::event_schemas()
        .map(|schema| event_topic(schema.event_type))
        .collect();
    for topic in topics {
        broker
            .open_persistent_contract_consumer_group(JOURNAL_MODULE_GROUP, topic)
            .await?
            .shutdown()
            .await?;
        let boundary = broker
            .capture_cutover_boundary(JOURNAL_MODULE_GROUP, topic)
            .await?;
        if boundary.offsets().values().any(Option::is_some) {
            return Err(rustok_core::Error::Validation(
                "First journal activation requires an empty dedicated Iggy stream".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "iggy-publisher"))]
mod tests {
    use super::*;

    fn settings() -> IggyJournalSettings {
        IggyJournalSettings {
            host: "localhost".into(),
            port: 5432,
            database: "rustok".into(),
            user: "rustok".into(),
            password_env: None,
            slot: "events".into(),
            publication: "events".into(),
            tls_ca_file: None,
            disable_tls: false,
            required_consumer_groups: Default::default(),
        }
    }

    #[test]
    fn rejects_invalid_replication_settings_before_connection() {
        let mut settings = settings();
        settings.host = " localhost".into();
        assert!(iggy_journal_replication(&settings).is_err());
        settings.host = "localhost".into();
        settings.port = 0;
        assert!(iggy_journal_replication(&settings).is_err());
        settings.port = 5432;
        settings.disable_tls = true;
        settings.tls_ca_file = Some("ca.pem".into());
        assert!(iggy_journal_replication(&settings).is_err());
        settings.tls_ca_file = None;
        assert!(iggy_journal_replication(&settings).is_ok());
    }

    #[cfg(feature = "iggy-worker")]
    #[tokio::test]
    async fn standalone_iggy_drain_admission_checks_existing_queue_without_relay() {
        use rustok_core::events::EventTransport;
        use rustok_outbox_storage::{OutboxTransport, SysEventsMigration};
        use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        verify_outbox_drain_for_iggy(&db).await.unwrap();
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        verify_outbox_drain_for_iggy(&db).await.unwrap();

        let event = rustok_core::events::EventEnvelope::new(
            rustok_core::generate_id(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: rustok_core::generate_id(),
            },
        );
        let id = event.id;
        OutboxTransport::new(db.clone())
            .publish(event)
            .await
            .unwrap();
        let error = verify_outbox_drain_for_iggy(&db).await.unwrap_err();
        assert!(error.to_string().contains(&id.to_string()));
        assert!(error.to_string().contains("pending status"));
    }

    #[tokio::test]
    async fn journal_writer_constructor_rejects_sqlite() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let error = journal_transport(&db, &settings())
            .err()
            .expect("journal transport requires PostgreSQL");
        assert!(error.to_string().contains("requires PostgreSQL"));
    }

    #[tokio::test]
    async fn journal_admission_rejects_sqlite() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let error = verify_iggy_journal(&db, &settings()).await.unwrap_err();
        assert!(error.to_string().contains("requires PostgreSQL"));
    }
}
