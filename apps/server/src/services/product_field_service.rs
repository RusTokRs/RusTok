//! Adapter for the historical product field-definition table.
super::historical_field_service::define_historical_field_service!(
    ProductFieldService,
    product_field_definitions,
    "product"
);

#[cfg(test)]
mod tests {
    use super::ProductFieldService;
    use crate::models::product_field_definitions::{MAX_FIELDS_PER_TENANT, Model};
    use chrono::Utc;
    use rustok_core::field_schema::{FieldType, FlexError};
    use rustok_events::DomainEvent;
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{ActiveModelTrait, ConnectionTrait, DatabaseConnection, EntityTrait, Set};
    use serde_json::json;
    use std::collections::HashMap;
    use uuid::Uuid;

    fn create_input(
        field_key: &str,
    ) -> crate::models::product_field_definitions::CreateFieldDefinitionInput {
        crate::models::product_field_definitions::CreateFieldDefinitionInput {
            field_key: field_key.to_string(),
            field_type: FieldType::Text,
            label: HashMap::from([("en".to_string(), "Label".to_string())]),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position: None,
        }
    }

    fn row(tenant_id: Uuid, field_key: &str) -> Model {
        let now = Utc::now().into();
        Model {
            id: Uuid::new_v4(),
            tenant_id,
            field_key: field_key.to_string(),
            field_type: "text".to_string(),
            label: json!({"en": "Label"}),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position: 0,
            is_active: true,
            created_at: now,
            updated_at: now,
        }
    }

    async fn test_db() -> DatabaseConnection {
        setup_test_db_with_migrations::<Migrator>().await
    }

    async fn insert_tenant(db: &DatabaseConnection, tenant_id: Uuid) {
        let mut tenant = crate::models::tenants::ActiveModel::new(
            "Field definitions test tenant",
            &format!("field-definitions-{tenant_id}"),
        );
        tenant.id = Set(tenant_id);
        tenant
            .insert(db)
            .await
            .expect("insert field definition test tenant");
    }

    async fn insert_row(db: &DatabaseConnection, model: Model) {
        crate::models::product_field_definitions::ActiveModel {
            id: Set(model.id),
            tenant_id: Set(model.tenant_id),
            field_key: Set(model.field_key),
            field_type: Set(model.field_type),
            label: Set(model.label),
            description: Set(model.description),
            is_localized: Set(model.is_localized),
            is_required: Set(model.is_required),
            default_value: Set(model.default_value),
            validation: Set(model.validation),
            position: Set(model.position),
            is_active: Set(model.is_active),
            created_at: Set(model.created_at),
            updated_at: Set(model.updated_at),
        }
        .insert(db)
        .await
        .expect("failed to insert product field definition");
    }

    #[tokio::test]
    async fn reorder_requires_complete_unique_list_and_writes_the_requested_order() {
        let tenant_id = Uuid::new_v4();
        let db = test_db().await;
        let events = rustok_outbox::OutboxTransport::new(db.clone());
        let mut first = row(tenant_id, "first");
        first.position = 10;
        let mut second = row(tenant_id, "second");
        second.position = 20;
        let mut third = row(tenant_id, "third");
        third.position = 30;
        let ids = [first.id, second.id, third.id];
        insert_row(&db, first).await;
        insert_row(&db, second).await;
        insert_row(&db, third).await;

        let partial = ProductFieldService::reorder(&db, &events, tenant_id, &[ids[0]])
            .await
            .expect_err("partial reorder must not leave position collisions");
        assert!(
            matches!(partial, FlexError::InvalidFieldKey(_)),
            "partial reorder must be reported as a malformed request: {partial:?}"
        );

        let duplicate =
            ProductFieldService::reorder(&db, &events, tenant_id, &[ids[0], ids[0], ids[2]])
                .await
                .expect_err("duplicate reorder ids must be rejected");
        assert!(
            matches!(duplicate, FlexError::InvalidFieldKey(_)),
            "duplicate reorder ids must be reported as a malformed request: {duplicate:?}"
        );

        let unknown = ProductFieldService::reorder(
            &db,
            &events,
            tenant_id,
            &[ids[0], ids[1], Uuid::new_v4()],
        )
        .await
        .expect_err("a reorder naming an unknown definition must be rejected");
        assert!(
            matches!(unknown, FlexError::NotFound(_)),
            "an unknown identifier is a missing definition, not a malformed request: {unknown:?}"
        );

        let unchanged = ProductFieldService::list_all(&db, tenant_id)
            .await
            .expect("load definitions after rejected requests");
        assert_eq!(
            unchanged
                .iter()
                .map(|definition| (definition.id, definition.position))
                .collect::<std::collections::HashMap<_, _>>(),
            std::collections::HashMap::from([(ids[0], 10), (ids[1], 20), (ids[2], 30)])
        );

        let reordered =
            ProductFieldService::reorder(&db, &events, tenant_id, &[ids[2], ids[0], ids[1]])
                .await
                .expect("reorder every field");
        assert_eq!(
            reordered
                .iter()
                .map(|definition| (definition.id, definition.position))
                .collect::<Vec<_>>(),
            vec![(ids[2], 0), (ids[0], 1), (ids[1], 2)]
        );
    }

