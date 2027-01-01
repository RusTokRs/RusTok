use std::collections::HashMap;
use std::{sync::Arc, time::Duration};

use flex::{
    CreateFieldDefinitionCommand, FieldDefinitionService, FlexModule,
    GenericAttachedFieldDefinitionService, UpdateFieldDefinitionCommand,
};
use flex::{
    FieldDefRegistry, FlexAttachedFieldPolicy, FlexAttachedFieldPolicyReadPort,
    FlexAttachedFieldReadService, FlexAttachedSchemaReadPort, FlexDataClassification,
    upsert_attached_field_policy,
};
use rustok_api::{PortActor, PortContext};
use rustok_core::{
    MigrationSource,
    field_schema::{FieldType, FlexError},
};
use rustok_outbox::{OutboxModule, OutboxTransport};
use sea_orm::{ColumnTrait, ConnectionTrait, Database, EntityTrait, PaginatorTrait, QueryFilter};
use sea_orm_migration::prelude::SchemaManager;
use uuid::Uuid;

async fn setup() -> sea_orm::DatabaseConnection {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("SQLite Flex fixture should connect");
    let manager = SchemaManager::new(&db);
    for migration in OutboxModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("outbox migration should apply");
    }
    for migration in FlexModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("Flex migration should apply");
    }
    db
}

fn create_command(field_key: &str, is_localized: bool) -> CreateFieldDefinitionCommand {
    CreateFieldDefinitionCommand {
        field_key: field_key.to_string(),
        field_type: FieldType::Text,
        label: HashMap::from([("en".to_string(), "Label".to_string())]),
        description: None,
        is_localized,
        is_required: false,
        default_value: None,
        validation: None,
        position: None,
    }
}

#[tokio::test]
async fn published_flex_read_ports_preserve_schema_scope_and_policy_provenance() {
    let db = setup().await;
    let tenant = Uuid::new_v4();
    let store = Arc::new(GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    ));
    let mut active = create_command("tagline", true);
    active.default_value = Some(serde_json::json!("Default copy"));
    store.create(&db, tenant, None, active).await.unwrap();
    let (inactive, _) = store
        .create(&db, tenant, None, create_command("obsolete", false))
        .await
        .unwrap();
    store
        .deactivate(&db, tenant, None, inactive.id)
        .await
        .unwrap();
    let policy = FlexAttachedFieldPolicy {
        classification: FlexDataClassification::Public,
        ai_export_allowed: true,
    };
    upsert_attached_field_policy(
        &db,
        tenant,
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        "tagline",
        policy,
    )
    .await
    .unwrap();

    let mut registry = FieldDefRegistry::new();
    registry.register(store).unwrap();
    let provider = FlexAttachedFieldReadService::new(db, registry);
    let context = |tenant: Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::system(),
            "en",
            "flex-read-ports",
        )
        .with_deadline(Duration::from_secs(5))
    };
    let schema = provider
        .read_attached_schema(context(tenant), TAXONOMY_CATEGORY_ENTITY_TYPE)
        .await
        .unwrap();
    schema
        .verify_scope(tenant, TAXONOMY_CATEGORY_ENTITY_TYPE)
        .unwrap();
    assert_eq!(schema.definitions.len(), 1);
    assert!(schema.definitions[0].is_localized);
    assert_eq!(
        schema.definitions[0].default_value,
        Some(serde_json::json!("Default copy"))
    );

    let other = Uuid::new_v4();
    assert!(
        provider
            .read_attached_schema(context(other), TAXONOMY_CATEGORY_ENTITY_TYPE)
            .await
            .unwrap()
            .definitions
            .is_empty()
    );
    let keys = ["tagline".into(), "obsolete".into()];
    let resolutions = provider
        .read_attached_field_policies(context(tenant), TAXONOMY_CATEGORY_ENTITY_TYPE, &keys)
        .await
        .unwrap();
    assert_eq!(resolutions["tagline"].policy, policy);
    assert!(resolutions["tagline"].explicit);
    assert_eq!(resolutions["obsolete"], Default::default());
    let other_resolutions = provider
        .read_attached_field_policies(context(other), TAXONOMY_CATEGORY_ENTITY_TYPE, &keys)
        .await
        .unwrap();
    assert_eq!(other_resolutions["tagline"], Default::default());
    let mut invalid = context(tenant);
    invalid.deadline_ms = None;
    assert_eq!(
        provider
            .read_attached_schema(invalid, TAXONOMY_CATEGORY_ENTITY_TYPE)
            .await
            .unwrap_err()
            .code,
        "port.deadline_required"
    );
}

