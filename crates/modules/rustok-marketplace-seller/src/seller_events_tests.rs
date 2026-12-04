use std::{any::Any, sync::Arc};

use rustok_core::events::{EventTransport, ReliabilityLevel, TransactionalEventBus};
use rustok_events::{ContractEventEnvelope, EventEnvelope};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseBackend,
    DatabaseConnection, DatabaseTransaction, EntityTrait, QueryFilter, Set, Statement,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

use crate::dto::{
    MarketplaceSellerEventKind, MarketplaceSellerEventProvenance,
    MarketplaceSellerOnboardingStatus, MarketplaceSellerStatus,
    ReviewMarketplaceSellerOnboardingInput, SuspendMarketplaceSellerInput,
};
use crate::entities::{seller, seller_command_receipt, seller_event, seller_translation};
use crate::error::MarketplaceSellerError;
use crate::{
    MarketplaceSellerService, MarketplaceSellerTranslationExactLocaleApply,
    MarketplaceSellerTranslationService,
};

#[tokio::test]
async fn seller_event_timeline_is_bounded_newest_first_and_tenant_scoped() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant_id = Uuid::new_v4();
    let seller_id = insert_seller(&db, tenant_id).await;
    let now = chrono::Utc::now().fixed_offset();

    insert_event(
        &db,
        TestEventParams {
            tenant_id,
            seller_id,
            actor_id: Some(Uuid::new_v4()),
            locale: Some("en"),
            event_kind: "created",
            provenance: "command",
            created_at: now - chrono::Duration::seconds(1),
        },
    )
    .await;
    insert_event(
        &db,
        TestEventParams {
            tenant_id,
            seller_id,
            actor_id: Some(Uuid::new_v4()),
            locale: Some("en"),
            event_kind: "suspended",
            provenance: "command",
            created_at: now,
        },
    )
    .await;

    let service = MarketplaceSellerService::new(
        db.clone(),
        rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
            rustok_outbox_storage::OutboxTransport::new(db.clone()),
        )),
    );
    let events = service.list_events(tenant_id, seller_id, 1).await.unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event_kind, MarketplaceSellerEventKind::Suspended);
    assert_eq!(
        events[0].provenance,
        MarketplaceSellerEventProvenance::Command
    );

    assert!(matches!(
        service.list_events(other_tenant_id, seller_id, 10).await,
        Err(MarketplaceSellerError::SellerNotFound(id)) if id == seller_id
    ));
}

#[tokio::test]
async fn seller_event_attribution_constraint_accepts_truthful_provenance_only() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let seller_id = insert_seller(&db, tenant_id).await;
    let now = chrono::Utc::now().fixed_offset();

    insert_event(
        &db,
        TestEventParams {
            tenant_id,
            seller_id,
            actor_id: None,
            locale: None,
            event_kind: "legacy_suspension_snapshot",
            provenance: "legacy_snapshot",
            created_at: now,
        },
    )
    .await;

    let invalid = seller_event::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        seller_id: Set(seller_id),
        actor_id: Set(None),
        event_kind: Set("suspended".to_string()),
        locale: Set(Some("en".to_string())),
        provenance: Set("command".to_string()),
        note: Set(None),
        metadata: Set(serde_json::json!({})),
        created_at: Set(now),
    }
    .insert(&db)
    .await;
    assert!(
        invalid.is_err(),
        "command event without actor must fail DB CHECK"
    );
}

