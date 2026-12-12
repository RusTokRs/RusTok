use super::*;
use crate::services::status_to_storage;
use crate::state_machine::BlogPostStatus;
use crate::tests::hardening::{
    create_draft_post, make_post_due, scheduled_publish_fixture, set_post_schedule,
    setup_hardening_schema,
};

fn adapter(
    db: &DatabaseConnection,
    events: &TransactionalEventBus,
) -> BlogScheduledPublishWorkAdapter {
    BlogScheduledPublishWorkAdapter::new(db.clone(), events.clone(), scheduled_publish_fixture())
}

/// The stored status of a post row, read from the owner table.
async fn post_status(db: &DatabaseConnection, post_id: Uuid) -> String {
    blog_post::Entity::find_by_id(post_id)
        .one(db)
        .await
        .expect("post read should not fail")
        .expect("post should exist")
        .status
}

/// Discovery scans due drafts without reserving them, so the worker must hand the host the
/// tenant whose schedule is oldest and never a tenant without due work.
#[tokio::test]
async fn claim_selects_the_tenant_of_the_earliest_due_draft_and_drains_it() {
    let (db, events) = setup_hardening_schema().await;
    let earlier_tenant = Uuid::new_v4();
    let later_tenant = Uuid::new_v4();

    let later = create_draft_post(&db, &events, later_tenant, "due-later").await;
    make_post_due(&db, later, 1).await;
    let earlier = create_draft_post(&db, &events, earlier_tenant, "due-earlier").await;
    make_post_due(&db, earlier, 3).await;

    let adapter = adapter(&db, &events);
    let first = adapter
        .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
        .await
        .expect("claim should not fail")
        .expect("a due draft must be claimable");
    assert_eq!(
        first.tenant_id, earlier_tenant,
        "the tenant with the earliest due schedule is claimed first"
    );
    assert!(
        matches!(
            adapter
                .execute(first)
                .await
                .expect("the scheduled publish should run"),
            ModuleWorkOutcome::Completed
        ),
        "the worker reports a completed item"
    );
    assert_eq!(
        post_status(&db, earlier).await,
        status_to_storage(BlogPostStatus::Published),
        "the claimed tenant's due draft is published"
    );
    assert_eq!(
        post_status(&db, later).await,
        status_to_storage(BlogPostStatus::Draft),
        "another tenant's due draft is untouched"
    );

    let second = adapter
        .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
        .await
        .expect("claim should not fail")
        .expect("the remaining due tenant must be claimable");
    assert_eq!(
        second.tenant_id, later_tenant,
        "the drained tenant is not claimed again"
    );
    adapter
        .execute(second)
        .await
        .expect("the second scheduled publish should run");
    assert_eq!(
        post_status(&db, later).await,
        status_to_storage(BlogPostStatus::Published),
        "the second tenant's due draft is published by its own claim"
    );

    assert!(
        adapter
            .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
            .await
            .expect("claim should not fail")
            .is_none(),
        "a drained queue claims nothing"
    );
}

/// Tenant work remains claimable even when an older tenant never makes
/// progress. Claims are hints, so the first item is deliberately not
/// executed before asking for the second one.
#[tokio::test]
async fn scheduled_claim_rotates_tenants_when_the_oldest_stays_due() {
    let (db, events) = setup_hardening_schema().await;
    let oldest_tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let oldest = create_draft_post(&db, &events, oldest_tenant, "oldest-stuck").await;
    let other = create_draft_post(&db, &events, other_tenant, "other-still-due").await;
    make_post_due(&db, oldest, 3).await;
    make_post_due(&db, other, 1).await;

    let adapter = adapter(&db, &events);
    let first = adapter
        .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
        .await
        .expect("claim must succeed")
        .expect("oldest tenant has work");
    assert_eq!(first.tenant_id, oldest_tenant);

    // A different process must continue the durable rotation.
    let restarted = BlogScheduledPublishWorkAdapter::new(
        db.clone(),
        events.clone(),
        scheduled_publish_fixture(),
    );
    let second = restarted
        .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
        .await
        .expect("second claim must succeed")
        .expect("second tenant must not be starved");
    assert_eq!(second.tenant_id, other_tenant);

    let third = adapter
        .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
        .await
        .expect("third claim must succeed")
        .expect("cycle must wrap back to remaining due work");
    assert_eq!(third.tenant_id, oldest_tenant);
}

