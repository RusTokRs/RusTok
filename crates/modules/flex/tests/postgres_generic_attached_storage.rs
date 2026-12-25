use std::{collections::HashMap, sync::Arc};

use flex::{
    AttachedEntityRef, CreateFieldDefinitionCommand, FieldDefinitionService, FlexModule,
    GenericAttachedFieldDefinitionService, persist_prepared_generic_attached_values,
    prepare_generic_attached_values_update, resolve_generic_attached_values,
};
use rustok_core::{
    MigrationSource,
    field_schema::{CustomFieldsSchema, FieldDefinition, FieldType},
};
use rustok_outbox::OutboxTransport;
use sea_orm::{ConnectionTrait, Database, DatabaseBackend, EntityTrait, PaginatorTrait, Statement};
use sea_orm_migration::{MigrationTrait, prelude::SchemaManager};
use serde_json::json;
use uuid::Uuid;

fn definition(field_key: &str, is_localized: bool) -> FieldDefinition {
    FieldDefinition {
        field_key: field_key.to_string(),
        field_type: FieldType::Text,
        label: HashMap::from([("en".to_string(), field_key.to_string())]),
        description: None,
        is_localized,
        is_required: false,
        default_value: None,
        validation: None,
        position: 0,
        is_active: true,
    }
}

fn schema() -> CustomFieldsSchema {
    CustomFieldsSchema::new(vec![
        definition("badge", false),
        definition("tagline", true),
    ])
}

fn create_command() -> CreateFieldDefinitionCommand {
    CreateFieldDefinitionCommand {
        field_key: "tagline".to_string(),
        field_type: FieldType::Text,
        label: HashMap::from([("en".to_string(), "Tagline".to_string())]),
        description: None,
        is_localized: true,
        is_required: false,
        default_value: None,
        validation: None,
        position: None,
    }
}

async fn generation(db: &sea_orm::DatabaseConnection) -> i64 {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        "SELECT generation FROM flex_field_definition_cache_generation WHERE id = 1".to_string(),
    ))
    .await
    .expect("generation query should succeed")
    .expect("generation singleton should exist")
    .try_get("", "generation")
    .expect("generation should decode")
}

