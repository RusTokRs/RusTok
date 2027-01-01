#![cfg(feature = "mod-flex")]

use flex::FlexStandaloneService;
use rustok_api::{LocalePolicyEntry, PortError, TenantLocale};
use rustok_server::{
    models::flex_schema_translations,
    services::flex_standalone_service::FlexStandaloneSeaOrmService,
};
use rustok_tenant_ports::{
    SharedTenantLocalePolicyTransactionPort, TenantLocalePolicyProjection,
    TenantLocalePolicyTransactionPort,
};
use sea_orm::{ColumnTrait, ConnectionTrait, DatabaseTransaction, EntityTrait, QueryFilter};
use sea_orm_migration::MigrationTrait;
use std::sync::Arc;
use uuid::Uuid;

struct Selected(TenantLocalePolicyProjection);

#[async_trait::async_trait]
impl TenantLocalePolicyTransactionPort<DatabaseTransaction> for Selected {
    async fn read_on(
        &self,
        _: &DatabaseTransaction,
        _: Uuid,
    ) -> Result<TenantLocalePolicyProjection, PortError> {
        Ok(self.0.clone())
    }
    async fn read_for_authoring_on(
        &self,
        _: &DatabaseTransaction,
        _: Uuid,
    ) -> Result<TenantLocalePolicyProjection, PortError> {
        Err(PortError::unavailable(
            "fixture.read_only",
            "No authoring fence",
        ))
    }
}

#[tokio::test]
async fn selected_locale_authority_cannot_be_replaced_by_tenant_table() {
    // Deliberately no Tenant table. The selected owner is the only authority.
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared(
        "CREATE TABLE flex_schemas (
            id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, slug TEXT NOT NULL,
            fields_config JSON NOT NULL DEFAULT '[]', settings JSON NOT NULL DEFAULT '{}',
            is_active INTEGER NOT NULL DEFAULT 1,
            created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        CREATE TABLE flex_schema_translations (
            schema_id TEXT NOT NULL, locale TEXT NOT NULL, name TEXT NOT NULL, description TEXT,
            created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (schema_id, locale)
        );",
    )
    .await
    .unwrap();
    rustok_outbox::SysEventsMigration
        .up(&sea_orm_migration::SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let default_locale = TenantLocale::new("sr-Latn-RS").unwrap();
    let projection = TenantLocalePolicyProjection {
        tenant_id: tenant,
        revision: 1,
        default_locale: default_locale.clone(),
        locales: vec![LocalePolicyEntry {
            locale: default_locale,
            name: "Serbian".into(),
            native_name: "Srpski".into(),
            is_default: true,
            is_enabled: true,
            fallback_locale: None,
        }],
    };
    let service = |locales| {
        FlexStandaloneSeaOrmService::new(
            db.clone(),
            Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            locales,
        )
    };
    let command = || flex::CreateFlexSchemaCommand {
        slug: "selected_locale".into(),
        name: "Selected language".into(),
        description: None,
        fields_config: vec![],
        settings: None,
        is_active: Some(true),
    };
    let foreign = TenantLocalePolicyProjection {
        tenant_id: Uuid::new_v4(),
        ..projection.clone()
    };
    let invalid = TenantLocalePolicyProjection {
        locales: vec![],
        ..projection.clone()
    };
    for provider in [
        None,
        Some(Arc::new(Selected(foreign))
            as SharedTenantLocalePolicyTransactionPort<
                DatabaseTransaction,
            >),
        Some(Arc::new(Selected(invalid))),
    ] {
        let adapter = service(provider);
        assert!(adapter.list_schemas(tenant).await.is_err());
        assert!(
            adapter
                .create_schema(tenant, None, command())
                .await
                .is_err()
        );
    }
    let selected = service(Some(Arc::new(Selected(projection))));
    assert!(selected.list_schemas(tenant).await.unwrap().is_empty());
    let schema = selected
        .create_schema(tenant, None, command())
        .await
        .unwrap();
    let rows = flex_schema_translations::Entity::find()
        .filter(flex_schema_translations::Column::SchemaId.eq(schema.id))
        .all(&db)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].locale, "sr-Latn-RS");
    assert_eq!(selected.list_schemas(tenant).await.unwrap().len(), 1);
}