/// The oldest due draft can be permanently invalid. The command must walk
/// beyond the first bounded pass rather than retrying that row forever.
#[tokio::test]
async fn failed_due_draft_does_not_starve_a_later_healthy_draft() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let invalid = create_draft_post(&db, &events, tenant_id, "poison-due").await;
    let healthy = create_draft_post(&db, &events, tenant_id, "healthy-due").await;
    make_post_due(&db, invalid, 3).await;
    make_post_due(&db, healthy, 1).await;

    // A legacy/corrupt exhausted revision cannot be published: the owner
    // transition uses checked arithmetic, and must not wrap the version.
    blog_post::Entity::update_many()
        .col_expr(blog_post::Column::Version, Expr::value(i32::MAX))
        .filter(blog_post::Column::Id.eq(invalid))
        .exec(&db)
        .await
        .expect("invalid post revision fixture should be stored");

    let service = PostService::new(db.clone(), events.clone())
        .with_scheduled_publish_admission(scheduled_publish_fixture());
    let (first, cursor) = service
        .publish_scheduled_posts_after(tenant_id, 1, None)
        .await
        .expect("a failed row must not abort the batch");
    assert!(first.published_ids.is_empty());
    assert_eq!(first.unconfirmed_attempts, 1);
    assert!(first.interruption.is_none());
    assert!(first.needs_retry());
    assert!(cursor.is_some());
    assert_eq!(
        post_status(&db, healthy).await,
        status_to_storage(BlogPostStatus::Draft)
    );

    let (published, cursor) = service
        .publish_scheduled_posts_after(tenant_id, 1, cursor)
        .await
        .expect("later healthy draft must be attempted on the next pass");
    assert_eq!(published.published_ids, vec![healthy]);
    assert_eq!(published.unconfirmed_attempts, 0);
    assert!(!published.needs_retry());
    let (exhausted, cursor) = service
        .publish_scheduled_posts_after(tenant_id, 1, cursor)
        .await
        .unwrap();
    assert!(exhausted.published_ids.is_empty());
    assert!(cursor.is_none());
    let (retry, _) = service
        .publish_scheduled_posts_after(tenant_id, 1, cursor)
        .await
        .unwrap();
    assert_eq!(retry.unconfirmed_attempts, 1);
    assert_eq!(
        post_status(&db, healthy).await,
        status_to_storage(BlogPostStatus::Published)
    );
    assert_eq!(
        post_status(&db, invalid).await,
        status_to_storage(BlogPostStatus::Draft),
        "the poisoned post stays due for explicit repair/retry"
    );
}

/// The runtime adapter, not only the owner page command, must retain a
/// continuation when every candidate in the first batch fails.
#[tokio::test]
async fn scheduled_worker_bounds_failed_attempts_and_resumes() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let healthy = create_draft_post(&db, &events, tenant_id, "after-poisoned-page").await;
    make_post_due(&db, healthy, 1).await;

    for index in 0..MAX_SCHEDULED_PUBLISH_BATCH {
        let invalid =
            create_draft_post(&db, &events, tenant_id, &format!("invalid-page-{index}")).await;
        make_post_due(&db, invalid, 3).await;
        blog_post::Entity::update_many()
            .col_expr(blog_post::Column::Version, Expr::value(i32::MAX))
            .filter(blog_post::Column::Id.eq(invalid))
            .exec(&db)
            .await
            .unwrap();
    }

    let adapter = adapter(&db, &events);
    let item = adapter
        .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
        .await
        .unwrap()
        .unwrap();
    let outcome = adapter.execute(item).await.unwrap();
    assert!(matches!(outcome, ModuleWorkOutcome::Retryable { .. }));
    assert_eq!(
        post_status(&db, healthy).await,
        status_to_storage(BlogPostStatus::Draft)
    );

    // Rebuild the adapter: a poisoned full page must not hide healthy work after restart.
    let restarted = BlogScheduledPublishWorkAdapter::new(
        db.clone(),
        events.clone(),
        scheduled_publish_fixture(),
    );
    let item = restarted
        .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        restarted.execute(item).await.unwrap(),
        ModuleWorkOutcome::Completed
    ));
    assert_eq!(
        post_status(&db, healthy).await,
        status_to_storage(BlogPostStatus::Published)
    );
}

