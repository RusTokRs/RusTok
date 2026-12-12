use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use rustok_core::MigrationSource;
use rustok_notifications::api::{
    AuthorizeNotificationTargetRequest, DescribeNotificationRequest, NotificationAudienceCandidate,
    NotificationAudienceCursor, NotificationAudiencePage, NotificationOpenAuthorization,
    NotificationPriority, NotificationProviderError, NotificationProviderResult,
    NotificationSemanticDescriptor, NotificationSourceEventRef, NotificationSourceProvider,
    NotificationSourceRegistry, NotificationSourceSlug, NotificationTargetKind,
    NotificationTargetRef, NotificationTemplateData, NotificationTemplateKey, NotificationTypeKey,
    ResolveNotificationAudienceRequest,
};
use rustok_notifications::{
    NotificationFanoutService, NotificationsModule,
    entities::{fanout_item, fanout_job, source_inbox},
    model::{NotificationJobStatus, NotificationSourceInboxStatus},
};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection,
    EntityTrait, PaginatorTrait, QueryFilter,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

const SOURCE: &str = "sparse-test-source";
const EVENT_TYPE: &str = "sparse.test.event";
const NOTIFICATION_TYPE: &str = "sparse.test.notification";
const PAGE_TWO: &str = "page-2";

#[derive(Clone)]
struct SparseSourceProvider {
    recipient_id: Uuid,
    target_id: Uuid,
    stall_after_sparse_page: bool,
    cycle: bool,
}

#[async_trait]
impl NotificationSourceProvider for SparseSourceProvider {
    fn slug(&self) -> NotificationSourceSlug {
        source_slug()
    }

    fn display_name(&self) -> &'static str {
        "Sparse test source"
    }

    fn supported_types(&self) -> Vec<NotificationTypeKey> {
        vec![event_type()]
    }

    async fn describe_event(
        &self,
        request: DescribeNotificationRequest,
    ) -> NotificationProviderResult<Option<NotificationSemanticDescriptor>> {
        if request.event.source() != &source_slug() || request.event.event_type() != &event_type() {
            return Err(NotificationProviderError::InvalidEvent);
        }
        let template_data = NotificationTemplateData::try_new(BTreeMap::from([(
            "source_event_id".to_string(),
            request.event.event_id().to_string(),
        )]))
        .map_err(|_| NotificationProviderError::InvalidEvent)?;
        Ok(Some(NotificationSemanticDescriptor {
            notification_type: notification_type(),
            template_key: NotificationTemplateKey::new(NOTIFICATION_TYPE)
                .expect("sparse test template key must stay valid"),
            target: NotificationTargetRef {
                owner: source_slug(),
                kind: NotificationTargetKind::new("sparse.test.target")
                    .expect("sparse test target kind must stay valid"),
                id: self.target_id,
            },
            actor_id: None,
            priority: NotificationPriority::Normal,
            template_data,
        }))
    }

    async fn resolve_audience(
        &self,
        request: ResolveNotificationAudienceRequest,
    ) -> NotificationProviderResult<NotificationAudiencePage> {
        if request.bounded_limit() == 0 {
            return Err(NotificationProviderError::Rejected);
        }
        match request
            .cursor
            .as_ref()
            .map(NotificationAudienceCursor::as_str)
        {
            None => NotificationAudiencePage::try_new(
                Vec::new(),
                Some(
                    NotificationAudienceCursor::new(PAGE_TWO)
                        .expect("sparse test cursor must stay valid"),
                ),
            ),
            Some(PAGE_TWO) if self.stall_after_sparse_page => NotificationAudiencePage::try_new(
                Vec::new(),
                Some(
                    NotificationAudienceCursor::new(PAGE_TWO)
                        .expect("stalled sparse cursor must stay valid"),
                ),
            ),
            Some(PAGE_TWO) if self.cycle => NotificationAudiencePage::try_new(
                Vec::new(),
                Some(NotificationAudienceCursor::new("page-3").unwrap()),
            ),
            Some("page-3") if self.cycle => NotificationAudiencePage::try_new(
                vec![NotificationAudienceCandidate {
                    recipient_id: self.recipient_id,
                }],
                Some(NotificationAudienceCursor::new(PAGE_TWO).unwrap()),
            ),
            Some(PAGE_TWO) => NotificationAudiencePage::try_new(
                vec![NotificationAudienceCandidate {
                    recipient_id: self.recipient_id,
                }],
                None,
            ),
            Some(_) => return Err(NotificationProviderError::InvalidEvent),
        }
        .map_err(|_| NotificationProviderError::Internal { retryable: false })
    }

    async fn authorize_target_open(
        &self,
        _request: AuthorizeNotificationTargetRequest,
    ) -> NotificationProviderResult<NotificationOpenAuthorization> {
        Ok(NotificationOpenAuthorization::Unavailable)
    }
}

