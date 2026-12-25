use std::{collections::HashMap, sync::Arc};

use flex::{
    AttachedEntityRef, CreateFieldDefinitionCommand, FieldDefinitionService, FlexModule,
    GenericAttachedFieldDefinitionService, persist_prepared_generic_attached_values,
    prepare_generic_attached_values_update, resolve_generic_attached_values,
};
use rustok_core::{
    MigrationSource,
    field_schema::{CustomFieldsSchema, FieldDefinition, FieldType, ValidationRule},
};
use rustok_outbox::OutboxTransport;
use sea_orm::{
    ConnectionTrait, Database, DatabaseBackend, EntityTrait, PaginatorTrait, Statement,
    TransactionTrait,
};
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

async fn persist_fixture(
    db: &sea_orm::DatabaseConnection,
    entity: AttachedEntityRef<'_>,
    prepared: &flex::PreparedAttachedValuesWrite,
) -> Result<(), rustok_core::field_schema::FlexError> {
    let tx = db
        .begin()
        .await
        .map_err(|error| rustok_core::field_schema::FlexError::Database(error.to_string()))?;
    persist_prepared_generic_attached_values(&tx, entity, prepared).await?;
    tx.commit()
        .await
        .map_err(|error| rustok_core::field_schema::FlexError::Database(error.to_string()))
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
    let service = GenericAttachedFieldDefinitionService::for_declared_donor(
        &flex_ports::FlexDonorDescriptor {
            owner: "taxonomy",
            entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
            resource: None,
            storage: flex_ports::FlexDonorStorage::FlexValues,
            versioned: None,
        },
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
    persist_fixture(&db, entity.clone(), &prepared)
        .await
        .expect("PostgreSQL Category values should persist");

    let resolved = resolve_generic_attached_values(&db, entity.clone(), schema(), "ar", "en")
        .await
        .expect("PostgreSQL Category values should resolve")
        .expect("resolved Category values should exist");
    assert_eq!(resolved, json!({"badge": "gold", "tagline": "مرحبا"}));

    // The storage boundary itself must not reinterpret malformed replacements
    // as clear operations, even when called without a prepared validated patch.
    let malformed_tx = db.begin().await.unwrap();
    assert!(
        flex::persist_generic_attached_shared_values(&malformed_tx, entity.clone(), &json!(null))
            .await
            .is_err()
    );
    assert!(
        flex::persist_localized_values(
            &malformed_tx,
            tenant_id,
            TAXONOMY_CATEGORY_ENTITY_TYPE,
            entity_id,
            "ar",
            &json!([])
        )
        .await
        .is_err()
    );
    assert!(
        persist_prepared_generic_attached_values(
            &malformed_tx,
            entity.clone(),
            &flex::PreparedAttachedValuesWrite {
                metadata: None,
                localized_values: Some(json!(false)),
                locale: Some("ar".into()),
            }
        )
        .await
        .is_err()
    );
    malformed_tx.commit().await.unwrap();
    assert_eq!(
        resolve_generic_attached_values(&db, entity.clone(), schema(), "ar", "en")
            .await
            .unwrap()
            .unwrap(),
        resolved
    );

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
    persist_fixture(&db, entity.clone(), &prepared)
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

    // Explicit checked tightening scans every exact locale, not only ar.
    let current_schema = service.get_schema(&db, tenant_id).await.unwrap();
    let prepared = prepare_generic_attached_values_update(
        &db,
        entity.clone(),
        current_schema,
        "en",
        Some(json!({"tagline":"x"})),
    )
    .await
    .unwrap();
    persist_fixture(&db, entity.clone(), &prepared)
        .await
        .unwrap();
    let checked = |minimum, verify| flex::UpdateFieldDefinitionCommand {
        validation: Some(ValidationRule {
            min: Some(minimum),
            ..Default::default()
        }),
        verify_existing_values: verify,
        ..Default::default()
    };
    service
        .deactivate(&db, tenant_id, None, created.id)
        .await
        .unwrap();
    let before_bad = generation(&db).await;
    let before_events = rustok_outbox::entity::Entity::find()
        .count(&db)
        .await
        .unwrap();
    assert!(
        service
            .update(&db, tenant_id, None, created.id, checked(3.0, true))
            .await
            .is_err()
    );
    assert_eq!(generation(&db).await, before_bad);
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        before_events
    );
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

    // Repair in the existing admissible schema before changing the constraint.
    let prepared = prepare_generic_attached_values_update(
        &db,
        entity.clone(),
        service.get_schema(&db, tenant_id).await.unwrap(),
        "en",
        Some(json!({"tagline":"hello"})),
    )
    .await
    .unwrap();
    persist_fixture(&db, entity.clone(), &prepared)
        .await
        .unwrap();
    let foreign_entity = AttachedEntityRef {
        tenant_id: Uuid::new_v4(),
        entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
        entity_id,
    };
    let foreign_prepared = prepare_generic_attached_values_update(
        &db,
        foreign_entity.clone(),
        schema(),
        "en",
        Some(json!({"tagline":"x"})),
    )
    .await
    .unwrap();
    persist_fixture(&db, foreign_entity, &foreign_prepared)
        .await
        .unwrap();
    assert!(
        service
            .update(&db, tenant_id, None, created.id, checked(3.0, false))
            .await
            .is_err()
    );
    service
        .update(&db, tenant_id, None, created.id, checked(3.0, true))
        .await
        .unwrap();
    let en = flex::load_exact_locale_values(
        &db,
        tenant_id,
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        entity_id,
        "en",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(en, json!({"tagline":"hello"}));
    let ar = flex::load_exact_locale_values(
        &db,
        tenant_id,
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        entity_id,
        "ar",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(ar, json!({"tagline":"مرحبا"}));

    // A value write holding the same generation fence wins before verification;
    // a stale empty/old scan cannot approve the narrower definition.
    let tx = db.begin().await.unwrap();
    flex::lock_field_definition_generation_in_tx(&tx)
        .await
        .unwrap();
    let prepared = prepare_generic_attached_values_update(
        &tx,
        entity.clone(),
        flex::load_generic_attached_schema(&tx, tenant_id, TAXONOMY_CATEGORY_ENTITY_TYPE)
            .await
            .unwrap(),
        "en",
        Some(json!({"tagline":"bad"})),
    )
    .await
    .unwrap();
    persist_prepared_generic_attached_values(&tx, entity.clone(), &prepared)
        .await
        .unwrap();
    let service_clone = service.clone();
    let db_clone = db.clone();
    let mut competing = tokio::spawn(async move {
        service_clone
            .update(&db_clone, tenant_id, None, created.id, checked(4.0, true))
            .await
    });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut competing)
            .await
            .is_err()
    );
    tx.commit().await.unwrap();
    assert!(competing.await.unwrap().is_err());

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

    // Prove the verifier traverses beyond the first keyset page in both buckets.
    // Deterministic fixture ids put a violating value strictly after page 1.
    let paged_tenant = Uuid::new_v4();
    let mut shared_def = create_command();
    shared_def.field_key = "shared_scan".into();
    shared_def.is_localized = false;
    let (shared_field, _) = service
        .create(&db, paged_tenant, None, shared_def)
        .await
        .unwrap();
    let mut local_def = create_command();
    local_def.field_key = "local_scan".into();
    let (local_field, _) = service
        .create(&db, paged_tenant, None, local_def)
        .await
        .unwrap();
    for ordinal in 1..=35_u128 {
        let fixture_id = Uuid::from_u128(ordinal);
        let value = if ordinal == 35 { "x" } else { "valid" };
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO flex_attached_values (id,tenant_id,entity_type,entity_id,data) VALUES ($1,$2,$3,$4,$5)",
            [fixture_id.into(), paged_tenant.into(), TAXONOMY_CATEGORY_ENTITY_TYPE.into(), fixture_id.into(), json!({"shared_scan":value}).into()],
        )).await.unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "INSERT INTO flex_attached_localized_values (id,tenant_id,entity_type,entity_id,field_key,locale,value) VALUES ($1,$2,$3,$4,$5,'ga-IE',$6)",
            [fixture_id.into(), paged_tenant.into(), TAXONOMY_CATEGORY_ENTITY_TYPE.into(), fixture_id.into(), "local_scan".into(), json!(value).into()],
        )).await.unwrap();
    }
    for field_id in [shared_field.id, local_field.id] {
        assert!(
            service
                .update(&db, paged_tenant, None, field_id, checked(3.0, true))
                .await
                .is_err()
        );
    }
    // Removing the violating values is a legitimate owner cleanup, not an
    // excuse to skip a surviving row due to OFFSET shifting.
    let last_fixture = AttachedEntityRef {
        tenant_id: paged_tenant,
        entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
        entity_id: Uuid::from_u128(35),
    };
    let cleanup = db.begin().await.unwrap();
    flex::delete_generic_attached_values(&cleanup, last_fixture)
        .await
        .unwrap();
    cleanup.commit().await.unwrap();
    for field_id in [shared_field.id, local_field.id] {
        service
            .update(&db, paged_tenant, None, field_id, checked(3.0, true))
            .await
            .unwrap();
    }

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
