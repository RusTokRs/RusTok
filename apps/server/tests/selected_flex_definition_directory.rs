#![cfg(all(feature = "mod-product", feature = "mod-flex"))]

use std::sync::Arc;

#[tokio::test]
async fn selected_product_definition_directory_reads_historical_scope() {
    use flex_ports::{FlexDefinitionLookup, FlexDefinitionReadPort, FlexDefinitionReadRequest};
    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use sea_orm::{ActiveModelTrait, ActiveValue::Set};
    use std::time::Duration;
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    rustok_core::field_schema::create_field_definitions_table(
        &sea_orm_migration::prelude::SchemaManager::new(&db),
        "product",
        "products",
    )
    .await
    .unwrap();
    let tenant = uuid::Uuid::new_v4();
    let id = uuid::Uuid::new_v4();
    let timestamp = chrono::Utc::now().fixed_offset();
    rustok_server::models::product_field_definitions::ActiveModel {
        id: Set(id),
        tenant_id: Set(tenant),
        field_key: Set("directory_field".into()),
        field_type: Set("text".into()),
        label: Set(serde_json::json!({"en": "Directory"})),
        description: Set(None),
        is_localized: Set(false),
        is_required: Set(false),
        default_value: Set(None),
        validation: Set(None),
        position: Set(0),
        is_active: Set(false),
        created_at: Set(timestamp),
        updated_at: Set(timestamp),
    }
    .insert(&db)
    .await
    .unwrap();
    let events = rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
        rustok_core::events::MemoryTransport::new(),
    ));
    let registry =
        rustok_server::services::field_definition_registry_bootstrap::build_field_def_registry(
            &events,
        )
        .unwrap();
    let reader = flex::NativeFlexDefinitionReader::new(
        registry,
        db,
        Arc::new(rustok_server::services::field_definition_cache::FieldDefinitionCache::new()),
    );
    let context = |tenant: uuid::Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::system(),
            "en",
            "product-definition-directory",
        )
        .with_deadline(Duration::from_secs(1))
    };
    let mut request = FlexDefinitionReadRequest {
        tenant_id: tenant,
        entity_type: "product".into(),
        lookup: FlexDefinitionLookup::All,
    };
    let result = reader
        .read_definitions(context(tenant), request.clone())
        .await
        .unwrap();
    assert_eq!(result.definitions.len(), 1);
    assert!(!result.definitions[0].is_active);
    assert_eq!(result.definitions[0].id, id);
    request.lookup = FlexDefinitionLookup::ById(id);
    assert_eq!(
        reader
            .read_definitions(context(tenant), request.clone())
            .await
            .unwrap()
            .definitions[0]
            .id,
        id
    );
    let other = uuid::Uuid::new_v4();
    assert_eq!(
        reader
            .read_definitions(context(other), request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    request.tenant_id = other;
    assert!(
        reader
            .read_definitions(context(other), request)
            .await
            .unwrap()
            .definitions
            .is_empty()
    );
}

#[tokio::test]
async fn selected_product_definition_create_replays_original_historical_owner_receipt() {
    use flex_ports::{
        CreateFieldDefinitionCommand, FlexDefinitionCreatePort, FlexDefinitionCreateRequest,
        definition_operation_id,
    };
    use rustok_api::{PortActor, PortContext};
    use rustok_core::{MigrationSource, field_schema::FieldType};
    use sea_orm::{
        ActiveModelTrait, ActiveValue::Set, ConnectionTrait, EntityTrait, PaginatorTrait,
    };
    use std::{collections::HashMap, time::Duration};
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    let manager = sea_orm_migration::prelude::SchemaManager::new(&db);
    for migration in rustok_outbox::OutboxModule.migrations() {
        migration.up(&manager).await.unwrap();
    }
    for migration in flex::FlexModule.migrations() {
        migration.up(&manager).await.unwrap();
    }
    rustok_core::field_schema::create_field_definitions_table(&manager, "product", "products")
        .await
        .unwrap();
    flex::cache_generation::create_field_definition_cache_generation_trigger(
        &manager,
        "product_field_definitions",
        "product_field_definition_cache_generation",
    )
    .await
    .unwrap();
    let backend = db.get_database_backend();
    db.execute_raw(
        backend.build(
            &sea_orm::Schema::new(backend)
                .create_table_from_entity(rustok_server::models::tenants::Entity),
        ),
    )
    .await
    .unwrap();
    let tenant = uuid::Uuid::new_v4();
    let actor = uuid::Uuid::new_v4();
    let now = chrono::Utc::now().fixed_offset();
    rustok_server::models::tenants::ActiveModel {
        id: Set(tenant),
        name: Set("Fixture".into()),
        slug: Set("fixture".into()),
        domain: Set(None),
        settings: Set(serde_json::json!({})),
        default_locale: Set("en".into()),
        is_active: Set(true),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&db)
    .await
    .unwrap();
    let events = rustok_core::events::TransactionalEventBus::new(Arc::new(
        rustok_outbox::OutboxTransport::new(db.clone()),
    ));
    let registry =
        rustok_server::services::field_definition_registry_bootstrap::build_field_def_registry(
            &events,
        )
        .unwrap();
    let creator = flex::NativeFlexDefinitionCommands::new(db.clone(), registry);
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::user(actor.to_string()),
        "en",
        "product-create",
    )
    .with_deadline(Duration::from_secs(2))
    .with_idempotency_key("product-create")
    .with_claim(rustok_api::Permission::FLEX_SCHEMAS_CREATE.to_string());
    let request = FlexDefinitionCreateRequest {
        tenant_id: tenant,
        entity_type: "product".into(),
        actor_id: actor,
        operation_id: definition_operation_id(&context).unwrap(),
        command: CreateFieldDefinitionCommand {
            field_key: "receipt_field".into(),
            field_type: FieldType::Text,
            label: HashMap::from([("en".into(), "Receipt".into())]),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position: None,
        },
    };
    let receipt = creator
        .create_definition(context.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(
        creator.create_definition(context, request).await.unwrap(),
        receipt
    );
    assert_eq!(
        rustok_server::models::product_field_definitions::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        1
    );
    use flex_ports::{
        FlexDefinitionUpdatePort, FlexDefinitionUpdateRequest, UpdateFieldDefinitionCommand,
        definition_revision,
    };
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::user(actor.to_string()),
        "en",
        "product-update",
    )
    .with_deadline(Duration::from_secs(2))
    .with_idempotency_key("product-update")
    .with_claim(rustok_api::Permission::FLEX_SCHEMAS_UPDATE.to_string());
    let update = FlexDefinitionUpdateRequest {
        tenant_id: tenant,
        actor_id: actor,
        entity_type: "product".into(),
        operation_id: definition_operation_id(&context).unwrap(),
        definition_id: receipt.definition.id,
        expected_revision: definition_revision(&receipt.definition).unwrap(),
        command: UpdateFieldDefinitionCommand {
            position: Some(42),
            ..Default::default()
        },
    };
    let changed = creator
        .update_definition(context.clone(), update.clone())
        .await
        .unwrap();
    assert_eq!(changed.previous, receipt.definition);
    assert_eq!(changed.definition.position, 42);
    assert_eq!(
        creator
            .update_definition(context.clone(), update.clone())
            .await
            .unwrap(),
        changed
    );
    let stale_context = context.with_idempotency_key("product-stale");
    let stale = FlexDefinitionUpdateRequest {
        operation_id: definition_operation_id(&stale_context).unwrap(),
        ..update
    };
    assert_eq!(
        creator
            .update_definition(stale_context, stale)
            .await
            .unwrap_err()
            .kind,
        rustok_api::PortErrorKind::Conflict
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        2
    );
    use flex_ports::{
        FlexDefinitionDeactivatePort, FlexDefinitionDeactivateRequest, FlexDefinitionOrderItem,
        FlexDefinitionReorderPort, FlexDefinitionReorderRequest,
    };
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::user(actor.to_string()),
        "en",
        "product-order",
    )
    .with_deadline(Duration::from_secs(2))
    .with_idempotency_key("product-order")
    .with_claim(rustok_api::Permission::FLEX_SCHEMAS_UPDATE.to_string());
    let reorder = FlexDefinitionReorderRequest {
        tenant_id: tenant,
        actor_id: actor,
        entity_type: "product".into(),
        operation_id: definition_operation_id(&context).unwrap(),
        items: vec![FlexDefinitionOrderItem {
            definition_id: changed.definition.id,
            expected_revision: definition_revision(&changed.definition).unwrap(),
        }],
    };
    let ordered = creator
        .reorder_definitions(context.clone(), reorder.clone())
        .await
        .unwrap();
    assert_eq!(ordered.definitions[0].position, 0);
    assert_eq!(
        creator.reorder_definitions(context, reorder).await.unwrap(),
        ordered
    );
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::user(actor.to_string()),
        "en",
        "product-deactivate",
    )
    .with_deadline(Duration::from_secs(2))
    .with_idempotency_key("product-deactivate")
    .with_claim(rustok_api::Permission::FLEX_SCHEMAS_DELETE.to_string());
    let deactivate = FlexDefinitionDeactivateRequest {
        tenant_id: tenant,
        actor_id: actor,
        entity_type: "product".into(),
        operation_id: definition_operation_id(&context).unwrap(),
        definition_id: ordered.definitions[0].id,
        expected_revision: definition_revision(&ordered.definitions[0]).unwrap(),
    };
    let deactivated = creator
        .deactivate_definition(context.clone(), deactivate.clone())
        .await
        .unwrap();
    assert!(!deactivated.definition.is_active);
    assert_eq!(
        creator
            .deactivate_definition(context, deactivate)
            .await
            .unwrap(),
        deactivated
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        4
    );
}