#[tokio::test]
async fn sparse_audience_page_advances_without_creating_candidates() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    let recipient_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    insert_user(&db, tenant_id, recipient_id).await;
    let service = service(db.clone(), recipient_id, false);
    let job_id = materialize_job(&service, tenant_id).await;

    let sparse = service
        .process_fanout_page(job_id, "sparse-worker-1", 1)
        .await
        .expect("empty sparse page with an advancing cursor should persist");
    assert_eq!(sparse.candidates, 0);
    assert_eq!(sparse.inserted_items, 0);
    assert_eq!(sparse.next_cursor.as_deref(), Some(PAGE_TWO));
    assert!(!sparse.completed);
    assert_eq!(candidate_count(&db, tenant_id, job_id).await, 0);

    let terminal = service
        .process_fanout_page(job_id, "sparse-worker-2", 1)
        .await
        .expect("the page after a sparse cursor should complete normally");
    assert_eq!(terminal.candidates, 1);
    assert_eq!(terminal.inserted_items, 1);
    assert!(terminal.next_cursor.is_none());
    assert!(terminal.completed);
    assert_eq!(candidate_count(&db, tenant_id, job_id).await, 1);
}

#[tokio::test]
async fn sparse_audience_page_still_rejects_a_stalled_cursor() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    let recipient_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    insert_user(&db, tenant_id, recipient_id).await;
    let service = service(db.clone(), recipient_id, true);
    let job_id = materialize_job(&service, tenant_id).await;

    let sparse = service
        .process_fanout_page(job_id, "stall-worker-1", 1)
        .await
        .expect("the initial sparse page should advance");
    assert_eq!(sparse.next_cursor.as_deref(), Some(PAGE_TWO));

    let error = service
        .process_fanout_page(job_id, "stall-worker-2", 1)
        .await
        .expect_err("a repeated sparse cursor must fail closed");
    assert_eq!(error.stable_code(), "NOTIFICATION_FANOUT_CURSOR_STALLED");

    let job = fanout_job::Entity::find_by_id(job_id)
        .one(&db)
        .await
        .expect("fan-out job read should succeed")
        .expect("fan-out job should exist");
    assert_eq!(job.status, NotificationJobStatus::DeadLetter);
    assert_eq!(job.audience_cursor.as_deref(), Some(PAGE_TWO));
    assert_eq!(
        job.last_error_code.as_deref(),
        Some("NOTIFICATION_FANOUT_CURSOR_STALLED")
    );
    assert_eq!(candidate_count(&db, tenant_id, job_id).await, 0);
}

#[tokio::test]
async fn cursor_cycle_is_rejected_across_worker_restarts_without_partial_candidates() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    let recipient_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    insert_user(&db, tenant_id, recipient_id).await;
    let first = service_with_cycle(db.clone(), recipient_id, false, true);
    let job_id = materialize_job(&first, tenant_id).await;
    assert_eq!(
        first
            .process_fanout_page(job_id, "worker-a", 1)
            .await
            .unwrap()
            .next_cursor
            .as_deref(),
        Some(PAGE_TWO)
    );
    assert_eq!(
        first
            .process_fanout_page(job_id, "worker-b", 1)
            .await
            .unwrap()
            .next_cursor
            .as_deref(),
        Some("page-3")
    );
    drop(first);
    let restarted = service_with_cycle(db.clone(), recipient_id, false, true);
    let error = restarted
        .process_fanout_page(job_id, "worker-c", 1)
        .await
        .unwrap_err();
    assert_eq!(error.stable_code(), "NOTIFICATION_FANOUT_CURSOR_STALLED");
    let job = fanout_job::Entity::find_by_id(job_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.status, NotificationJobStatus::DeadLetter);
    assert_eq!(job.audience_cursor.as_deref(), Some("page-3"));
    assert_eq!(candidate_count(&db, tenant_id, job_id).await, 0);
}

