//! Persistence for the connector-owned global configuration. Other modules
//! receive a minimal projection, not a SeaORM entity or storage transaction.
//! The Events control plane validates resolved configuration and credentials
//! before this trusted owner write is admitted.

use crate::{ConnectorConfig, ExternalConnector, IggyConnector};
use rustok_api::{PortContext, PortError};
use rustok_iggy_connector_ports::*;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait, Set, TransactionTrait,
    sea_query::OnConflict,
};
use std::time::Duration;
use uuid::Uuid;

mod entity {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "iggy_connector_settings")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: i32,
        pub mode: String,
        pub external_addresses: Json,
        pub external_username: String,
        pub password_resolver: Option<String>,
        pub password_key: Option<String>,
        pub secret_tenant_id: Option<Uuid>,
        pub tls_enabled: bool,
        pub tls_domain: Option<String>,
        pub updated_by: Option<Uuid>,
        pub created_at: DateTimeWithTimeZone,
        pub updated_at: DateTimeWithTimeZone,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

const SINGLETON_ID: i32 = CONNECTOR_SETTINGS_SINGLETON_ID;

async fn read_connector_settings(
    db: &impl ConnectionTrait,
) -> Result<Option<StoredConnectorSettings>, DbErr> {
    Ok(entity::Entity::find_by_id(SINGLETON_ID)
        .one(db)
        .await?
        .map(|row| StoredConnectorSettings {
            mode: row.mode,
            external_addresses: row.external_addresses,
            external_username: row.external_username,
            password_resolver: row.password_resolver,
            password_key: row.password_key,
            secret_tenant_id: row.secret_tenant_id,
            tls_enabled: row.tls_enabled,
            tls_domain: row.tls_domain,
            updated_by: row.updated_by,
        }))
}

/// Atomically persist a trusted validated settings update. Switching to
/// bundled mode keeps the last external credentials' reference and owner.
/// Never rewrite created_at on repeated saves.
async fn save_validated_connector_settings(
    db: &impl ConnectionTrait,
    update: ConnectorSettingsUpdate,
    actor_id: Uuid,
) -> Result<(), DbErr> {
    use entity::Column;
    let now: chrono::DateTime<chrono::FixedOffset> = chrono::Utc::now().into();
    let mut settings = entity::ActiveModel {
        id: Set(SINGLETON_ID),
        mode: Set("bundled".into()),
        external_addresses: Set(serde_json::json!([])),
        external_username: Set(String::new()),
        tls_enabled: Set(false),
        updated_by: Set(Some(actor_id)),
        created_at: Set(now),
        updated_at: Set(now),
        ..Default::default()
    };
    let mut columns = vec![Column::Mode, Column::UpdatedBy, Column::UpdatedAt];
    if let ConnectorSettingsUpdate::External(external) = update {
        settings.mode = Set("external".into());
        settings.external_addresses = Set(serde_json::json!(external.addresses));
        settings.external_username = Set(external.username);
        settings.password_resolver = Set(Some(external.password_resolver));
        settings.password_key = Set(Some(external.password_key));
        settings.secret_tenant_id = Set(Some(external.secret_tenant_id));
        settings.tls_enabled = Set(external.tls_enabled);
        settings.tls_domain = Set(external.tls_domain);
        columns.extend([
            Column::ExternalAddresses,
            Column::ExternalUsername,
            Column::PasswordResolver,
            Column::PasswordKey,
            Column::SecretTenantId,
            Column::TlsEnabled,
            Column::TlsDomain,
        ]);
    }
    entity::Entity::insert(settings)
        .on_conflict(
            OnConflict::column(Column::Id)
                .update_columns(columns)
                .to_owned(),
        )
        .exec_without_returning(db)
        .await?;
    Ok(())
}

/// The defining native implementation. The host selects an instance bound
/// to the settings database; the caller never receives entity/SQL authority.
pub struct NativeIggyConnectorSettings {
    db: DatabaseConnection,
}

impl NativeIggyConnectorSettings {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

fn db_error(_: DbErr) -> PortError {
    PortError::unavailable(
        "iggy.settings_storage_unavailable",
        "cannot access connector settings storage",
    )
}

fn deadline(context: &PortContext) -> Result<tokio::time::Instant, PortError> {
    tokio::time::Instant::now()
        .checked_add(Duration::from_millis(
            context.deadline_ms.unwrap_or_default(),
        ))
        .ok_or_else(|| {
            PortError::validation(
                "iggy.settings_deadline_invalid",
                "connector settings deadline outside supported range",
            )
        })
}

fn elapsed() -> PortError {
    PortError::timeout(
        "iggy.settings_deadline_exceeded",
        "connector settings deadline exceeded",
    )
}

#[async_trait::async_trait]
impl IggyConnectorSettingsPort for NativeIggyConnectorSettings {
    type Config = ConnectorConfig;

