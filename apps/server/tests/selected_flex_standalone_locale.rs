#![cfg(feature = "mod-flex")]

use flex::FlexStandaloneService;
use rustok_api::RuntimeLocale;
use rustok_server::{
    models::flex_schema_translations,
    services::flex_standalone_service::FlexStandaloneSeaOrmService,
};
use sea_orm::{ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, QueryFilter, Statement};
use sea_orm_migration::MigrationTrait;
use std::sync::Arc;
use uuid::Uuid;

#[tokio::test]
async fn standalone_authoring_is_independent_of_tenant_and_channel_language_policies() {
    // Physical namespace only; no Tenant language or Channel tables.
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    db.execute_unprepared(
        "CREATE TABLE tenants (id BLOB PRIMARY KEY, is_active BOOLEAN NOT NULL, updated_at TEXT NOT NULL);
        CREATE TABLE flex_schemas (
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
    ).await.unwrap();
    rustok_outbox::SysEventsMigration
        .up(&sea_orm_migration::SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants VALUES (?, 1, 'original')",
        [tenant.into()],
    ))
    .await
    .unwrap();
    let service = FlexStandaloneSeaOrmService::new(
        db.clone(),
        Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
    );
    let sr = RuntimeLocale::new("sr-Latn-RS").unwrap();
    let fr = RuntimeLocale::new("fr").unwrap();
    assert_eq!(
        flex::standalone_operation_locale(Some("sr_latn_rs"), Some("en")).unwrap(),
        sr
    );
    assert!(flex::standalone_operation_locale(Some("und"), Some("en")).is_err());
    let command = || flex::CreateFlexSchemaCommand {
        slug: "selected_locale".into(),
        name: "Serbian name".into(),
        description: None,
        fields_config: vec![],
        settings: None,
        is_active: Some(true),
    };
    assert!(
        service
            .create_schema(Uuid::new_v4(), &sr, None, command())
            .await
            .is_err()
    );
    let schema = service
        .create_schema(tenant, &sr, None, command())
        .await
        .unwrap();
    service
        .update_schema(
            tenant,
            &fr,
            None,
            schema.id,
            flex::UpdateFlexSchemaCommand {
                name: Some("French name".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let rows = flex_schema_translations::Entity::find()
        .filter(flex_schema_translations::Column::SchemaId.eq(schema.id))
        .all(&db)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|row| row.locale == "sr-Latn-RS" && row.name == "Serbian name")
    );
    assert!(
        rows.iter()
            .any(|row| row.locale == "fr" && row.name == "French name")
    );
    assert_eq!(
        service
            .find_schema(tenant, &sr, schema.id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "Serbian name"
    );
    assert_eq!(
        service
            .find_schema(tenant, &fr, schema.id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "French name"
    );
    assert!(
        service
            .find_schema(Uuid::new_v4(), &sr, schema.id)
            .await
            .unwrap()
            .is_none()
    );
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE tenants SET is_active = 0 WHERE id = ?",
        [tenant.into()],
    ))
    .await
    .unwrap();
    assert!(
        service
            .update_schema(
                tenant,
                &sr,
                None,
                schema.id,
                flex::UpdateFlexSchemaCommand {
                    name: Some("Denied".into()),
                    ..Default::default()
                }
            )
            .await
            .is_err()
    );
    assert_eq!(
        service
            .find_schema(tenant, &sr, schema.id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "Serbian name"
    );
}