/// A poisoned draft must not appear as a completed scheduler pass.
#[tokio::test]
async fn scheduled_worker_reports_unconfirmed_attempts_as_retryable() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let invalid = create_draft_post(&db, &events, tenant_id, "invalid-worker").await;
    let healthy = create_draft_post(&db, &events, tenant_id, "healthy-worker").await;
    make_post_due(&db, invalid, 3).await;
    make_post_due(&db, healthy, 1).await;
    blog_post::Entity::update_many()
        .col_expr(blog_post::Column::Version, Expr::value(i32::MAX))
        .filter(blog_post::Column::Id.eq(invalid))
        .exec(&db)
        .await
        .unwrap();

    let adapter = adapter(&db, &events);
    let item = adapter
        .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
        .await
        .unwrap()
        .unwrap();
    let outcome = adapter.execute(item).await.unwrap();
    assert!(matches!(outcome, ModuleWorkOutcome::Retryable { .. }));
    assert_eq!(
        post_status(&db, healthy).await,
        status_to_storage(BlogPostStatus::Published)
    );
    assert_eq!(
        post_status(&db, invalid).await,
        status_to_storage(BlogPostStatus::Draft)
    );

    let item = adapter
        .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        adapter.execute(item).await.unwrap(),
        ModuleWorkOutcome::Retryable { .. }
    ));
}

#[test]
fn work_envelope_rejects_nil_tenant() {
    let item = tenant_scoped_work_item(BLOG_SCHEDULED_PUBLISH_WORKER, Uuid::nil());
    assert!(work_item_tenant(&item, BLOG_SCHEDULED_PUBLISH_WORKER).is_err());
}

/// A schedule in the future is not due work, and another Blog worker's slug is not this
/// adapter's source.
#[tokio::test]
async fn claim_ignores_future_schedules_and_foreign_worker_slugs() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let post_id = create_draft_post(&db, &events, tenant_id, "future-only").await;
    set_post_schedule(
        &db,
        post_id,
        Some(chrono::Utc::now() + chrono::Duration::hours(2)),
    )
    .await;

    let adapter = adapter(&db, &events);
    assert!(
        adapter
            .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
            .await
            .expect("claim should not fail")
            .is_none(),
        "a schedule in the future is not due work"
    );
    assert!(
        adapter
            .claim(BLOG_ROUTE_RECONCILIATION_WORKER)
            .await
            .expect("claim should not fail")
            .is_none(),
        "another Blog worker's slug is not this worker's work"
    );

    make_post_due(&db, post_id, 1).await;
    let item = adapter
        .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
        .await
        .expect("claim should not fail")
        .expect("a due draft becomes claimable once its schedule passes");
    assert_eq!(item.tenant_id, tenant_id);
}

struct DenyScheduledPublishFixture;

#[async_trait]
impl crate::services::ScheduledPublishAdmission for DenyScheduledPublishFixture {
    async fn admit(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _tenant_id: Uuid,
    ) -> crate::BlogResult<()> {
        Err(crate::BlogError::Forbidden("Blog disabled".into()))
    }
}

#[tokio::test]
async fn denied_or_missing_admission_leaves_due_post_and_cursor_unchanged() {
    let (db, events) = setup_hardening_schema().await;
    let tenant = Uuid::new_v4();
    let post = create_draft_post(&db, &events, tenant, "denied-schedule").await;
    make_post_due(&db, post, 1).await;

    for service in [
        PostService::new(db.clone(), events.clone()),
        PostService::new(db.clone(), events.clone()).with_scheduled_publish_admission(
            SharedScheduledPublishAdmission(Arc::new(DenyScheduledPublishFixture)),
        ),
    ] {
        let (report, cursor) = service
            .publish_scheduled_posts_after(tenant, 1, None)
            .await
            .unwrap();
        assert!(report.interruption.is_some());
        assert!(report.published_ids.is_empty());
        assert_eq!(report.unconfirmed_attempts, 0);
        assert!(cursor.is_none());
        assert_eq!(
            post_status(&db, post).await,
            status_to_storage(BlogPostStatus::Draft)
        );
    }

    let allowed = adapter(&db, &events);
    let item = allowed
        .claim(BLOG_SCHEDULED_PUBLISH_WORKER)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        allowed.execute(item).await.unwrap(),
        ModuleWorkOutcome::Completed
    ));
    assert_eq!(
        post_status(&db, post).await,
        status_to_storage(BlogPostStatus::Published)
    );
}