#[tokio::test]
async fn lifecycle_commands_commit_one_event_with_state_and_receipt() {
    let db = setup_database().await;
    rustok_outbox_storage::SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let seller_id = insert_seller_with_state(&db, tenant_id, "draft", "submitted").await;
    let service = MarketplaceSellerService::new(
        db.clone(),
        rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
            rustok_outbox_storage::OutboxTransport::new(db.clone()),
        )),
    );

    let review = ReviewMarketplaceSellerOnboardingInput {
        approved: true,
        note: Some("verification passed".to_string()),
    };
    let approved = service
        .review_onboarding_with_receipt(
            tenant_id,
            actor_id,
            "review-approved",
            "en",
            seller_id,
            review.clone(),
        )
        .await
        .unwrap();
    assert_eq!(approved.status, MarketplaceSellerStatus::Active);
    assert_eq!(
        approved.onboarding_status,
        MarketplaceSellerOnboardingStatus::Approved
    );
    assert_eq!(
        approved.onboarding_note.as_deref(),
        Some("verification passed")
    );

    let replay = service
        .review_onboarding_with_receipt(
            tenant_id,
            actor_id,
            "review-approved",
            "en",
            seller_id,
            review,
        )
        .await
        .unwrap();
    assert_eq!(replay.id, approved.id);
    assert_eq!(replay.onboarding_note, approved.onboarding_note);

    let suspended = service
        .suspend_seller_with_receipt(
            tenant_id,
            actor_id,
            "suspend-active",
            "en",
            seller_id,
            SuspendMarketplaceSellerInput {
                reason: "risk hold".to_string(),
            },
        )
        .await
        .unwrap();
    assert_eq!(suspended.suspension_reason.as_deref(), Some("risk hold"));
    let suspended_replay = service
        .suspend_seller_with_receipt(
            tenant_id,
            actor_id,
            "suspend-active",
            "en",
            seller_id,
            SuspendMarketplaceSellerInput {
                reason: "risk hold".to_string(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        suspended_replay.suspension_reason,
        suspended.suspension_reason
    );

    let reactivated = service
        .reactivate_seller_with_receipt(tenant_id, actor_id, "reactivate-seller", "en", seller_id)
        .await
        .unwrap();
    assert!(reactivated.suspension_reason.is_none());

    let events = service.list_events(tenant_id, seller_id, 20).await.unwrap();
    assert_eq!(events.len(), 3, "replay must not append duplicate events");
    for event in &events {
        assert_eq!(event.actor_id, Some(actor_id));
        assert_eq!(event.locale.as_deref(), Some("en"));
        assert_eq!(event.provenance, MarketplaceSellerEventProvenance::Command);
    }
    let kinds = events
        .iter()
        .map(|event| event.event_kind)
        .collect::<Vec<_>>();
    assert!(kinds.contains(&MarketplaceSellerEventKind::OnboardingApproved));
    assert!(kinds.contains(&MarketplaceSellerEventKind::Suspended));
    assert!(kinds.contains(&MarketplaceSellerEventKind::Reactivated));
    let review_event = events
        .iter()
        .find(|event| event.event_kind == MarketplaceSellerEventKind::OnboardingApproved)
        .unwrap();
    assert_eq!(review_event.note.as_deref(), Some("verification passed"));
    let suspension_event = events
        .iter()
        .find(|event| event.event_kind == MarketplaceSellerEventKind::Suspended)
        .unwrap();
    assert_eq!(suspension_event.note.as_deref(), Some("risk hold"));

    let projected = service
        .get_seller(tenant_id, seller_id, "en")
        .await
        .unwrap();
    assert_eq!(
        projected.onboarding_note.as_deref(),
        Some("verification passed")
    );
    assert!(projected.suspension_reason.is_none());

    let receipts = seller_command_receipt::Entity::find()
        .filter(seller_command_receipt::Column::TenantId.eq(tenant_id))
        .all(&db)
        .await
        .unwrap();
    assert_eq!(receipts.len(), 3);
    assert!(receipts.iter().all(|receipt| receipt.status == "completed"));
}

struct SelectedTestTransport;

#[async_trait::async_trait]
impl EventTransport for SelectedTestTransport {
    async fn publish(&self, _: EventEnvelope) -> rustok_core::Result<()> {
        Err(rustok_core::Error::External(
            "seller events must publish in the command transaction".to_string(),
        ))
    }

    fn supports_transactional_writes(&self) -> bool {
        true
    }

    async fn write_contract_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        event: ContractEventEnvelope,
    ) -> rustok_core::Result<()> {
        transaction
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO test_selected_events (event_type) VALUES (?)",
                [event.event_type().to_string().into()],
            ))
            .await?;
        Ok(())
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::Streaming
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[tokio::test]
async fn seller_writes_commit_through_the_selected_writer_without_outbox() {
    let db = setup_database().await;
    db.execute_unprepared("CREATE TABLE test_selected_events (event_type TEXT NOT NULL)")
        .await
        .unwrap();
    let tenant_id = Uuid::new_v4();
    let seller_id = insert_seller_with_state(&db, tenant_id, "draft", "submitted").await;
    let actor_id = Uuid::new_v4();
    let events = TransactionalEventBus::new(Arc::new(SelectedTestTransport));
    let service = MarketplaceSellerService::new(db.clone(), events.clone());

    for _ in 0..2 {
        let seller = service
            .review_onboarding_with_receipt(
                tenant_id,
                actor_id,
                "review-submitted-seller",
                "en",
                seller_id,
                ReviewMarketplaceSellerOnboardingInput {
                    approved: true,
                    note: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(seller.status, MarketplaceSellerStatus::Active);
    }

    let translations = MarketplaceSellerTranslationService::new(db.clone(), events);
    let before = translations
        .read_exact_locale(tenant_id, seller_id, "en", "fr")
        .await
        .unwrap();
    let applied = translations
        .apply_exact_locale(
            tenant_id,
            seller_id,
            MarketplaceSellerTranslationExactLocaleApply {
                source_locale: "en".to_string(),
                target_locale: "fr".to_string(),
                display_name: "Boutique test".to_string(),
                expected_resource_revision: before.resource_revision,
                expected_source_revision: before.source_revision,
                expected_target_revision: before.target_revision,
            },
        )
        .await
        .unwrap();
    assert_eq!(applied.target.display_name, "Boutique test");

    let event_types = db
        .query_all_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            "SELECT event_type FROM test_selected_events ORDER BY event_type",
        ))
        .await
        .unwrap()
        .into_iter()
        .map(|event| event.try_get::<String>("", "event_type").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        event_types,
        [
            "marketplace.seller.onboarding_approved",
            "marketplace.seller.profile_updated"
        ]
    );
}

