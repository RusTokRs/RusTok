use flex::{FlexVersionedSchemaReadService, FlexVersionedSchemaTables};
use flex_ports::FlexVersionedAttachedSchemaReadPort;
use rustok_api::{PortActor, PortContext, PortErrorKind};
use sea_orm::{ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::json;
use std::time::Duration;
use uuid::Uuid;

async fn exercise(db: DatabaseConnection) {
    let backend = db.get_database_backend();
    let (id, payload, timestamp) = if backend == DatabaseBackend::Postgres {
        ("UUID", "JSONB", "TIMESTAMPTZ")
    } else {
        ("TEXT", "TEXT", "TEXT")
    };
    db.execute_unprepared(&format!(
        "CREATE TABLE arbitrary_definitions (
            id {id} PRIMARY KEY, tenant_id {id} NOT NULL, field_key TEXT NOT NULL,
            field_type TEXT NOT NULL, label {payload} NOT NULL, description {payload},
            is_localized BOOLEAN NOT NULL, is_required BOOLEAN NOT NULL, default_value {payload},
            validation {payload}, position INTEGER NOT NULL, is_active BOOLEAN NOT NULL,
            created_at {timestamp} NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at {timestamp} NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        CREATE TABLE arbitrary_revisions (tenant_id {id} PRIMARY KEY, revision BIGINT NOT NULL);"
    ))
    .await
    .unwrap();
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    for (tenant_id, key, revision) in [(tenant, "visible", 3_i64), (foreign, "foreign", 9)] {
        db.execute_raw(Statement::from_sql_and_values(backend,
            "INSERT INTO arbitrary_definitions(id, tenant_id, field_key, field_type, label, is_localized, is_required, position, is_active) VALUES($1,$2,$3,'text',$4,TRUE,FALSE,0,TRUE)",
            [Uuid::new_v4().into(), tenant_id.into(), key.into(), json!({"en":key}).into()],
        )).await.unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "INSERT INTO arbitrary_revisions(tenant_id, revision) VALUES($1,$2)",
            [tenant_id.into(), revision.into()],
        ))
        .await
        .unwrap();
    }
    let tables = FlexVersionedSchemaTables::new(
        "example.record",
        "arbitrary_definitions",
        "arbitrary_revisions",
    )
    .unwrap();
    let service = FlexVersionedSchemaReadService::new(db.clone(), tables);
    service.verify_storage().await.unwrap();
    let context = |id: Uuid| {
        PortContext::new(id.to_string(), PortActor::system(), "en", "fixture")
            .with_deadline(Duration::from_secs(5))
    };
    let first = service
        .read_versioned_attached_schema(context(tenant), "example.record")
        .await
        .unwrap();
    assert_eq!(first.revision, 3);
    assert_eq!(first.schema.definitions.len(), 1);
    assert_eq!(first.schema.definitions[0].field_key, "visible");
    assert_eq!(first.schema.definitions[0].label, json!({"en":"visible"}));
    let second = service
        .read_versioned_attached_schema(context(foreign), "example.record")
        .await
        .unwrap();
    assert_eq!(second.revision, 9);
    assert_eq!(second.schema.definitions[0].field_key, "foreign");
    let error = service
        .read_versioned_attached_schema(context(tenant), "other.record")
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Forbidden);
    db.execute_unprepared("ALTER TABLE arbitrary_definitions ADD COLUMN entity_type TEXT")
        .await
        .unwrap();
    assert!(service.verify_storage().await.is_err());
    assert!(
        service
            .read_versioned_attached_schema(context(tenant), "example.record")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn selected_versioned_projection_sqlite() {
    exercise(Database::connect("sqlite::memory:").await.unwrap()).await;
}

#[tokio::test]
#[ignore = "requires an empty disposable PostgreSQL database"]
async fn selected_versioned_projection_postgres() {
    exercise(
        Database::connect(std::env::var("RUSTOK_FLEX_VERSIONED_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap(),
    )
    .await;
}