#[tokio::test]
async fn cursor_cas_rejects_stale_updates_and_reset_aba() {
    let (db, _) = setup_hardening_schema().await;
    let left = PublishCursorStore::new(db.clone());
    let right = PublishCursorStore::new(db);
    let tenant = Uuid::new_v4();
    let initial = left.load(tenant).await.unwrap();
    let stale = right.load(tenant).await.unwrap();
    let position = (chrono::Utc::now().fixed_offset(), Uuid::new_v4());
    assert!(left.finish(&initial, Some(position)).await.unwrap());
    assert!(!right.finish(&stale, None).await.unwrap());
    let current = right.load(tenant).await.unwrap();
    assert_eq!(current.position_at.zip(current.position_id), Some(position));
    assert!(right.finish(&current, None).await.unwrap());
    let recreated = left.load(tenant).await.unwrap();
    assert_ne!(initial.token, recreated.token);
    assert!(!left.finish(&initial, Some(position)).await.unwrap());
    assert!(left.finish(&recreated, None).await.unwrap());
}

#[tokio::test]
async fn idle_cursor_pruning_preserves_global_and_busy_tenant() {
    use crate::entities::blog_scheduled_publish_cursor as cursor;

    let (db, events) = setup_hardening_schema().await;
    let store = PublishCursorStore::new(db.clone());
    let idle = Uuid::new_v4();
    let busy = Uuid::new_v4();
    let post = create_draft_post(&db, &events, busy, "busy-cursor").await;
    make_post_due(&db, post, 1).await;
    let global = store.load(Uuid::nil()).await.unwrap();
    let stale = store.load(idle).await.unwrap();
    let active = store.load(busy).await.unwrap();
    store
        .prune_idle(chrono::Utc::now().fixed_offset())
        .await
        .unwrap();
    assert!(
        cursor::Entity::find_by_id(idle)
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(store.load(Uuid::nil()).await.unwrap().token, global.token);
    assert_eq!(store.load(busy).await.unwrap().token, active.token);
    assert!(
        !store
            .finish(&stale, Some((chrono::Utc::now().fixed_offset(), post)))
            .await
            .unwrap()
    );
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn postgres_cursor_cas_between_worker_connections() {
    use rustok_test_utils::db::{
        connect_postgres, create_postgres_database, drop_postgres_database_if_exists,
        postgres_database_url, unique_postgres_database_name,
    };
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    let url = std::env::var("RUSTOK_BLOG_TEST_DATABASE_URL").unwrap();
    let control = connect_postgres(&url).await.unwrap();
    let name = unique_postgres_database_name("blog_cursor_cas");
    create_postgres_database(&control, &name).await.unwrap();
    let isolated = postgres_database_url(&url, &name);
    let result = tokio::spawn(async move {
        let db = connect_postgres(&isolated).await.unwrap();
        crate::migrations::m20261211_000001_create_blog_scheduled_publish_cursors::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let left = PublishCursorStore::new(db);
        let right = PublishCursorStore::new(connect_postgres(&isolated).await.unwrap());

        let tenant = Uuid::new_v4();
        let (a, b) = tokio::join!(left.load(tenant), right.load(tenant));
        let a = a.unwrap();
        let b = b.unwrap();
        assert_eq!(a.token, b.token);
        let position_a = (chrono::Utc::now().fixed_offset(), Uuid::new_v4());
        let position_b = (position_a.0, Uuid::new_v4());
        let (won_a, won_b) = tokio::join!(
            left.finish(&a, Some(position_a)),
            right.finish(&b, Some(position_b)),
        );
        let won_a = won_a.unwrap();
        let won_b = won_b.unwrap();
        assert_ne!(won_a, won_b);
        let persisted = right.load(tenant).await.unwrap();
        // PostgreSQL timestamps have microsecond precision; compare identity.
        assert_eq!(
            persisted.position_id,
            Some(if won_a { position_a.1 } else { position_b.1 })
        );
        assert!(!left.finish(&a, None).await.unwrap());
        assert!(right.finish(&persisted, None).await.unwrap());
        let recreated = left.load(tenant).await.unwrap();
        assert!(!right.finish(&persisted, Some(position_b)).await.unwrap());
        assert!(left.finish(&recreated, None).await.unwrap());

        let global_a = left.load(Uuid::nil()).await.unwrap();
        let global_b = right.load(Uuid::nil()).await.unwrap();
        let (won_a, won_b) = tokio::join!(
            left.advance(&global_a, None, Some(tenant)),
            right.advance(&global_b, None, Some(Uuid::new_v4())),
        );
        assert_ne!(won_a.unwrap(), won_b.unwrap());
    })
    .await;
    drop_postgres_database_if_exists(&control, &name)
        .await
        .unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error.into_panic());
    }
}