#[tokio::test]
async fn event_insert_failure_rolls_back_state_and_pending_receipt() {
    let db = setup_database().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let seller_id = insert_seller_with_state(&db, tenant_id, "draft", "submitted").await;
    db.execute_raw(Statement::from_string(
        DatabaseBackend::Sqlite,
        "DROP TABLE marketplace_seller_events".to_string(),
    ))
    .await
    .unwrap();

    let service = MarketplaceSellerService::new(
        db.clone(),
        rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
            rustok_outbox_storage::OutboxTransport::new(db.clone()),
        )),
    );
    let result = service
        .review_onboarding_with_receipt(
            tenant_id,
            actor_id,
            "review-without-events-table",
            "en",
            seller_id,
            ReviewMarketplaceSellerOnboardingInput {
                approved: true,
                note: Some("must roll back".to_string()),
            },
        )
        .await;
    assert!(matches!(result, Err(MarketplaceSellerError::Database(_))));

    let persisted = seller::Entity::find_by_id(seller_id)
        .filter(seller::Column::TenantId.eq(tenant_id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(persisted.status, "draft");
    assert_eq!(persisted.onboarding_status, "submitted");
    assert!(persisted.activated_at.is_none());

    let receipt = seller_command_receipt::Entity::find()
        .filter(seller_command_receipt::Column::TenantId.eq(tenant_id))
        .filter(seller_command_receipt::Column::IdempotencyKey.eq("review-without-events-table"))
        .one(&db)
        .await
        .unwrap();
    assert!(
        receipt.is_none(),
        "pending receipt must roll back with state"
    );
}

async fn setup_database() -> DatabaseConnection {
    let url = format!(
        "sqlite:file:marketplace_seller_events_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await.unwrap();
    let manager = SchemaManager::new(&db);
    for migration in crate::migrations::migrations() {
        migration.up(&manager).await.unwrap();
    }
    db
}

async fn insert_seller(db: &DatabaseConnection, tenant_id: Uuid) -> Uuid {
    insert_seller_with_state(db, tenant_id, "draft", "draft").await
}

async fn insert_seller_with_state(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    status: &str,
    onboarding_status: &str,
) -> Uuid {
    let seller_id = Uuid::new_v4();
    let now = chrono::Utc::now().fixed_offset();
    seller::ActiveModel {
        id: Set(seller_id),
        tenant_id: Set(tenant_id),
        handle: Set(format!("seller-{seller_id}")),
        legal_name: Set(None),
        status: Set(status.to_string()),
        onboarding_status: Set(onboarding_status.to_string()),
        metadata: Set(serde_json::json!({})),
        created_at: Set(now),
        updated_at: Set(now),
        activated_at: Set(None),
        suspended_at: Set(None),
    }
    .insert(db)
    .await
    .unwrap();
    seller_translation::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        seller_id: Set(seller_id),
        locale: Set("en".to_string()),
        display_name: Set("Test seller".to_string()),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(db)
    .await
    .unwrap();
    seller_id
}

struct TestEventParams<'a> {
    tenant_id: Uuid,
    seller_id: Uuid,
    actor_id: Option<Uuid>,
    locale: Option<&'a str>,
    event_kind: &'a str,
    provenance: &'a str,
    created_at: chrono::DateTime<chrono::FixedOffset>,
}

async fn insert_event(db: &DatabaseConnection, params: TestEventParams<'_>) {
    seller_event::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(params.tenant_id),
        seller_id: Set(params.seller_id),
        actor_id: Set(params.actor_id),
        event_kind: Set(params.event_kind.to_string()),
        locale: Set(params.locale.map(str::to_string)),
        provenance: Set(params.provenance.to_string()),
        note: Set(None),
        metadata: Set(serde_json::json!({})),
        created_at: Set(params.created_at),
    }
    .insert(db)
    .await
    .unwrap();
}