    #[tokio::test]
    async fn create_rolls_back_definition_when_outbox_write_fails() {
        let tenant_id = Uuid::new_v4();
        let db = test_db().await;
        insert_tenant(&db, tenant_id).await;
        db.execute_unprepared("DROP TABLE sys_events")
            .await
            .expect("drop outbox table to inject event persistence failure");

        let error = ProductFieldService::create(
            &db,
            &rustok_outbox::OutboxTransport::new(db.clone()),
            tenant_id,
            Some(Uuid::new_v4()),
            create_input("phone"),
        )
        .await
        .expect_err("failed event persistence must roll back the field write");
        assert!(matches!(error, FlexError::Database(_)));
        assert!(
            ProductFieldService::list_all(&db, tenant_id)
                .await
                .expect("load definitions after rollback")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn create_rejects_invalid_field_key_without_hitting_database() {
        let db = test_db().await;
        let tenant_id = Uuid::new_v4();

        // No tenant row is inserted: reaching the database lookup would surface
        // `NotFound(tenant_id)` instead of the owner-owned key validation error.
        let too_long = "a".repeat(129);
        for invalid_key in ["", "Invalid", "1leading", "has-dash", too_long.as_str()] {
            let err = ProductFieldService::create(
                &db,
                &rustok_outbox::OutboxTransport::new(db.clone()),
                tenant_id,
                Some(Uuid::new_v4()),
                create_input(invalid_key),
            )
            .await
            .expect_err("invalid field key should fail before db access");

            match err {
                FlexError::InvalidFieldKey(key) => assert_eq!(key, invalid_key),
                other => panic!("unexpected error for {invalid_key:?}: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn create_rejects_duplicate_field_key() {
        let tenant_id = Uuid::new_v4();
        let db = test_db().await;
        insert_tenant(&db, tenant_id).await;
        insert_row(&db, row(tenant_id, "phone")).await;

        let err = ProductFieldService::create(
            &db,
            &rustok_outbox::OutboxTransport::new(db.clone()),
            tenant_id,
            Some(Uuid::new_v4()),
            create_input("phone"),
        )
        .await
        .expect_err("duplicate key should fail");

        match err {
            FlexError::DuplicateFieldKey(key) => assert_eq!(key, "phone"),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_enforces_max_active_fields_guardrail() {
        let tenant_id = Uuid::new_v4();
        let db = test_db().await;
        insert_tenant(&db, tenant_id).await;
        for idx in 0..MAX_FIELDS_PER_TENANT {
            insert_row(&db, row(tenant_id, &format!("field_{idx}"))).await;
        }

        let err = ProductFieldService::create(
            &db,
            &rustok_outbox::OutboxTransport::new(db.clone()),
            tenant_id,
            Some(Uuid::new_v4()),
            create_input("phone"),
        )
        .await
        .expect_err("max fields guardrail should fail");

        match err {
            FlexError::TooManyFields { entity_type, max } => {
                assert_eq!(entity_type, "product");
                assert_eq!(max, MAX_FIELDS_PER_TENANT);
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[tokio::test]
    async fn create_emits_field_definition_created_event() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let db = test_db().await;
        insert_tenant(&db, tenant_id).await;

        let (model, envelope) = ProductFieldService::create(
            &db,
            &rustok_outbox::OutboxTransport::new(db.clone()),
            tenant_id,
            Some(actor_id),
            create_input("phone"),
        )
        .await
        .expect("create should succeed");

        assert_eq!(model.field_key, "phone");
        let persisted_event = rustok_outbox::SysEvents::find_by_id(envelope.id)
            .one(&db)
            .await
            .expect("load the canonical outbox envelope")
            .expect("field definition event should be durable before return");
        assert_eq!(persisted_event.event_type, envelope.event_type);
        assert_eq!(envelope.tenant_id, tenant_id);
        assert_eq!(envelope.actor_id, Some(actor_id));
        match envelope.event {
            DomainEvent::FieldDefinitionCreated {
                tenant_id: event_tenant,
                entity_type,
                field_key,
                field_type,
            } => {
                assert_eq!(event_tenant, tenant_id);
                assert_eq!(entity_type, "product");
                assert_eq!(field_key, "phone");
                assert_eq!(field_type, "text");
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[tokio::test]
    async fn update_emits_field_definition_updated_event() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let existing = row(tenant_id, "phone");
        let id = existing.id;
        let db = test_db().await;
        insert_row(&db, existing).await;

        let input = crate::models::product_field_definitions::UpdateFieldDefinitionInput {
            is_required: Some(true),
            default_value: Some(json!("default")),
            ..Default::default()
        };

        let (model, envelope) = ProductFieldService::update(
            &db,
            &rustok_outbox::OutboxTransport::new(db.clone()),
            tenant_id,
            Some(actor_id),
            id,
            input,
        )
        .await
        .expect("update should succeed");

        assert!(model.is_required);
        assert!(!model.is_localized);
        assert_eq!(envelope.tenant_id, tenant_id);
        assert_eq!(envelope.actor_id, Some(actor_id));
        match envelope.event {
            DomainEvent::FieldDefinitionUpdated {
                tenant_id: event_tenant,
                entity_type,
                field_key,
            } => {
                assert_eq!(event_tenant, tenant_id);
                assert_eq!(entity_type, "product");
                assert_eq!(field_key, "phone");
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[tokio::test]
    async fn get_schema_rejects_unknown_active_field_type_and_allows_repair() {
        let tenant_id = Uuid::new_v4();
        let mut invalid = row(tenant_id, "legacy");
        invalid.field_type = "legacy_custom".to_string();
        let invalid_id = invalid.id;
        let db = test_db().await;
        insert_row(&db, row(tenant_id, "phone")).await;
        insert_row(&db, invalid).await;
        assert!(matches!(
            ProductFieldService::get_schema(&db, tenant_id).await,
            Err(FlexError::Database(_))
        ));
        ProductFieldService::deactivate(
            &db,
            &rustok_outbox::OutboxTransport::new(db.clone()),
            tenant_id,
            None,
            invalid_id,
        )
        .await
        .expect("invalid definition can be deactivated");
        let schema = ProductFieldService::get_schema(&db, tenant_id)
            .await
            .unwrap();
        assert_eq!(schema.active_definitions().len(), 1);
        assert_eq!(schema.active_definitions()[0].field_key, "phone");
    }

    #[tokio::test]
    async fn reactivation_enforces_same_capacity_as_create() {
        let tenant_id = Uuid::new_v4();
        let db = test_db().await;
        insert_tenant(&db, tenant_id).await;
        let first = row(tenant_id, "first");
        let first_id = first.id;
        insert_row(&db, first).await;
        for idx in 1..MAX_FIELDS_PER_TENANT {
            insert_row(&db, row(tenant_id, &format!("field_{idx}"))).await;
        }
        let mut inactive = row(tenant_id, "inactive");
        inactive.is_active = false;
        let id = inactive.id;
        insert_row(&db, inactive).await;
        let events = rustok_outbox::OutboxTransport::new(db.clone());
        let input = flex::UpdateFieldDefinitionCommand {
            is_active: Some(true),
            ..Default::default()
        };
        assert!(matches!(
            ProductFieldService::update(&db, &events, tenant_id, None, id, input.clone()).await,
            Err(FlexError::TooManyFields {
                max: MAX_FIELDS_PER_TENANT,
                ..
            })
        ));
        assert!(
            !ProductFieldService::find_by_id(&db, tenant_id, id)
                .await
                .unwrap()
                .unwrap()
                .is_active
        );
        ProductFieldService::deactivate(&db, &events, tenant_id, None, first_id)
            .await
            .unwrap();
        let (activated, _) = ProductFieldService::update(&db, &events, tenant_id, None, id, input)
            .await
            .unwrap();
        assert!(activated.is_active);
        assert_eq!(
            ProductFieldService::get_schema(&db, tenant_id)
                .await
                .unwrap()
                .active_definitions()
                .len(),
            MAX_FIELDS_PER_TENANT
        );
    }

    #[tokio::test]
    async fn update_returns_not_found_for_missing_definition() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let id = Uuid::new_v4();
        let db = test_db().await;

        let err = ProductFieldService::update(
            &db,
            &rustok_outbox::OutboxTransport::new(db.clone()),
            tenant_id,
            Some(actor_id),
            id,
            crate::models::product_field_definitions::UpdateFieldDefinitionInput::default(),
        )
        .await
        .expect_err("missing row should return not found");

        match err {
            FlexError::NotFound(missing_id) => assert_eq!(missing_id, id),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[tokio::test]
    async fn deactivate_returns_not_found_for_missing_definition() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let id = Uuid::new_v4();
        let db = test_db().await;

        let err = ProductFieldService::deactivate(
            &db,
            &rustok_outbox::OutboxTransport::new(db.clone()),
            tenant_id,
            Some(actor_id),
            id,
        )
        .await
        .expect_err("missing row should return not found");

        match err {
            FlexError::NotFound(missing_id) => assert_eq!(missing_id, id),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[tokio::test]
    async fn deactivate_emits_field_definition_deleted_event() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let model = row(tenant_id, "phone");
        let id = model.id;
        let db = test_db().await;
        insert_row(&db, model).await;

        let envelope = ProductFieldService::deactivate(
            &db,
            &rustok_outbox::OutboxTransport::new(db.clone()),
            tenant_id,
            Some(actor_id),
            id,
        )
        .await
        .expect("deactivate should succeed");

        assert_eq!(envelope.tenant_id, tenant_id);
        assert_eq!(envelope.actor_id, Some(actor_id));
        match envelope.event {
            DomainEvent::FieldDefinitionDeleted {
                tenant_id: e_tenant,
                entity_type,
                field_key,
            } => {
                assert_eq!(e_tenant, tenant_id);
                assert_eq!(entity_type, "product");
                assert_eq!(field_key, "phone");
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
}
