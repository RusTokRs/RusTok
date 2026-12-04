#[test]
fn reactions_module_matches_canonical_contract() {
    let api = include_str!("../CRATE_API.md");
    assert!(api.contains("## Public surface"));
    assert!(api.contains("## Platform Capability Bindings"));
    assert!(api.contains("## Domain Collaborations"));
    assert!(api.contains("## Minimum Contract Set"));
    assert!(api.contains("### Input DTOs/Commands"));
    assert!(api.contains("### Domain Invariants"));
    assert!(api.contains("### Events / Outbox Side Effects"));
    assert!(api.contains("### Errors / Failure Codes"));

    use rustok_core::{ModuleKind, RusToKModule};
    let module = crate::ReactionsModule::new();

    assert_eq!(module.slug(), "reactions");
    assert_eq!(module.name(), "Reactions");
    assert_eq!(module.kind(), ModuleKind::Optional);
    assert_eq!(module.dependencies(), &["events"]);
}

#[tokio::test]
async fn apply_replay_repair_and_cleanup_work_without_event_storage() {
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    verify_owner_operations_without_event_storage(db).await;
}

#[tokio::test]
#[ignore = "requires a fresh PostgreSQL database"]
async fn postgres_apply_replay_repair_and_cleanup_work_without_event_storage() {
    let url =
        std::env::var("RUSTOK_REACTIONS_TEST_DATABASE_URL").expect("fresh PostgreSQL database URL");
    let db = sea_orm::Database::connect(url).await.unwrap();
    assert_eq!(db.get_database_backend(), sea_orm::DbBackend::Postgres);
    verify_owner_operations_without_event_storage(db).await;
}