#[tokio::test]
async fn retry_budget_counts_claims_and_expired_leases_and_resets_only_on_progress() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    let recipient_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    insert_user(&db, tenant_id, recipient_id).await;
    let healthy = service(db.clone(), recipient_id, false);
    let job_id = materialize_job(&healthy, tenant_id).await;
    let missing =
        NotificationFanoutService::new(db.clone(), Arc::new(NotificationSourceRegistry::default()));
    let past = chrono::Utc::now().fixed_offset() - chrono::Duration::minutes(2);
    for attempt in 1..=9 {
        let error = missing
            .process_fanout_page(job_id, "retry-worker", 1)
            .await
            .unwrap_err();
        assert!(error.is_retryable());
        let job = fanout_job::Entity::find_by_id(job_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(job.attempt_count, attempt);
        assert_eq!(job.status, NotificationJobStatus::RetryableError);
        assert!(job.next_attempt_at.is_some());
        fanout_job::Entity::update_many()
            .set(fanout_job::ActiveModel {
                next_attempt_at: Set(Some(past)),
                ..Default::default()
            })
            .filter(fanout_job::Column::Id.eq(job_id))
            .exec(&db)
            .await
            .unwrap();
    }
    let page = healthy
        .process_fanout_page(job_id, "progress-worker", 1)
        .await
        .unwrap();
    assert_eq!(page.next_cursor.as_deref(), Some(PAGE_TWO));
    let job = fanout_job::Entity::find_by_id(job_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.attempt_count, 0);
    assert_eq!(job.status, NotificationJobStatus::Pending);

    // The tenth admitted attempt crashed, leaving an expired fence.
    fanout_job::Entity::update_many()
        .set(fanout_job::ActiveModel {
            status: Set(NotificationJobStatus::Leased),
            attempt_count: Set(10),
            lease_owner: Set(Some("crashed-worker".into())),
            lease_expires_at: Set(Some(past)),
            ..Default::default()
        })
        .filter(fanout_job::Column::Id.eq(job_id))
        .exec(&db)
        .await
        .unwrap();
    let error = healthy
        .process_fanout_page(job_id, "restart-worker", 1)
        .await
        .unwrap_err();
    assert_eq!(error.stable_code(), "NOTIFICATION_FANOUT_RETRY_EXHAUSTED");
    assert!(!error.is_retryable());
    let job = fanout_job::Entity::find_by_id(job_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.status, NotificationJobStatus::DeadLetter);
    assert_eq!(job.attempt_count, 10);
    assert!(job.lease_owner.is_none());
    assert!(job.next_attempt_at.is_none());
    assert_eq!(job.audience_cursor.as_deref(), Some(PAGE_TWO));
    assert_eq!(candidate_count(&db, tenant_id, job_id).await, 0);
}