#[tokio::test]
#[ignore = "requires RUSTOK_FLEX_TEST_POSTGRES_URL"]
async fn postgres_generic_category_donor_roundtrips_and_advances_definition_generation() {
    let url = std::env::var("RUSTOK_FLEX_TEST_POSTGRES_URL")
        .expect("RUSTOK_FLEX_TEST_POSTGRES_URL must be set");
    let db = Database::connect(url)
        .await
        .expect("PostgreSQL Flex fixture should connect");
    db.execute_unprepared(
        "CREATE TABLE IF NOT EXISTS flex_schemas (\
            id UUID PRIMARY KEY, \
            tenant_id UUID NOT NULL, \
            slug VARCHAR(64) NOT NULL DEFAULT 'default', \
            name VARCHAR(255) NOT NULL DEFAULT 'schema', \
            description TEXT, \
            fields_config JSONB NOT NULL DEFAULT '[]', \
            settings JSONB NOT NULL DEFAULT '{}', \
            is_active BOOLEAN NOT NULL DEFAULT true, \
            created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP, \
            updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP\
        ); \
        CREATE TABLE IF NOT EXISTS flex_entries (\
            id UUID PRIMARY KEY, \
            tenant_id UUID NOT NULL, \
            schema_id UUID NOT NULL, \
            entity_type VARCHAR(64), \
            entity_id UUID, \
            data JSONB NOT NULL DEFAULT '{}', \
            status VARCHAR(32) NOT NULL DEFAULT 'draft', \
            created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP, \
            updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP\
        ); \
        CREATE TABLE IF NOT EXISTS flex_entry_localized_values (\
            entry_id UUID NOT NULL, \
            locale VARCHAR(32) NOT NULL, \
            tenant_id UUID NOT NULL, \
            data JSONB NOT NULL DEFAULT '{}', \
            created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP, \
            updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP, \
            PRIMARY KEY (entry_id, locale)\
        ); \
        CREATE TABLE IF NOT EXISTS flex_attached_localized_values (\
            id UUID PRIMARY KEY, \
            tenant_id UUID NOT NULL, \
            entity_type VARCHAR(64) NOT NULL, \
            entity_id UUID NOT NULL, \
            field_key VARCHAR(128) NOT NULL, \
            locale VARCHAR(32) NOT NULL, \
            value JSONB NOT NULL, \
            created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP, \
            updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP, \
            UNIQUE (tenant_id, entity_type, entity_id, field_key, locale)\
        )",
    )
    .await
    .expect("prerequisite Flex storage should exist");
    let manager = SchemaManager::new(&db);
    rustok_outbox::SysEventsMigration
        .up(&manager)
        .await
        .expect("outbox migration should apply on PostgreSQL");
    for migration in FlexModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("Flex migration should apply on PostgreSQL");
    }

    let tenant_id = Uuid::new_v4();
    let entity_id = Uuid::new_v4();
    let service = GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    );
    let generation_before = generation(&db).await;
    let (created, _) = service
        .create(&db, tenant_id, Some(Uuid::new_v4()), create_command())
        .await
        .expect("generic Category definition should create on PostgreSQL");
    assert!(
        generation(&db).await > generation_before,
        "generic definition mutation must advance durable Flex generation"
    );

    let entity = AttachedEntityRef {
        tenant_id,
        entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
        entity_id,
    };
    let prepared = prepare_generic_attached_values_update(
        &db,
        entity.clone(),
        schema(),
        "ar",
        Some(json!({"badge": "gold", "tagline": "مرحبا"})),
    )
    .await
    .expect("PostgreSQL Category values should prepare");
    persist_prepared_generic_attached_values(&db, entity.clone(), &prepared)
        .await
        .expect("PostgreSQL Category values should persist");

    let resolved = resolve_generic_attached_values(&db, entity.clone(), schema(), "ar", "en")
        .await
        .expect("PostgreSQL Category values should resolve")
        .expect("resolved Category values should exist");
    assert_eq!(resolved, json!({"badge": "gold", "tagline": "مرحبا"}));

    // Rejected edits do not advance generation or create outbox events.
    let generation_before_invalid = generation(&db).await;
    let event_count = rustok_outbox::entity::Entity::find()
        .count(&db)
        .await
        .unwrap();
    for patch in [
        flex::UpdateFieldDefinitionCommand {
            is_localized: Some(false),
            ..Default::default()
        },
        flex::UpdateFieldDefinitionCommand {
            default_value: Some(json!(false)),
            ..Default::default()
        },
    ] {
        assert!(
            service
                .update(&db, tenant_id, None, created.id, patch)
                .await
                .is_err()
        );
    }
    assert_eq!(generation(&db).await, generation_before_invalid);
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        event_count
    );

    // Archive a localized definition, edit another field, reactivate: the
    // previous exact locale value must remain intact in PostgreSQL.
    let mut badge = create_command();
    badge.field_key = "badge".into();
    badge.is_localized = false;
    service.create(&db, tenant_id, None, badge).await.unwrap();
    service
        .deactivate(&db, tenant_id, None, created.id)
        .await
        .unwrap();
    let prepared = prepare_generic_attached_values_update(
        &db,
        entity.clone(),
        service.get_schema(&db, tenant_id).await.unwrap(),
        "ar",
        Some(json!({"badge":"silver"})),
    )
    .await
    .unwrap();
    persist_prepared_generic_attached_values(&db, entity.clone(), &prepared)
        .await
        .unwrap();
    service
        .update(
            &db,
            tenant_id,
            None,
            created.id,
            flex::UpdateFieldDefinitionCommand {
                is_active: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let resolved = resolve_generic_attached_values(
        &db,
        entity.clone(),
        service.get_schema(&db, tenant_id).await.unwrap(),
        "ar",
        "en",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(resolved, json!({"badge":"silver", "tagline":"مرحبا"}));

    let foreign = resolve_generic_attached_values(
        &db,
        AttachedEntityRef {
            tenant_id: Uuid::new_v4(),
            entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
            entity_id,
        },
        schema(),
        "ar",
        "en",
    )
    .await
    .expect("foreign tenant lookup should succeed");
    assert!(
        foreign.is_none(),
        "generic values must remain tenant-isolated"
    );

    let capacity_tenant = Uuid::new_v4();
    let (inactive, _) = service
        .create(&db, capacity_tenant, None, create_command())
        .await
        .unwrap();
    service
        .deactivate(&db, capacity_tenant, None, inactive.id)
        .await
        .unwrap();
    for idx in 0..(flex_ports::MAX_FLEX_ATTACHED_FIELDS - 1) {
        let mut input = create_command();
        input.field_key = format!("field_{idx}");
        service
            .create(&db, capacity_tenant, None, input)
            .await
            .unwrap();
    }
    let mut new_definition = create_command();
    new_definition.field_key = "competing_create".to_owned();
    let (created, reactivated) = tokio::join!(
        service.create(&db, capacity_tenant, None, new_definition),
        service.update(
            &db,
            capacity_tenant,
            None,
            inactive.id,
            flex::UpdateFieldDefinitionCommand {
                is_active: Some(true),
                ..Default::default()
            },
        ),
    );
    assert_ne!(created.is_ok(), reactivated.is_ok());
    let failure = created.err().or_else(|| reactivated.err()).unwrap();
    assert!(matches!(
        failure,
        rustok_core::field_schema::FlexError::TooManyFields { .. }
    ));
    assert_eq!(
        service
            .get_schema(&db, capacity_tenant)
            .await
            .unwrap()
            .active_definitions()
            .len(),
        flex_ports::MAX_FLEX_ATTACHED_FIELDS,
    );
}

const TAXONOMY_CATEGORY_ENTITY_TYPE: &str = "taxonomy.category";