async fn verify_owner_operations_without_event_storage(db: sea_orm::DatabaseConnection) {
    use std::time::Duration;

    use rustok_api::{PortActor, PortContext};
    use rustok_core::events::{EventBus, EventDispatcher, EventEnvelope};
    use rustok_core::{
        ModuleEventListenerContext, ModuleEventListenerRegistry, ModuleRuntimeExtensions,
        RusToKModule,
    };
    use rustok_events::DomainEvent;
    use rustok_outbox_storage::migration::{
        create_outbox_owner_receipt_integrity, create_outbox_temporal_clock,
        create_outbox_temporal_clock_integrity, create_owner_operation_receipts_table,
    };
    use sea_orm::{EntityTrait, PaginatorTrait, sea_query::Expr};
    use sea_orm_migration::SchemaManager;
    use uuid::Uuid;

    use crate::entities::{actor_state, aggregate, subject};
    use crate::*;

    struct Subjects;

    #[async_trait::async_trait]
    impl ReactionSubjectProvider for Subjects {
        fn source(&self) -> ReactionSourceSlug {
            ReactionSourceSlug::new("forum").unwrap()
        }

        fn display_name(&self) -> &'static str {
            "Test subjects"
        }

        fn supported_kinds(&self) -> Vec<ReactionSubjectKind> {
            vec![ReactionSubjectKind::new("topic").unwrap()]
        }

        fn deletion_bindings(&self) -> Vec<ReactionSubjectDeletionBinding> {
            vec![ReactionSubjectDeletionBinding {
                source: self.source(),
                kind: ReactionSubjectKind::new("topic").unwrap(),
                target_type: "forum_topic".to_string(),
            }]
        }

        async fn authorize(
            &self,
            _: PortContext,
            request: ReactionSubjectRequest,
        ) -> ReactionProviderResult<ReactionSubjectAuthorization> {
            Ok(ReactionSubjectAuthorization::Allowed {
                canonical_subject: request.subject,
                catalog: ReactionCatalog::try_new(
                    ReactionSelectionPolicy::Single,
                    vec![ReactionKey::new("like").unwrap()],
                )
                .unwrap(),
            })
        }
    }

    let schema = SchemaManager::new(&db);
    create_owner_operation_receipts_table(&schema)
        .await
        .unwrap();
    create_outbox_temporal_clock(&schema).await.unwrap();
    create_outbox_temporal_clock_integrity(&schema)
        .await
        .unwrap();
    create_outbox_owner_receipt_integrity(&schema)
        .await
        .unwrap();
    for migration in migrations::migrations() {
        migration.up(&schema).await.unwrap();
    }
    let module = ReactionsModule::new();
    let mut extensions = ModuleRuntimeExtensions::default();
    module.register_runtime_extensions(&mut extensions).unwrap();
    register_reaction_subject_provider(&mut extensions, Subjects).unwrap();
    let reactions = ReactionsService::new(
        db.clone(),
        reaction_subject_registry_from_extensions(&extensions).unwrap(),
    );

    let tenant = Uuid::new_v4();
    let user = Uuid::new_v4();
    let topic = Uuid::new_v4();
    let subject = ReactionSubjectRef::new(
        tenant,
        Subjects.source(),
        ReactionSubjectKind::new("topic").unwrap(),
        topic,
        1,
    )
    .unwrap();
    let command_id = Uuid::new_v4();
    let context = PortContext::new(
        tenant.to_string(),
        PortActor::user(user.to_string()),
        "en",
        "reactions-test",
    )
    .with_deadline(Duration::from_secs(5));
    let apply_context = context.clone().with_idempotency_key(command_id.to_string());
    let command = ApplyReactionCommand::new(
        ReactionCommandIdentity::new(command_id, user).unwrap(),
        subject.clone(),
        ReactionKey::new("like").unwrap(),
        ReactionAction::Add,
    );
    let applied = reactions
        .apply_reaction(apply_context.clone(), command.clone())
        .await
        .unwrap();
    assert!(applied.changed());
    assert_eq!(
        reactions
            .apply_reaction(apply_context, command)
            .await
            .unwrap(),
        applied
    );

    aggregate::Entity::update_many()
        .col_expr(aggregate::Column::Count, Expr::value(5_i64))
        .exec(&db)
        .await
        .unwrap();
    let repair_id = Uuid::new_v4();
    let repair = RepairReactionSubjectCommand::new(
        repair_id,
        ReactionReconciliationRequest::new(subject.clone(), 10).unwrap(),
    )
    .unwrap();
    let repair_context = context
        .clone()
        .with_idempotency_key(repair_id.to_string())
        .with_claim("reactions:reconcile");
    let repaired = reactions
        .repair_reconciliation(repair_context.clone(), repair.clone())
        .await
        .unwrap();
    assert!(repaired.changed);
    assert_eq!(
        reactions
            .repair_reconciliation(repair_context, repair)
            .await
            .unwrap(),
        repaired
    );
    let snapshot = reactions
        .read_reactions(
            context,
            ReactionReadRequest::new(subject, Some(user)).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(snapshot.aggregates()[0].count, 1);

    let mut listeners = ModuleEventListenerRegistry::new();
    module.register_event_listeners(
        &mut listeners,
        &ModuleEventListenerContext {
            db: db.clone(),
            extensions: &extensions,
        },
    );
    let handlers = listeners.into_handlers();
    assert_eq!(handlers.len(), 1);
    let unrelated_deletion = DomainEvent::TargetDeleted {
        target_type: "blog_post".to_string(),
        target_id: topic,
    };
    assert!(!handlers[0].handles(&unrelated_deletion));

    let bus = EventBus::new();
    let mut dispatcher = EventDispatcher::new(bus.clone());
    for handler in handlers {
        dispatcher.register_boxed(handler);
    }
    let dispatcher = dispatcher.start_with_contract_delivery().unwrap();
    let deletion = DomainEvent::TargetDeleted {
        target_type: "forum_topic".to_string(),
        target_id: topic,
    };
    bus.publish_root_envelope_and_wait(EventEnvelope::new(Uuid::new_v4(), None, deletion.clone()))
        .await
        .unwrap();
    assert_eq!(subject::Entity::find().count(&db).await.unwrap(), 1);

    let envelope = EventEnvelope::new(tenant, None, deletion);
    bus.publish_root_envelope_and_wait(envelope.clone())
        .await
        .unwrap();
    bus.publish_root_envelope_and_wait(envelope).await.unwrap();
    dispatcher.stop().await.unwrap();

    assert_eq!(subject::Entity::find().count(&db).await.unwrap(), 0);
    assert_eq!(actor_state::Entity::find().count(&db).await.unwrap(), 0);
    assert_eq!(aggregate::Entity::find().count(&db).await.unwrap(), 0);
    assert!(!schema.has_table("sys_events").await.unwrap());
}