    async fn read(
        &self,
        context: PortContext,
    ) -> Result<ConnectorSettingsReadProjection, PortError> {
        require_connector_settings_read(&context)?;
        let stored =
            tokio::time::timeout_at(deadline(&context)?, read_connector_settings(&self.db))
                .await
                .map_err(|_| elapsed())?
                .map_err(db_error)?;
        Ok(ConnectorSettingsReadProjection {
            singleton_id: SINGLETON_ID,
            stored,
        })
    }

    async fn save(
        &self,
        context: PortContext,
        request: ConnectorSettingsWriteRequest,
    ) -> Result<ConnectorSettingsWriteProjection, PortError> {
        request.validate(&context)?;
        let expires = deadline(&context)?;
        let txn = match self.db.get_database_backend() {
            DbBackend::Postgres => {
                self.db
                    .begin_with_config(Some(sea_orm::IsolationLevel::ReadCommitted), None)
                    .await
            }
            DbBackend::Sqlite => self.db.begin().await,
            _ => {
                return Err(PortError::validation(
                    "iggy.settings_backend_invalid",
                    "unsupported connector settings database",
                ));
            }
        }
        .map_err(db_error)?;
        let result = async {
            // Serialize the global singleton, including first insert. Bundled
            // must preserve exactly the external reference present at admission.
            match txn.get_database_backend() {
                DbBackend::Postgres => txn
                    .execute_unprepared(
                        "LOCK TABLE iggy_connector_settings IN SHARE ROW EXCLUSIVE MODE NOWAIT",
                    )
                    .await
                    .map_err(db_error)?,
                DbBackend::Sqlite => txn
                    .execute_unprepared("UPDATE iggy_connector_settings SET id = id WHERE 1 = 0")
                    .await
                    .map_err(db_error)?,
                _ => {
                    return Err(PortError::validation(
                        "iggy.settings_backend_invalid",
                        "unsupported connector settings database",
                    ));
                }
            };
            if tokio::time::Instant::now() >= expires {
                return Err(elapsed());
            }
            let before = read_connector_settings(&txn).await.map_err(db_error)?;
            save_validated_connector_settings(&txn, request.update.clone(), request.actor_id)
                .await
                .map_err(db_error)?;
            let stored = read_connector_settings(&txn)
                .await
                .map_err(db_error)?
                .ok_or_else(|| {
                    PortError::conflict(
                        "iggy.settings_write_mismatch",
                        "connector settings missing after update",
                    )
                })?;
            let projection = ConnectorSettingsWriteProjection {
                singleton_id: SINGLETON_ID,
                request: request.clone(),
                before,
                stored,
            };
            projection.validate(&request)?;
            if tokio::time::Instant::now() >= expires {
                return Err(elapsed());
            }
            Ok(projection)
        }
        .await;
        match result {
            Ok(projection) => {
                txn.commit().await.map_err(db_error)?;
                Ok(projection)
            }
            Err(error) => {
                txn.rollback().await.map_err(db_error)?;
                Err(error)
            }
        }
    }

    fn bundled_supported(&self) -> bool {
        crate::bundled_runtime_supported()
    }
    fn validate_external(&self, config: &ConnectorConfig) -> Result<(), PortError> {
        if config.external.password.is_empty() {
            return Err(PortError::validation(
                "iggy.settings_invalid",
                "external password is not configured",
            ));
        }
        config
            .external
            .validate_connection_settings()
            .map_err(|error| PortError::validation("iggy.settings_invalid", error.to_string()))
    }

    async fn probe_external(&self, config: &ConnectorConfig) -> Result<(), PortError> {
        self.validate_external(config)?;
        let connector = ExternalConnector::new();
        const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
        let result = tokio::time::timeout(CHECK_TIMEOUT, connector.connect(config)).await;
        let cleanup = tokio::time::timeout(CHECK_TIMEOUT, connector.shutdown()).await;
        // Preserve cleanup failure even if connect failed or timed out.
        if !matches!(cleanup, Ok(Ok(()))) {
            return Err(PortError::unavailable(
                "iggy.settings_probe_cleanup_failed",
                "External Iggy connection check could not close the probe connection.",
            ));
        }
        match result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(PortError::validation(
                "iggy.settings_probe_failed",
                "Unable to connect to external Iggy. Check the addresses, credentials and TLS settings.",
            )),
            Err(_) => Err(PortError::timeout(
                "iggy.settings_probe_timeout",
                "External Iggy connection check timed out.",
            )),
        }
    }
}