#[tokio::test]
async fn generic_definition_service_is_tenant_scoped_and_reuses_flex_guards() {
    let db = setup().await;
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let service = GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    );

    let (created_a, event_a) = service
        .create(
            &db,
            tenant_a,
            Some(Uuid::new_v4()),
            create_command("tagline", true),
        )
        .await
        .expect("tenant A definition should create");
    assert_eq!(created_a.field_key, "tagline");
    assert_eq!(event_a.tenant_id, tenant_a);
    let stored_event = rustok_outbox::entity::Entity::find_by_id(event_a.id)
        .one(&db)
        .await
        .expect("outbox query should succeed")
        .expect("returned event should be persisted");
    assert_eq!(
        stored_event.payload,
        serde_json::to_value(&event_a).unwrap()
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        1
    );

    let tenant_b_before = service
        .list_all(&db, tenant_b)
        .await
        .expect("tenant B list should succeed");
    assert!(tenant_b_before.is_empty());

    service
        .create(
            &db,
            tenant_b,
            Some(Uuid::new_v4()),
            create_command("tagline", true),
        )
        .await
        .expect("same key should be allowed in another tenant");

    let duplicate = service
        .create(
            &db,
            tenant_a,
            Some(Uuid::new_v4()),
            create_command("tagline", true),
        )
        .await
        .expect_err("same key in the same tenant should be rejected");
    assert!(matches!(duplicate, FlexError::DuplicateFieldKey(key) if key == "tagline"));

    let schema_a = service
        .get_schema(&db, tenant_a)
        .await
        .expect("tenant A schema should load");
    let active = schema_a.active_definitions();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].field_key, "tagline");
    assert!(active[0].is_localized);
}

#[tokio::test]
async fn generic_definition_mutations_persist_the_returned_envelope_identity() {
    let db = setup().await;
    let tenant = Uuid::new_v4();
    let actor = Some(Uuid::new_v4());
    let service = GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    );
    let (created, created_event) = service
        .create(&db, tenant, actor, create_command("tagline", true))
        .await
        .expect("create should commit");
    let (_, updated_event) = service
        .update(
            &db,
            tenant,
            actor,
            created.id,
            UpdateFieldDefinitionCommand {
                is_required: Some(true),
                default_value: Some(serde_json::json!("default")),
                ..Default::default()
            },
        )
        .await
        .expect("update should commit");
    let deactivated_event = service
        .deactivate(&db, tenant, actor, created.id)
        .await
        .expect("deactivation should commit");

    for event in [created_event, updated_event, deactivated_event] {
        let stored = rustok_outbox::entity::Entity::find_by_id(event.id)
            .one(&db)
            .await
            .expect("outbox query should succeed")
            .expect("returned envelope identity should be durable");
        assert_eq!(stored.payload, serde_json::to_value(&event).unwrap());
    }
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        3
    );
}

#[tokio::test]
async fn generic_definition_mutations_roll_back_when_outbox_is_unavailable() {
    let db = setup().await;
    let tenant = Uuid::new_v4();
    let service = GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    );
    let (created, _) = service
        .create(&db, tenant, None, create_command("tagline", true))
        .await
        .expect("initial definition should commit");
    db.execute_unprepared("DROP TABLE sys_events")
        .await
        .expect("fixture should remove outbox");

    assert!(matches!(
        service
            .create(&db, tenant, None, create_command("other_field", false))
            .await,
        Err(FlexError::Database(_))
    ));
    assert!(matches!(
        service
            .update(
                &db,
                tenant,
                None,
                created.id,
                UpdateFieldDefinitionCommand {
                    is_required: Some(true),
                    default_value: Some(serde_json::json!("default")),
                    ..Default::default()
                },
            )
            .await,
        Err(FlexError::Database(_))
    ));
    assert!(matches!(
        service.deactivate(&db, tenant, None, created.id).await,
        Err(FlexError::Database(_))
    ));

    let definitions = service.list_all(&db, tenant).await.unwrap();
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0].id, created.id);
    assert!(!definitions[0].is_required);
    assert!(definitions[0].is_active);
}

#[tokio::test]
async fn generic_reactivation_obeys_same_capacity_and_scope_as_creation() {
    let db = setup().await;
    let tenant = Uuid::new_v4();
    let service = GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    );
    let (inactive, _) = service
        .create(&db, tenant, None, create_command("inactive", false))
        .await
        .unwrap();
    service
        .deactivate(&db, tenant, None, inactive.id)
        .await
        .unwrap();
    let mut first = None;
    for idx in 0..flex_ports::MAX_FLEX_ATTACHED_FIELDS {
        let (def, _) = service
            .create(
                &db,
                tenant,
                None,
                create_command(&format!("field_{idx}"), false),
            )
            .await
            .unwrap();
        if idx == 0 {
            first = Some(def.id);
        }
    }
    let input = UpdateFieldDefinitionCommand {
        is_active: Some(true),
        ..Default::default()
    };
    assert!(matches!(
        service
            .update(&db, tenant, None, inactive.id, input.clone())
            .await,
        Err(FlexError::TooManyFields {
            max: flex_ports::MAX_FLEX_ATTACHED_FIELDS,
            ..
        })
    ));
    assert!(
        !service
            .find_by_id(&db, tenant, inactive.id)
            .await
            .unwrap()
            .unwrap()
            .is_active
    );
    service
        .deactivate(&db, tenant, None, first.unwrap())
        .await
        .unwrap();
    let (activated, _) = service
        .update(&db, tenant, None, inactive.id, input)
        .await
        .unwrap();
    assert!(activated.is_active);
    assert_eq!(
        service
            .get_schema(&db, tenant)
            .await
            .unwrap()
            .active_definitions()
            .len(),
        flex_ports::MAX_FLEX_ATTACHED_FIELDS
    );

    // An invalid legacy/manual write must not produce a silently truncated schema.
    use flex::attached_definitions::{Column, Entity};
    Entity::update_many()
        .col_expr(Column::IsActive, sea_orm::sea_query::Expr::value(true))
        .filter(Column::Id.eq(first.unwrap()))
        .exec(&db)
        .await
        .unwrap();
    assert_eq!(
        service.list_active(&db, tenant).await.unwrap().len(),
        flex_ports::MAX_FLEX_ATTACHED_FIELDS + 1
    );
    assert!(matches!(
        service.get_schema(&db, tenant).await,
        Err(FlexError::TooManyFields { .. })
    ));
    let mut registry = FieldDefRegistry::new();
    registry.register(Arc::new(service)).unwrap();
    let provider = FlexAttachedFieldReadService::new(db, registry);
    let context = PortContext::new(tenant.to_string(), PortActor::system(), "en", "overflow")
        .with_deadline(Duration::from_secs(5));
    let error = provider
        .read_attached_schema(context, TAXONOMY_CATEGORY_ENTITY_TYPE)
        .await
        .unwrap_err();
    assert_eq!(error.code, "flex.attached_schema_invalid");
}

