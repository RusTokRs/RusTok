//! Persistence for the connector-owned global configuration. Other modules
//! receive a minimal projection, not a SeaORM entity or storage transaction.
//! The Events control plane validates resolved configuration and credentials
//! before this trusted owner write is admitted.

use sea_orm::{ConnectionTrait, DbErr, EntityTrait, Set, sea_query::OnConflict};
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

const SINGLETON_ID: i32 = 1;

#[derive(Clone, Debug)]
pub struct StoredConnectorSettings {
    pub mode: String,
    pub external_addresses: serde_json::Value,
    pub external_username: String,
    pub password_resolver: Option<String>,
    pub password_key: Option<String>,
    pub secret_tenant_id: Option<Uuid>,
    pub tls_enabled: bool,
    pub tls_domain: Option<String>,
    pub updated_by: Option<Uuid>,
}

/// An externally validated secret reference, never the resolved password.
pub struct ExternalConnectorSettings {
    pub addresses: Vec<String>,
    pub username: String,
    pub password_resolver: String,
    pub password_key: String,
    pub secret_tenant_id: Uuid,
    pub tls_enabled: bool,
    pub tls_domain: Option<String>,
}

pub enum ConnectorSettingsUpdate {
    Bundled,
    External(ExternalConnectorSettings),
}

pub async fn read_connector_settings(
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
pub async fn save_validated_connector_settings(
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
