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
use rustok_iggy::postgres_journal::{PostgresEventJournal, ReplicationConfig, TlsConfig};

/// Resolve the configured PostgreSQL replication connection without exposing
/// credentials in validation errors.
#[cfg(feature = "iggy-publisher")]
pub fn iggy_journal_replication(
    settings: &IggyJournalSettings,
) -> Result<ReplicationConfig> {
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
    use sea_orm::ConnectionTrait;
    if db.get_database_backend() != sea_orm::DbBackend::Postgres {
        return Err(Error::Validation("The Iggy event journal requires PostgreSQL".into()));
    }
    iggy_journal_replication(settings)?;
    PostgresEventJournal::new(&settings.slot)?
        .verify_initialized_checkpoint(db, &settings.publication)
        .await?;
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

    #[tokio::test]
    async fn journal_admission_rejects_sqlite() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let error = verify_iggy_journal(&db, &settings()).await.unwrap_err();
        assert!(error.to_string().contains("requires PostgreSQL"));
    }
}