const TAXONOMY_CATEGORY_ENTITY_TYPE: &str = "taxonomy.category";

#[tokio::test]
async fn generic_definition_rejects_bad_create_and_incompatible_update_atomically() {
    use rustok_core::field_schema::ValidationRule;
    use serde_json::json;
    let db = setup().await;
    let tenant = Uuid::new_v4();
    let service = GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    );
    let mut invalid = create_command("invalid", false);
    invalid.field_type = FieldType::Select;
    assert!(service.create(&db, tenant, None, invalid).await.is_err());
    let mut input = create_command("safe", true);
    input.default_value = Some(json!("original"));
    input.validation = Some(ValidationRule {
        min: Some(2.0),
        ..Default::default()
    });
    let (created, _) = service.create(&db, tenant, None, input).await.unwrap();
    for patch in [
        UpdateFieldDefinitionCommand {
            is_localized: Some(false),
            ..Default::default()
        },
        UpdateFieldDefinitionCommand {
            default_value: Some(json!(42)),
            ..Default::default()
        },
        UpdateFieldDefinitionCommand {
            validation: Some(ValidationRule {
                min: Some(9.0),
                ..Default::default()
            }),
            ..Default::default()
        },
    ] {
        assert!(
            service
                .update(&db, tenant, None, created.id, patch)
                .await
                .is_err()
        );
    }
    // Definition ownership alone is not proof of complete value storage.
    assert!(
        service
            .update(
                &db,
                tenant,
                None,
                created.id,
                UpdateFieldDefinitionCommand {
                    verify_existing_values: true,
                    validation: Some(ValidationRule {
                        min: Some(3.0),
                        ..Default::default()
                    }),
                    ..Default::default()
                }
            )
            .await
            .is_err()
    );
    let rows = service.list_all(&db, tenant).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].is_localized);
    assert_eq!(rows[0].default_value, Some(json!("original")));
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        1
    );
    let (updated, _) = service
        .update(
            &db,
            tenant,
            None,
            created.id,
            UpdateFieldDefinitionCommand {
                label: Some(HashMap::from([
                    ("en".into(), "Label".into()),
                    ("fr".into(), "Libellé".into()),
                ])),
                validation: Some(ValidationRule {
                    min: Some(1.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.label, json!({"en":"Label","fr":"Libellé"}));
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn selected_definition_directory_reads_real_category_storage_and_rejects_foreign_scope() {
    use flex::{FieldDefinitionCachePort, FieldDefinitionView, NativeFlexDefinitionReader};
    use flex_ports::{FlexDefinitionLookup, FlexDefinitionReadPort, FlexDefinitionReadRequest};
    use rustok_api::PortErrorKind;
    struct NoCache;
    #[async_trait::async_trait]
    impl FieldDefinitionCachePort for NoCache {
        async fn get(&self, _: Uuid, _: &str) -> Option<Vec<FieldDefinitionView>> {
            None
        }
        async fn set(&self, _: Uuid, _: &str, _: Vec<FieldDefinitionView>) {}
        async fn invalidate(&self, _: Uuid, _: &str) {}
    }
    let db = setup().await;
    let tenant = Uuid::new_v4();
    let store = Arc::new(GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    ));
    let (active, _) = store
        .create(&db, tenant, None, create_command("active", false))
        .await
        .unwrap();
    let (inactive, _) = store
        .create(&db, tenant, None, create_command("inactive", true))
        .await
        .unwrap();
    store
        .deactivate(&db, tenant, None, inactive.id)
        .await
        .unwrap();
    let mut registry = FieldDefRegistry::new();
    registry.register(store).unwrap();
    let reader = NativeFlexDefinitionReader::new(registry, db, Arc::new(NoCache));
    let context = |tenant: Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::system(),
            "en",
            "category-directory",
        )
        .with_deadline(Duration::from_secs(1))
    };
    let mut request = FlexDefinitionReadRequest {
        tenant_id: tenant,
        entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE.into(),
        lookup: FlexDefinitionLookup::All,
    };
    let rows = reader
        .read_definitions(context(tenant), request.clone())
        .await
        .unwrap();
    rows.verify_for(&request).unwrap();
    assert_eq!(rows.definitions.len(), 2);
    assert!(
        rows.definitions
            .iter()
            .any(|r| r.id == active.id && r.is_active)
    );
    assert!(
        rows.definitions
            .iter()
            .any(|r| r.id == inactive.id && !r.is_active)
    );
    request.lookup = FlexDefinitionLookup::ById(inactive.id);
    assert_eq!(
        reader
            .read_definitions(context(tenant), request.clone())
            .await
            .unwrap()
            .definitions[0]
            .id,
        inactive.id
    );
    assert_eq!(
        reader
            .read_definitions(context(Uuid::new_v4()), request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let other = Uuid::new_v4();
    request.tenant_id = other;
    assert!(
        reader
            .read_definitions(context(other), request.clone())
            .await
            .unwrap()
            .definitions
            .is_empty()
    );
    request.entity_type = "product".into();
    assert_eq!(
        reader
            .read_definitions(context(other), request)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Unavailable
    );
}

#[tokio::test]
async fn selected_definition_create_replays_historical_receipt_and_refuses_substitution() {
    use flex::NativeFlexDefinitionCommands;
    use flex_ports::{
        FlexDefinitionCreatePort, FlexDefinitionCreateRequest, definition_operation_id,
    };
    use rustok_api::PortErrorKind;

    let db = setup().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let store = Arc::new(GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    ));
    let mut registry = FieldDefRegistry::new();
    registry
        .register_declared(
            flex_ports::FlexDonorDescriptor {
                owner: "taxonomy",
                entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
                resource: None,
                storage: flex_ports::FlexDonorStorage::FlexValues,
                versioned: None,
            },
            store.clone(),
        )
        .unwrap();
    let creator = NativeFlexDefinitionCommands::new(db.clone(), registry);
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::user(actor.to_string()),
        "en",
        "selected-create",
    )
    .with_deadline(Duration::from_secs(2))
    .with_idempotency_key("category-create")
    .with_claim(rustok_api::Permission::FLEX_SCHEMAS_CREATE.to_string());
    let request = FlexDefinitionCreateRequest {
        tenant_id: tenant,
        entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE.into(),
        actor_id: actor,
        operation_id: definition_operation_id(&context).unwrap(),
        command: create_command("selected_receipt", false),
    };
    let mut denied = context.clone();
    denied.claims.clear();
    assert_eq!(
        creator
            .create_definition(denied, request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        0
    );
    let first = creator
        .create_definition(context.clone(), request.clone())
        .await
        .unwrap();
    first.verify_for(&request).unwrap();
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        creator
            .create_definition(context.clone(), request.clone())
            .await
            .unwrap(),
        first
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        1
    );
    let mut substituted = request.clone();
    substituted
        .command
        .label
        .insert("en".into(), "Changed".into());
    assert_eq!(
        creator
            .create_definition(context.clone(), substituted)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let other_actor = Uuid::new_v4();
    let mut foreign_actor = request.clone();
    foreign_actor.actor_id = other_actor;
    let mut foreign_context = context.clone();
    foreign_context.actor = PortActor::user(other_actor.to_string());
    assert_eq!(
        creator
            .create_definition(foreign_context, foreign_actor)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    store
        .deactivate(&db, tenant, Some(actor), first.definition.id)
        .await
        .unwrap();
    assert_eq!(
        creator.create_definition(context, request).await.unwrap(),
        first
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        2
    );
    assert!(
        !store
            .find_by_id(&db, tenant, first.definition.id)
            .await
            .unwrap()
            .unwrap()
            .is_active
    );
}

#[tokio::test]
async fn selected_definition_create_receipt_failure_rolls_back_row_and_outbox_then_exact_retry_succeeds()
 {
    use flex::NativeFlexDefinitionCommands;
    use flex_ports::{
        FlexDefinitionCreatePort, FlexDefinitionCreateRequest, definition_operation_id,
    };
    use rustok_api::PortErrorKind;

    let db = setup().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let store = Arc::new(GenericAttachedFieldDefinitionService::new(
        TAXONOMY_CATEGORY_ENTITY_TYPE,
        Arc::new(OutboxTransport::new(db.clone())),
    ));
    let mut registry = FieldDefRegistry::new();
    registry
        .register_declared(
            flex_ports::FlexDonorDescriptor {
                owner: "taxonomy",
                entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
                resource: None,
                storage: flex_ports::FlexDonorStorage::FlexValues,
                versioned: None,
            },
            store.clone(),
        )
        .unwrap();
    let creator = NativeFlexDefinitionCommands::new(db.clone(), registry);
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::user(actor.to_string()),
        "en",
        "receipt-rollback",
    )
    .with_deadline(Duration::from_secs(2))
    .with_idempotency_key("rollback-create")
    .with_claim(rustok_api::Permission::FLEX_SCHEMAS_CREATE.to_string());
    let request = FlexDefinitionCreateRequest {
        tenant_id: tenant,
        entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE.into(),
        actor_id: actor,
        operation_id: definition_operation_id(&context).unwrap(),
        command: create_command("rollback_receipt", false),
    };
    db.execute_unprepared("CREATE TRIGGER fail_flex_receipt BEFORE INSERT ON flex_definition_command_receipts BEGIN SELECT RAISE(ABORT, 'fixture receipt failure'); END")
        .await.unwrap();
    assert_eq!(
        creator
            .create_definition(context.clone(), request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Unavailable
    );
    assert!(store.list_all(&db, tenant).await.unwrap().is_empty());
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        0
    );
    db.execute_unprepared("DROP TRIGGER fail_flex_receipt")
        .await
        .unwrap();
    let receipt = creator
        .create_definition(context.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(
        creator.create_definition(context, request).await.unwrap(),
        receipt
    );
    assert_eq!(store.list_all(&db, tenant).await.unwrap().len(), 1);
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn selected_definition_create_requires_declared_accounting_manage_claim() {
    use flex::NativeFlexDefinitionCommands;
    use flex_ports::{
        FlexDefinitionCreatePort, FlexDefinitionCreateRequest, FlexDonorDescriptor,
        FlexDonorStorage, definition_operation_id,
    };
    use rustok_api::{Permission, PortErrorKind, Resource};

    let db = setup().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let descriptor = FlexDonorDescriptor {
        owner: "accounting",
        entity_type: "accounting.document",
        resource: Some(Resource::Accounting),
        storage: FlexDonorStorage::OwnerAnnotations,
        versioned: None,
    };
    let store = Arc::new(GenericAttachedFieldDefinitionService::for_declared_donor(
        &descriptor,
        Arc::new(OutboxTransport::new(db.clone())),
    ));
    let mut registry = FieldDefRegistry::new();
    registry
        .register_declared(descriptor, store.clone())
        .unwrap();
    let creator = NativeFlexDefinitionCommands::new(db.clone(), registry);
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::user(actor.to_string()),
        "en",
        "accounting-create",
    )
    .with_deadline(Duration::from_secs(1))
    .with_idempotency_key("accounting-project")
    .with_claim(Permission::FLEX_SCHEMAS_CREATE.to_string());
    let request = FlexDefinitionCreateRequest {
        tenant_id: tenant,
        entity_type: descriptor.entity_type.into(),
        actor_id: actor,
        operation_id: definition_operation_id(&context).unwrap(),
        command: create_command("project", false),
    };
    assert_eq!(
        creator
            .create_definition(context.clone(), request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    assert!(store.list_all(&db, tenant).await.unwrap().is_empty());
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        0
    );
    let authorized = context
        .clone()
        .with_claim(Permission::ACCOUNTING_MANAGE.to_string());
    let receipt = creator
        .create_definition(authorized.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(
        creator
            .create_definition(authorized, request.clone())
            .await
            .unwrap(),
        receipt
    );
    // Receipt replay does not bypass current owner admission.
    assert_eq!(
        creator
            .create_definition(context, request)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
}

#[tokio::test]
async fn selected_definition_update_cas_reactivation_and_cross_command_replay() {
    use flex::NativeFlexDefinitionCommands;
    use flex_ports::{
        FlexDefinitionCreatePort, FlexDefinitionCreateRequest, FlexDefinitionUpdatePort,
        FlexDefinitionUpdateRequest, FlexDonorDescriptor, FlexDonorStorage,
        definition_operation_id, definition_revision,
    };
    use rustok_api::{Permission, PortErrorKind};
    let db = setup().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let descriptor = FlexDonorDescriptor {
        owner: "taxonomy",
        entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
        resource: None,
        storage: FlexDonorStorage::FlexValues,
        versioned: None,
    };
    let store = Arc::new(GenericAttachedFieldDefinitionService::for_declared_donor(
        &descriptor,
        Arc::new(OutboxTransport::new(db.clone())),
    ));
    let mut registry = FieldDefRegistry::new();
    registry
        .register_declared(descriptor, store.clone())
        .unwrap();
    let commands = NativeFlexDefinitionCommands::new(db.clone(), registry);
    let context = |key: &str| {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "definition-update",
        )
        .with_deadline(Duration::from_secs(2))
        .with_idempotency_key(key)
        .with_claim(Permission::FLEX_SCHEMAS_CREATE.to_string())
        .with_claim(Permission::FLEX_SCHEMAS_UPDATE.to_string())
    };
    let create_ctx = context("create");
    let created = commands
        .create_definition(
            create_ctx.clone(),
            FlexDefinitionCreateRequest {
                tenant_id: tenant,
                actor_id: actor,
                entity_type: descriptor.entity_type.into(),
                operation_id: definition_operation_id(&create_ctx).unwrap(),
                command: create_command("cas_field", false),
            },
        )
        .await
        .unwrap();
    let revision = definition_revision(&created.definition).unwrap();
    let mut request = FlexDefinitionUpdateRequest {
        tenant_id: tenant,
        actor_id: actor,
        entity_type: descriptor.entity_type.into(),
        operation_id: definition_operation_id(&create_ctx).unwrap(),
        definition_id: created.definition.id,
        expected_revision: revision.clone(),
        command: UpdateFieldDefinitionCommand {
            label: Some(HashMap::from([("en".into(), "Changed".into())])),
            ..Default::default()
        },
    };
    assert_eq!(
        commands
            .update_definition(create_ctx, request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let update_ctx = context("update");
    request.operation_id = definition_operation_id(&update_ctx).unwrap();
    let receipt = commands
        .update_definition(update_ctx.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(receipt.previous, created.definition);
    assert_eq!(
        receipt.definition.label,
        serde_json::json!({"en": "Changed"})
    );
    assert_ne!(definition_revision(&receipt.definition).unwrap(), revision);
    assert_eq!(
        commands
            .update_definition(update_ctx.clone(), request.clone())
            .await
            .unwrap(),
        receipt
    );
    let mut changed = request.clone();
    changed.command.label = Some(HashMap::from([("en".into(), "Substitution".into())]));
    assert_eq!(
        commands
            .update_definition(update_ctx, changed)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let stale_ctx = context("stale");
    let mut stale = request.clone();
    stale.operation_id = definition_operation_id(&stale_ctx).unwrap();
    assert_eq!(
        commands
            .update_definition(stale_ctx, stale)
            .await
            .unwrap_err()
            .code,
        "flex.definition_revision_conflict"
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        2
    );

    // Native soft deletion changes the observed predecessor, and the same
    // selected update command performs reactivation without a second executor.
    store
        .deactivate(&db, tenant, Some(actor), created.definition.id)
        .await
        .unwrap();
    let inactive = store
        .find_by_id(&db, tenant, created.definition.id)
        .await
        .unwrap()
        .unwrap();
    let reactivate_ctx = context("reactivate");
    let reactivate = FlexDefinitionUpdateRequest {
        operation_id: definition_operation_id(&reactivate_ctx).unwrap(),
        expected_revision: definition_revision(&inactive).unwrap(),
        command: UpdateFieldDefinitionCommand {
            is_active: Some(true),
            ..Default::default()
        },
        ..request.clone()
    };
    let reactivated = commands
        .update_definition(reactivate_ctx.clone(), reactivate.clone())
        .await
        .unwrap();
    assert!(!reactivated.previous.is_active && reactivated.definition.is_active);
    // Restoring the same content and activity flag after deactivate/reactivate
    // cannot revive the predecessor token from before the intervening writes.
    assert_eq!(reactivated.definition.label, receipt.definition.label);
    assert_ne!(
        definition_revision(&reactivated.definition).unwrap(),
        definition_revision(&receipt.definition).unwrap()
    );
    let aba_ctx = context("stale-after-aba");
    let aba = FlexDefinitionUpdateRequest {
        operation_id: definition_operation_id(&aba_ctx).unwrap(),
        expected_revision: definition_revision(&receipt.definition).unwrap(),
        ..request.clone()
    };
    assert_eq!(
        commands
            .update_definition(aba_ctx, aba)
            .await
            .unwrap_err()
            .code,
        "flex.definition_revision_conflict"
    );
    assert_eq!(
        commands
            .update_definition(reactivate_ctx, reactivate)
            .await
            .unwrap(),
        reactivated
    );
    // Replay of the older exact update is independent of the later state.
    assert_eq!(
        commands
            .update_definition(context("update"), request)
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        4
    );
}

#[tokio::test]
async fn selected_definition_update_receipt_failure_rolls_back_predecessor_and_outbox() {
    use flex::NativeFlexDefinitionCommands;
    use flex_ports::{
        FlexDefinitionUpdatePort, FlexDefinitionUpdateRequest, FlexDonorDescriptor,
        FlexDonorStorage, definition_operation_id, definition_revision,
    };
    use rustok_api::{Permission, PortErrorKind};
    let db = setup().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let descriptor = FlexDonorDescriptor {
        owner: "accounting",
        entity_type: "accounting.document",
        resource: Some(rustok_api::Resource::Accounting),
        storage: FlexDonorStorage::OwnerAnnotations,
        versioned: None,
    };
    let store = Arc::new(GenericAttachedFieldDefinitionService::for_declared_donor(
        &descriptor,
        Arc::new(OutboxTransport::new(db.clone())),
    ));
    let (before, _) = store
        .create(
            &db,
            tenant,
            Some(actor),
            create_command("update_rollback", false),
        )
        .await
        .unwrap();
    let mut registry = FieldDefRegistry::new();
    registry
        .register_declared(descriptor, store.clone())
        .unwrap();
    let commands = NativeFlexDefinitionCommands::new(db.clone(), registry);
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::user(actor.to_string()),
        "en",
        "selected-update",
    )
    .with_deadline(Duration::from_secs(2))
    .with_idempotency_key("update")
    .with_claim(Permission::FLEX_SCHEMAS_UPDATE.to_string());
    let request = FlexDefinitionUpdateRequest {
        tenant_id: tenant,
        actor_id: actor,
        entity_type: descriptor.entity_type.into(),
        operation_id: definition_operation_id(&context).unwrap(),
        definition_id: before.id,
        expected_revision: definition_revision(&before).unwrap(),
        command: UpdateFieldDefinitionCommand {
            position: Some(4),
            ..Default::default()
        },
    };
    assert_eq!(
        commands
            .update_definition(context.clone(), request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    let authorized = context
        .clone()
        .with_claim(Permission::ACCOUNTING_MANAGE.to_string());
    db.execute_unprepared("CREATE TRIGGER fail_update_receipt BEFORE INSERT ON flex_definition_command_receipts BEGIN SELECT RAISE(ABORT, 'fixture receipt failure'); END").await.unwrap();
    assert_eq!(
        commands
            .update_definition(authorized.clone(), request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Unavailable
    );
    assert_eq!(
        store
            .find_by_id(&db, tenant, before.id)
            .await
            .unwrap()
            .unwrap(),
        before
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        1
    );
    db.execute_unprepared("DROP TRIGGER fail_update_receipt")
        .await
        .unwrap();
    let receipt = commands
        .update_definition(authorized.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(receipt.definition.position, 4);
    assert_eq!(
        commands
            .update_definition(authorized, request.clone())
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(
        commands
            .update_definition(context, request)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn selected_deactivate_cas_receipt_and_replay_after_reactivation() {
    use flex::NativeFlexDefinitionCommands;
    use flex_ports::{
        FlexDefinitionDeactivatePort, FlexDefinitionDeactivateRequest, FlexDefinitionUpdatePort,
        FlexDefinitionUpdateRequest, FlexDonorDescriptor, FlexDonorStorage,
        definition_operation_id, definition_revision,
    };
    use rustok_api::{Permission, PortErrorKind};
    let db = setup().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let descriptor = FlexDonorDescriptor {
        owner: "taxonomy",
        entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
        resource: None,
        storage: FlexDonorStorage::FlexValues,
        versioned: None,
    };
    let store = Arc::new(GenericAttachedFieldDefinitionService::for_declared_donor(
        &descriptor,
        Arc::new(OutboxTransport::new(db.clone())),
    ));
    let (before, _) = store
        .create(
            &db,
            tenant,
            Some(actor),
            create_command("deactivate_receipt", false),
        )
        .await
        .unwrap();
    let mut registry = FieldDefRegistry::new();
    registry
        .register_declared(descriptor, store.clone())
        .unwrap();
    let commands = NativeFlexDefinitionCommands::new(db.clone(), registry);
    let context = |key: &str| {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "deactivate",
        )
        .with_deadline(Duration::from_secs(2))
        .with_idempotency_key(key)
        .with_claim(Permission::FLEX_SCHEMAS_DELETE.to_string())
        .with_claim(Permission::FLEX_SCHEMAS_UPDATE.to_string())
    };
    let ctx = context("deactivate");
    let request = FlexDefinitionDeactivateRequest {
        tenant_id: tenant,
        actor_id: actor,
        entity_type: descriptor.entity_type.into(),
        operation_id: definition_operation_id(&ctx).unwrap(),
        definition_id: before.id,
        expected_revision: definition_revision(&before).unwrap(),
    };
    let mut denied = ctx.clone();
    denied.claims = vec![Permission::FLEX_SCHEMAS_UPDATE.to_string()];
    assert_eq!(
        commands
            .deactivate_definition(denied, request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    db.execute_unprepared("CREATE TRIGGER fail_deactivate_receipt BEFORE INSERT ON flex_definition_command_receipts BEGIN SELECT RAISE(ABORT, 'fixture receipt failure'); END").await.unwrap();
    assert_eq!(
        commands
            .deactivate_definition(ctx.clone(), request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Unavailable
    );
    assert_eq!(
        store
            .find_by_id(&db, tenant, before.id)
            .await
            .unwrap()
            .unwrap(),
        before
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        1
    );
    db.execute_unprepared("DROP TRIGGER fail_deactivate_receipt")
        .await
        .unwrap();
    let receipt = commands
        .deactivate_definition(ctx.clone(), request.clone())
        .await
        .unwrap();
    assert!(!receipt.definition.is_active);
    assert_eq!(
        commands
            .deactivate_definition(ctx.clone(), request.clone())
            .await
            .unwrap(),
        receipt
    );
    let stale_ctx = context("stale-deactivate");
    let stale = FlexDefinitionDeactivateRequest {
        operation_id: definition_operation_id(&stale_ctx).unwrap(),
        ..request.clone()
    };
    assert_eq!(
        commands
            .deactivate_definition(stale_ctx, stale)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let update_ctx = context("reactivate-after-deactivate");
    let reactivated = commands
        .update_definition(
            update_ctx.clone(),
            FlexDefinitionUpdateRequest {
                tenant_id: tenant,
                actor_id: actor,
                entity_type: descriptor.entity_type.into(),
                operation_id: definition_operation_id(&update_ctx).unwrap(),
                definition_id: before.id,
                expected_revision: definition_revision(&receipt.definition).unwrap(),
                command: UpdateFieldDefinitionCommand {
                    is_active: Some(true),
                    ..Default::default()
                },
            },
        )
        .await
        .unwrap();
    assert!(reactivated.definition.is_active);
    assert_eq!(
        commands.deactivate_definition(ctx, request).await.unwrap(),
        receipt
    );
    assert!(
        store
            .find_by_id(&db, tenant, before.id)
            .await
            .unwrap()
            .unwrap()
            .is_active
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        3
    );
}

#[tokio::test]
async fn selected_reorder_checks_complete_directory_and_rolls_back_every_event() {
    use flex::NativeFlexDefinitionCommands;
    use flex_ports::{
        FlexDefinitionOrderItem, FlexDefinitionReorderPort, FlexDefinitionReorderRequest,
        FlexDonorDescriptor, FlexDonorStorage, definition_operation_id, definition_revision,
    };
    use rustok_api::{Permission, PortErrorKind};
    let db = setup().await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let descriptor = FlexDonorDescriptor {
        owner: "taxonomy",
        entity_type: TAXONOMY_CATEGORY_ENTITY_TYPE,
        resource: None,
        storage: FlexDonorStorage::FlexValues,
        versioned: None,
    };
    let store = Arc::new(GenericAttachedFieldDefinitionService::for_declared_donor(
        &descriptor,
        Arc::new(OutboxTransport::new(db.clone())),
    ));
    let (a, _) = store
        .create(&db, tenant, Some(actor), create_command("first", false))
        .await
        .unwrap();
    let (b, _) = store
        .create(&db, tenant, Some(actor), create_command("second", false))
        .await
        .unwrap();
    store
        .deactivate(&db, tenant, Some(actor), b.id)
        .await
        .unwrap();
    let b = store.find_by_id(&db, tenant, b.id).await.unwrap().unwrap();
    let mut registry = FieldDefRegistry::new();
    registry
        .register_declared(descriptor, store.clone())
        .unwrap();
    let commands = NativeFlexDefinitionCommands::new(db.clone(), registry);
    let context = |key: &str| {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "reorder",
        )
        .with_deadline(Duration::from_secs(2))
        .with_idempotency_key(key)
        .with_claim(Permission::FLEX_SCHEMAS_UPDATE.to_string())
    };
    let ctx = context("reorder");
    let request = FlexDefinitionReorderRequest {
        tenant_id: tenant,
        entity_type: descriptor.entity_type.into(),
        actor_id: actor,
        operation_id: definition_operation_id(&ctx).unwrap(),
        items: vec![
            FlexDefinitionOrderItem {
                definition_id: b.id,
                expected_revision: definition_revision(&b).unwrap(),
            },
            FlexDefinitionOrderItem {
                definition_id: a.id,
                expected_revision: definition_revision(&a).unwrap(),
            },
        ],
    };
    let mut partial = request.clone();
    partial.items.pop();
    assert_eq!(
        commands
            .reorder_definitions(ctx.clone(), partial)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let mut stale = request.clone();
    stale.items[0].expected_revision = "a".repeat(64);
    assert_eq!(
        commands
            .reorder_definitions(ctx.clone(), stale)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    let mut duplicate = request.clone();
    duplicate.items[1] = duplicate.items[0].clone();
    assert_eq!(
        commands
            .reorder_definitions(ctx.clone(), duplicate)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
    // Fail the second row's event, after the first row and event were written.
    db.execute_unprepared("CREATE TRIGGER fail_second_reorder_event BEFORE INSERT ON sys_events WHEN NEW.event_type = 'field_definition.updated' AND (SELECT COUNT(*) FROM sys_events WHERE event_type = 'field_definition.updated') > 0 BEGIN SELECT RAISE(ABORT, 'fixture event failure'); END").await.unwrap();
    assert_eq!(
        commands
            .reorder_definitions(ctx.clone(), request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Unavailable
    );
    assert_eq!(
        store.find_by_id(&db, tenant, a.id).await.unwrap().unwrap(),
        a
    );
    assert_eq!(
        store.find_by_id(&db, tenant, b.id).await.unwrap().unwrap(),
        b
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        3
    );
    db.execute_unprepared("DROP TRIGGER fail_second_reorder_event")
        .await
        .unwrap();
    // Receipt failure after both rows and events have been written also rolls back.
    db.execute_unprepared("CREATE TRIGGER fail_reorder_receipt BEFORE INSERT ON flex_definition_command_receipts BEGIN SELECT RAISE(ABORT, 'fixture receipt failure'); END").await.unwrap();
    assert_eq!(
        commands
            .reorder_definitions(ctx.clone(), request.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Unavailable
    );
    assert_eq!(
        store.find_by_id(&db, tenant, a.id).await.unwrap().unwrap(),
        a
    );
    assert_eq!(
        store.find_by_id(&db, tenant, b.id).await.unwrap().unwrap(),
        b
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        3
    );
    db.execute_unprepared("DROP TRIGGER fail_reorder_receipt")
        .await
        .unwrap();
    let receipt = commands
        .reorder_definitions(ctx.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(
        receipt
            .definitions
            .iter()
            .map(|row| (row.id, row.position, row.is_active))
            .collect::<Vec<_>>(),
        vec![(b.id, 0, false), (a.id, 1, true)]
    );
    assert_eq!(receipt.event_ids.len(), 2);
    for id in &receipt.event_ids {
        assert!(
            rustok_outbox::entity::Entity::find_by_id(*id)
                .one(&db)
                .await
                .unwrap()
                .is_some()
        );
    }
    assert_eq!(
        commands
            .reorder_definitions(ctx.clone(), request.clone())
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        5
    );
    // Another creation invalidates full-directory CAS; the completed receipt
    // still replays only its historical two-row snapshot.
    store
        .create(&db, tenant, Some(actor), create_command("new", false))
        .await
        .unwrap();
    let stale_ctx = context("stale-order");
    let current_items = receipt
        .definitions
        .iter()
        .map(|row| FlexDefinitionOrderItem {
            definition_id: row.id,
            expected_revision: definition_revision(row).unwrap(),
        })
        .collect();
    let stale = FlexDefinitionReorderRequest {
        operation_id: definition_operation_id(&stale_ctx).unwrap(),
        items: current_items,
        ..request.clone()
    };
    assert_eq!(
        commands
            .reorder_definitions(stale_ctx, stale)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    assert_eq!(
        commands.reorder_definitions(ctx, request).await.unwrap(),
        receipt
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        6
    );
}