#[tokio::test]
async fn retryable_source_and_job_failures_become_terminal_on_last_attempt() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    let recipient_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    insert_user(&db, tenant_id, recipient_id).await;
    let healthy = service(db.clone(), recipient_id, false);
    let missing =
        NotificationFanoutService::new(db.clone(), Arc::new(NotificationSourceRegistry::default()));
    let source = healthy
        .enqueue_source_event(source_event(tenant_id))
        .await
        .unwrap();
    let job_id = materialize_job(&healthy, tenant_id).await;
    source_inbox::Entity::update_many()
        .set(source_inbox::ActiveModel {
            attempt_count: Set(9),
            ..Default::default()
        })
        .filter(source_inbox::Column::Id.eq(source.inbox_id))
        .exec(&db)
        .await
        .unwrap();
    fanout_job::Entity::update_many()
        .set(fanout_job::ActiveModel {
            attempt_count: Set(9),
            ..Default::default()
        })
        .filter(fanout_job::Column::Id.eq(job_id))
        .exec(&db)
        .await
        .unwrap();
    let source_error = missing
        .materialize_source_event(source.inbox_id, "retry-source")
        .await
        .unwrap_err();
    let job_error = missing
        .process_fanout_page(job_id, "retry-job", 1)
        .await
        .unwrap_err();
    for error in [source_error, job_error] {
        assert_eq!(error.stable_code(), "NOTIFICATION_FANOUT_RETRY_EXHAUSTED");
        assert!(!error.is_retryable());
    }
    let source = source_inbox::Entity::find_by_id(source.inbox_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let job = fanout_job::Entity::find_by_id(job_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(source.status, NotificationSourceInboxStatus::Rejected);
    assert_eq!(job.status, NotificationJobStatus::DeadLetter);
    assert_eq!(source.attempt_count, 10);
    assert_eq!(job.attempt_count, 10);
    assert!(source.completed_at.is_some());
    assert!(source.next_attempt_at.is_none());
    assert!(job.next_attempt_at.is_none());
}

fn service(
    db: DatabaseConnection,
    recipient_id: Uuid,
    stall_after_sparse_page: bool,
) -> NotificationFanoutService {
    service_with_cycle(db, recipient_id, stall_after_sparse_page, false)
}

fn service_with_cycle(
    db: DatabaseConnection,
    recipient_id: Uuid,
    stall_after_sparse_page: bool,
    cycle: bool,
) -> NotificationFanoutService {
    let mut registry = NotificationSourceRegistry::default();
    registry
        .register(SparseSourceProvider {
            recipient_id,
            target_id: Uuid::new_v4(),
            stall_after_sparse_page,
            cycle,
        })
        .expect("sparse source should register");
    NotificationFanoutService::new(db, Arc::new(registry))
}

async fn materialize_job(service: &NotificationFanoutService, tenant_id: Uuid) -> Uuid {
    let accepted = service
        .enqueue_source_event(source_event(tenant_id))
        .await
        .expect("sparse source event should enqueue");
    service
        .materialize_source_event(accepted.inbox_id, "sparse-materialize-worker")
        .await
        .expect("sparse source descriptor should materialize")
        .fanout_job_id
        .expect("materialized sparse source should link a fan-out job")
}

async fn candidate_count(db: &DatabaseConnection, tenant_id: Uuid, job_id: Uuid) -> u64 {
    fanout_item::Entity::find()
        .filter(fanout_item::Column::TenantId.eq(tenant_id))
        .filter(fanout_item::Column::FanoutJobId.eq(job_id))
        .count(db)
        .await
        .expect("fan-out item count should succeed")
}

fn source_event(tenant_id: Uuid) -> NotificationSourceEventRef {
    NotificationSourceEventRef::new(tenant_id, Uuid::new_v4(), source_slug(), event_type(), 1)
        .expect("sparse source event must stay valid")
}

fn source_slug() -> NotificationSourceSlug {
    NotificationSourceSlug::new(SOURCE).expect("sparse source slug must stay valid")
}

fn event_type() -> NotificationTypeKey {
    NotificationTypeKey::new(EVENT_TYPE).expect("sparse event type must stay valid")
}

fn notification_type() -> NotificationTypeKey {
    NotificationTypeKey::new(NOTIFICATION_TYPE).expect("sparse notification type must stay valid")
}

async fn setup() -> DatabaseConnection {
    let url = format!(
        "sqlite:file:notification_sparse_fanout_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("sparse fan-out sqlite database should connect");
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .expect("foreign keys should enable");
    db.execute_unprepared(
        r#"
        CREATE TABLE tenants (
            id BLOB PRIMARY KEY NOT NULL
        );
        CREATE TABLE users (
            id BLOB PRIMARY KEY NOT NULL,
            tenant_id BLOB NOT NULL,
            FOREIGN KEY (tenant_id) REFERENCES tenants(id) ON DELETE CASCADE,
            UNIQUE (tenant_id, id)
        );
        "#,
    )
    .await
    .expect("platform identity fixture should apply");
    let manager = SchemaManager::new(&db);
    for migration in NotificationsModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("notification migration should apply");
    }
    db
}

async fn insert_tenant(db: &DatabaseConnection, tenant_id: Uuid) {
    db.execute_unprepared(&format!(
        "INSERT INTO tenants (id) VALUES (X'{}')",
        tenant_id.simple()
    ))
    .await
    .expect("tenant fixture should persist");
}

async fn insert_user(db: &DatabaseConnection, tenant_id: Uuid, user_id: Uuid) {
    db.execute_unprepared(&format!(
        "INSERT INTO users (id, tenant_id) VALUES (X'{}', X'{}')",
        user_id.simple(),
        tenant_id.simple()
    ))
    .await
    .expect("user fixture should persist");
}
