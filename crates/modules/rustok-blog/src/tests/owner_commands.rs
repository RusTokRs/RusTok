//! Owner-command regressions for creation, lifecycle, scheduling, pinning and tag usage.
//!
//! Creation checks persisted acknowledgements, durable rejection, current authority
//! and atomic rollback of owner data with Outbox. Real concurrent admission is
//! verified separately by `tests/post_creation_postgres.rs`; SQLite cannot prove it.
//! Scheduling checks tenant scope, oldest-due ordering and bounded batches. Due
//! timestamps are fixture state because the public command accepts only future ones.
//! Pinning checks the published-only rule and leaves lifecycle fields and business
//! revision untouched. The SQLite harness requires no external database.

use chrono::{Duration, Utc};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
};
use uuid::Uuid;

use super::hardening::{
    admin, create_draft_post, make_post_due, outbox_event_count, post_input, post_service,
    set_post_schedule, setup_hardening_schema,
};
use crate::entities::blog_post;
use crate::services::{MAX_SCHEDULED_PUBLISH_BATCH, status_to_storage};
use crate::{BlogError, BlogPostStatus};

#[tokio::test]
async fn creation_refuses_nil_command_identity_without_writing_a_receipt() {
    let (db, events) = setup_hardening_schema().await;
    let mut input = post_input("nil-creation-command");
    input.command_id = Uuid::nil();
    let error = post_service(&db, &events)
        .create_post(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            admin(),
            input,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, BlogError::Validation(message)
        if message == "Command ID must not be nil"));
    assert_eq!(blog_post::Entity::find().count(&db).await.unwrap(), 0);
    assert_eq!(outbox_event_count(&db, "blog.post.created").await, 0);
    let receipts = db
        .query_one_raw(sea_orm::Statement::from_string(
            db.get_database_backend(),
            "SELECT COUNT(*) AS count FROM owner_operation_receipts",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "count")
        .unwrap();
    assert_eq!(receipts, 0);
}

#[tokio::test]
async fn creation_outbox_failure_rolls_back_and_retries_the_same_identity() {
    let (db, events) = setup_hardening_schema().await;
    let service = post_service(&db, &events);
    let tenant = Uuid::new_v4();
    let actor = admin();
    let input = post_input("creation-outbox-retry");
    db.execute_unprepared(
        "CREATE TRIGGER reject_creation_event BEFORE INSERT ON sys_events \
         BEGIN SELECT RAISE(ABORT, 'injected outbox failure'); END",
    )
    .await
    .unwrap();
    let error = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor.clone(),
            input.clone(),
        )
        .await
        .unwrap_err();
    assert!(!matches!(error, BlogError::CreationRejected(_)));
    assert_eq!(blog_post::Entity::find().count(&db).await.unwrap(), 0);
    assert_eq!(outbox_event_count(&db, "blog.post.created").await, 0);
    db.execute_unprepared("DROP TRIGGER reject_creation_event")
        .await
        .unwrap();
    let id = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor.clone(),
            input.clone(),
        )
        .await
        .unwrap();
    assert_eq!(
        service
            .create_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                actor,
                input
            )
            .await
            .unwrap(),
        id
    );
    assert_eq!(blog_post::Entity::find().count(&db).await.unwrap(), 1);
    assert_eq!(outbox_event_count(&db, "blog.post.created").await, 1);
}

#[tokio::test]
async fn creation_replay_returns_original_identity_without_new_rows_or_events() {
    let (db, events) = setup_hardening_schema().await;
    let tenant = Uuid::new_v4();
    let actor = admin();
    let service = post_service(&db, &events);
    let input = post_input("replayed-creation");
    let id = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor.clone(),
            input.clone(),
        )
        .await
        .unwrap();
    let event_count = outbox_event_count(&db, "blog.post.created").await;
    let create_only = rustok_core::SecurityContext::from_permissions(
        rustok_core::UserRole::Admin,
        actor.user_id,
        [rustok_api::Permission::BLOG_POSTS_CREATE],
    );
    assert_eq!(
        service
            .create_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                create_only.clone(),
                input.clone()
            )
            .await
            .unwrap(),
        id
    );
    assert_eq!(
        outbox_event_count(&db, "blog.post.created").await,
        event_count
    );
    assert_eq!(blog_post::Entity::find().count(&db).await.unwrap(), 1);
    let mut changed = input.clone();
    changed.title = "Different command payload".into();
    let error = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor.clone(),
            changed,
        )
        .await
        .unwrap_err();
    assert_eq!(crate::BlogPublicError::from(error).status, 409);
    service
        .delete_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            id,
            actor.clone(),
        )
        .await
        .unwrap();
    let after_delete = outbox_event_count(&db, "blog.post.created").await;
    assert_eq!(
        service
            .create_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                create_only,
                input.clone()
            )
            .await
            .unwrap(),
        id
    );
    assert_eq!(blog_post::Entity::find().count(&db).await.unwrap(), 0);
    assert_eq!(
        outbox_event_count(&db, "blog.post.created").await,
        after_delete
    );
    let denied = rustok_core::SecurityContext::from_permissions(
        rustok_core::UserRole::Admin,
        actor.user_id,
        Vec::<rustok_api::Permission>::new(),
    );
    assert!(matches!(
        service
            .create_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                denied,
                input
            )
            .await,
        Err(BlogError::Forbidden(_))
    ));
}

#[tokio::test]
async fn creation_rejection_is_durable_and_a_corrected_command_needs_new_identity() {
    let (db, events) = setup_hardening_schema().await;
    let tenant = Uuid::new_v4();
    let actor = admin();
    let service = post_service(&db, &events);
    let mut input = post_input("rejected-creation");
    input.title.clear();
    let first = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor.clone(),
            input.clone(),
        )
        .await
        .unwrap_err();
    assert!(matches!(&first, BlogError::CreationRejected(_)));
    let again = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor.clone(),
            input.clone(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        crate::BlogPublicError::from(first),
        crate::BlogPublicError::from(again)
    );
    assert_eq!(blog_post::Entity::find().count(&db).await.unwrap(), 0);
    assert_eq!(outbox_event_count(&db, "blog.post.created").await, 0);
    input.title = "Corrected".into();
    assert_eq!(
        crate::BlogPublicError::from(
            service
                .create_post(
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    actor.clone(),
                    input.clone()
                )
                .await
                .unwrap_err()
        )
        .status,
        409
    );
    input.command_id = Uuid::new_v4();
    service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor,
            input,
        )
        .await
        .unwrap();
    assert_eq!(blog_post::Entity::find().count(&db).await.unwrap(), 1);
}

#[tokio::test]
async fn creation_identity_is_isolated_by_tenant_and_current_author() {
    let (db, events) = setup_hardening_schema().await;
    let service = post_service(&db, &events);
    let tenant = Uuid::new_v4();
    let actor = admin();
    let input = post_input("tenant-creation");
    let first = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            actor.clone(),
            input.clone(),
        )
        .await
        .unwrap();
    let second = service
        .create_post(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            actor.clone(),
            input.clone(),
        )
        .await
        .unwrap();
    assert_ne!(first, second);
    let mut other_input = input;
    other_input.slug = Some("different-author".into());
    let other = service
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin(),
            other_input,
        )
        .await
        .unwrap();
    assert_ne!(first, other);
}

/// Reads a post row straight from the owner table, so an assertion cannot be satisfied by
/// a cached DTO.
async fn post_row(db: &DatabaseConnection, post_id: Uuid) -> blog_post::Model {
    blog_post::Entity::find_by_id(post_id)
        .one(db)
        .await
        .expect("post read should not fail")
        .expect("post should exist")
}

async fn assert_status(
    db: &DatabaseConnection,
    post_id: Uuid,
    expected: BlogPostStatus,
    message: &str,
) {
    let row = post_row(db, post_id).await;
    assert_eq!(
        row.status.as_str(),
        status_to_storage(expected),
        "{message}"
    );
}

#[tokio::test]
async fn scheduled_publish_reports_scan_failure_without_claiming_completion() {
    let (_, events) = setup_hardening_schema().await;
    // Use a connected SQLite database with no Blog schema: the query must
    // return a database error, not panic while resolving a disconnected backend.
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    let service = post_service(&db, &events);
    let report = service
        .publish_scheduled_posts(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            10,
        )
        .await
        .unwrap();
    assert!(report.published_ids.is_empty());
    assert_eq!(report.unconfirmed_attempts, 0);
    assert!(matches!(&report.interruption, Some(BlogError::Database(_))));
    assert!(report.needs_retry());
}

#[tokio::test]
async fn scheduled_publish_outbox_failure_preserves_draft_and_retries() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let service = post_service(&db, &events);
    let post_id = create_draft_post(&db, &events, tenant_id, "due-outbox-failure").await;
    make_post_due(&db, post_id, 1).await;
    db.execute_unprepared(
        "CREATE TRIGGER reject_scheduled_event BEFORE INSERT ON sys_events \
         BEGIN SELECT RAISE(ABORT, 'injected outbox failure'); END",
    )
    .await
    .unwrap();

    let report = service
        .publish_scheduled_posts(rustok_api::StorageScope::try_from(tenant_id).unwrap(), 10)
        .await
        .unwrap();
    assert!(report.published_ids.is_empty());
    assert_eq!(report.unconfirmed_attempts, 1);
    assert!(report.interruption.is_none());
    assert!(report.needs_retry());
    assert_eq!(
        post_row(&db, post_id).await.status,
        status_to_storage(BlogPostStatus::Draft)
    );
    assert!(post_row(&db, post_id).await.scheduled_at.is_some());
    assert_eq!(outbox_event_count(&db, "blog.post.published").await, 0);

    db.execute_unprepared("DROP TRIGGER reject_scheduled_event")
        .await
        .unwrap();
    let report = service
        .publish_scheduled_posts(rustok_api::StorageScope::try_from(tenant_id).unwrap(), 10)
        .await
        .unwrap();
    assert!(!report.needs_retry());
    assert_eq!(report.published_ids, vec![post_id]);
    assert_eq!(outbox_event_count(&db, "blog.post.published").await, 1);
}

#[tokio::test]
async fn scheduled_publish_claims_only_due_drafts_of_the_tenant() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let service = post_service(&db, &events);

    let due = create_draft_post(&db, &events, tenant_id, "due").await;
    make_post_due(&db, due, 1).await;
    let future = create_draft_post(&db, &events, tenant_id, "future").await;
    set_post_schedule(&db, future, Some(Utc::now() + Duration::hours(1))).await;
    let unscheduled = create_draft_post(&db, &events, tenant_id, "unscheduled").await;
    let foreign_due = create_draft_post(&db, &events, other_tenant, "foreign-due").await;
    make_post_due(&db, foreign_due, 1).await;

    let published = service
        .publish_scheduled_posts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            MAX_SCHEDULED_PUBLISH_BATCH,
        )
        .await
        .expect("the scheduled scan should run");

    assert_eq!(
        published.published_ids,
        vec![due],
        "only the tenant's due draft is published"
    );
    assert_status(
        &db,
        due,
        BlogPostStatus::Published,
        "a due draft becomes published",
    )
    .await;
    let published_row = post_row(&db, due).await;
    assert!(
        published_row.published_at.is_some(),
        "a scheduled publish stamps the first publication time"
    );
    assert_status(
        &db,
        future,
        BlogPostStatus::Draft,
        "a future schedule is left alone",
    )
    .await;
    assert_status(
        &db,
        unscheduled,
        BlogPostStatus::Draft,
        "a draft without a schedule is left alone",
    )
    .await;
    assert_status(
        &db,
        foreign_due,
        BlogPostStatus::Draft,
        "another tenant's due draft is never reached",
    )
    .await;
    assert_eq!(
        outbox_event_count(&db, "blog.post.published").await,
        1,
        "each published post is announced once"
    );

    // The due set is drained: a repeated scheduler iteration finds nothing to publish.
    let second = service
        .publish_scheduled_posts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            MAX_SCHEDULED_PUBLISH_BATCH,
        )
        .await
        .expect("the second scan should run");
    assert!(
        second.published_ids.is_empty(),
        "a drained queue must not republish"
    );
    assert_eq!(second.unconfirmed_attempts, 0);
    assert_eq!(
        outbox_event_count(&db, "blog.post.published").await,
        1,
        "a repeated iteration publishes no second event"
    );
}

#[tokio::test]
async fn scheduled_publish_drains_oldest_due_first_and_clamps_its_limit() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let service = post_service(&db, &events);

    let oldest = create_draft_post(&db, &events, tenant_id, "oldest").await;
    make_post_due(&db, oldest, 3).await;
    let middle = create_draft_post(&db, &events, tenant_id, "middle").await;
    make_post_due(&db, middle, 2).await;
    let newest = create_draft_post(&db, &events, tenant_id, "newest").await;
    make_post_due(&db, newest, 1).await;

    // A zero limit is clamped to one post, so housekeeping cannot publish a whole backlog
    // in one call.
    let first = service
        .publish_scheduled_posts(rustok_api::StorageScope::try_from(tenant_id).unwrap(), 0)
        .await
        .expect("the scheduled scan should run");
    assert_eq!(
        first.published_ids,
        vec![oldest],
        "a zero limit publishes exactly the oldest due post"
    );

    let rest = service
        .publish_scheduled_posts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            MAX_SCHEDULED_PUBLISH_BATCH,
        )
        .await
        .expect("the second scan should run");
    assert_eq!(
        rest.published_ids,
        vec![middle, newest],
        "the remaining due drafts drain oldest first"
    );
    assert_eq!(
        outbox_event_count(&db, "blog.post.published").await,
        3,
        "every published post is announced exactly once"
    );
    for post_id in [oldest, middle, newest] {
        assert_status(
            &db,
            post_id,
            BlogPostStatus::Published,
            "every due draft is published once the batch allows it",
        )
        .await;
    }
}

#[tokio::test]
async fn unpin_releases_pin_state_of_an_archived_post() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let service = post_service(&db, &events);
    let post_id = create_draft_post(&db, &events, tenant_id, "pin-release").await;

    service
        .publish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("the draft should publish");
    service
        .pin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("a published post should be pinnable");
    let pinned = post_row(&db, post_id).await;
    assert!(
        pinned.is_pinned,
        "a pin writes the flag the public ordering reads"
    );
    assert!(
        pinned.pinned_at.is_some(),
        "a pin writes the timestamp with the flag"
    );

    service
        .archive_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("the post should archive");
    let archived = post_row(&db, post_id).await;
    assert!(
        archived.is_pinned,
        "archiving keeps the pin state until it is released"
    );

    service
        .unpin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("an archived post must stay releasable from the pinned block");
    let released = post_row(&db, post_id).await;
    assert!(!released.is_pinned, "unpin clears the flag");
    assert!(
        released.pinned_at.is_none(),
        "unpin clears the timestamp together with the flag"
    );
}

#[tokio::test]
async fn pinning_a_draft_is_rejected_without_writing_pin_state() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let service = post_service(&db, &events);
    let post_id = create_draft_post(&db, &events, tenant_id, "pin-draft").await;

    let error = service
        .pin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect_err("a draft must not be pinnable");

    assert!(
        matches!(error, BlogError::Validation(_)),
        "the published-only rule is a validation failure, got {error:?}"
    );
    let row = post_row(&db, post_id).await;
    assert!(!row.is_pinned, "a rejected pin leaves the flag untouched");
    assert!(
        row.pinned_at.is_none(),
        "a rejected pin leaves the timestamp untouched"
    );
}

#[tokio::test]
async fn pin_state_is_written_only_for_the_owning_tenant() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let foreign_tenant = Uuid::new_v4();
    let service = post_service(&db, &events);
    let post_id = create_draft_post(&db, &events, tenant_id, "pin-scope").await;
    service
        .publish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("the draft should publish");

    let error = service
        .pin_post(
            rustok_api::StorageScope::try_from(foreign_tenant).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect_err("another tenant must not reach the post");

    assert!(
        matches!(error, BlogError::PostNotFound(_)),
        "a foreign tenant sees the post as absent, got {error:?}"
    );
    assert!(
        !post_row(&db, post_id).await.is_pinned,
        "a foreign tenant cannot write pin state"
    );
}

#[tokio::test]
async fn pin_writes_leave_lifecycle_columns_and_version_untouched() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let service = post_service(&db, &events);
    let post_id = create_draft_post(&db, &events, tenant_id, "pin-columns").await;
    service
        .publish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("the draft should publish");
    let published = post_row(&db, post_id).await;

    service
        .pin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("a published post should be pinnable");
    let pinned = post_row(&db, post_id).await;
    assert!(pinned.is_pinned, "the pin flag is written");
    let pinned_at = pinned.pinned_at;
    let pinned_updated_at = pinned.updated_at;
    service
        .pin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("repeating a pin must be an idempotent no-op");
    let repeated_pin = post_row(&db, post_id).await;
    assert_eq!(repeated_pin.pinned_at, pinned_at);
    assert_eq!(repeated_pin.updated_at, pinned_updated_at);
    assert_eq!(
        pinned.status, published.status,
        "pin state must not be written through the lifecycle column"
    );
    assert_eq!(
        pinned.version, published.version,
        "a pin is presentation state, not a new revision"
    );
    assert_eq!(
        pinned.published_at, published.published_at,
        "a pin must not rewrite the publication timestamp"
    );
    assert_eq!(
        pinned.archived_at, published.archived_at,
        "a pin must not rewrite the archive timestamp"
    );
    assert_eq!(
        pinned.scheduled_at, published.scheduled_at,
        "a pin must not rewrite the schedule"
    );

    service
        .unpin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("a published post should be releasable");
    let released = post_row(&db, post_id).await;
    assert!(!released.is_pinned, "unpin clears the flag");
    let released_updated_at = released.updated_at;
    service
        .unpin_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("repeating an unpin must be an idempotent no-op");
    let repeated_unpin = post_row(&db, post_id).await;
    assert_eq!(repeated_unpin.updated_at, released_updated_at);
    assert_eq!(
        released.status, published.status,
        "unpin must not be written through the lifecycle column either"
    );
    assert_eq!(
        released.version, published.version,
        "unpin is presentation state, not a new revision"
    );
}

/// Lifecycle commands are keyed by their **source** status, not by their target.
///
/// `unpublish` and `restore` both land on `Draft`; before the commands carried
/// their own source status, `unpublish` on an archived post resurrected it and
/// `restore` on a published post silently unpublished it. A command whose post
/// is already in the target state is an idempotent no-op (and emits no second
/// event), so a retried request after a lost response is safe.
#[tokio::test]
async fn lifecycle_commands_are_source_scoped_and_idempotent() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let service = post_service(&db, &events);
    let post_id = create_draft_post(&db, &events, tenant_id, "lifecycle").await;

    // Already in the target state: no-op success, no event or revision churn.
    let draft_before_noops = post_row(&db, post_id).await;
    service
        .restore_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("restore on a draft is an idempotent no-op");
    service
        .unpublish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("unpublish on a draft is an idempotent no-op");
    let draft_after_noops = post_row(&db, post_id).await;
    assert_eq!(draft_after_noops.version, draft_before_noops.version);
    assert_eq!(draft_after_noops.updated_at, draft_before_noops.updated_at);
    assert_eq!(outbox_event_count(&db, "blog.post.unpublished").await, 0);

    service
        .publish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("a draft should publish");
    let published_before_noop = post_row(&db, post_id).await;
    service
        .publish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("publishing a published post is an idempotent no-op");
    let published_after_noop = post_row(&db, post_id).await;
    assert_eq!(published_after_noop.version, published_before_noop.version);
    assert_eq!(
        published_after_noop.updated_at,
        published_before_noop.updated_at
    );
    assert_eq!(
        outbox_event_count(&db, "blog.post.published").await,
        1,
        "a repeated publish must not announce a second publication"
    );

    let error = service
        .restore_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect_err("restore must not withdraw a published post");
    assert!(matches!(error, crate::BlogError::CannotRestorePublished));
    assert_status(
        &db,
        post_id,
        BlogPostStatus::Published,
        "a refused restore leaves the post published",
    )
    .await;

    service
        .archive_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("a published post should archive");
    let archived_before_noop = post_row(&db, post_id).await;
    service
        .archive_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
            None,
        )
        .await
        .expect("archiving an archived post is an idempotent no-op");
    let archived_after_noop = post_row(&db, post_id).await;
    assert_eq!(archived_after_noop.version, archived_before_noop.version);
    assert_eq!(
        archived_after_noop.updated_at,
        archived_before_noop.updated_at
    );
    assert_eq!(outbox_event_count(&db, "blog.post.archived").await, 1);

    let error = service
        .unpublish_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect_err("unpublish must not resurrect an archived post");
    assert!(matches!(error, crate::BlogError::CannotUnpublishArchived));
    assert_status(
        &db,
        post_id,
        BlogPostStatus::Archived,
        "a refused unpublish leaves the post archived",
    )
    .await;

    service
        .restore_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("an archived post restores to draft");
    let restored_before_noop = post_row(&db, post_id).await;
    service
        .restore_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            post_id,
            admin(),
        )
        .await
        .expect("restoring a draft is an idempotent no-op");
    let restored_after_noop = post_row(&db, post_id).await;
    assert_eq!(restored_after_noop.version, restored_before_noop.version);
    assert_eq!(
        restored_after_noop.updated_at,
        restored_before_noop.updated_at
    );
    assert_status(
        &db,
        post_id,
        BlogPostStatus::Draft,
        "restore returns the post to draft",
    )
    .await;
}

/// A post created as published is a publication for every event consumer.
#[tokio::test]
async fn creating_a_published_post_announces_the_publication() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let service = post_service(&db, &events);

    let mut input = post_input("published-at-create");
    input.publish = true;
    service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            input,
        )
        .await
        .expect("a published post should be created");

    assert_eq!(
        outbox_event_count(&db, "blog.post.created").await,
        1,
        "creation is announced"
    );
    assert_eq!(
        outbox_event_count(&db, "blog.post.published").await,
        1,
        "the same transaction announces the publication"
    );
}

/// The SEO scan projects only what the SEO port consumes and does not hand a
/// row without a publication timestamp to the sitemap.
///
/// The scan is the input of `sitemap_candidates` and `list_bulk_summaries_page`,
/// so a skip here is a skip in every sitemap and bulk export of the tenant.
#[tokio::test]
async fn seo_scan_skips_a_published_row_without_a_publication_timestamp() {
    let (db, events) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let posts = post_service(&db, &events);

    let mut healthy = post_input("seo-healthy");
    healthy.publish = true;
    let healthy_id = posts
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            healthy,
        )
        .await
        .expect("a published post should be created");

    let mut damaged = post_input("seo-damaged");
    damaged.publish = true;
    let damaged_id = posts
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            damaged,
        )
        .await
        .expect("a published post should be created");

    // Simulate legacy corruption that production integrity constraints
    // prevent from being created in a migrated database.
    super::hardening::allow_legacy_invalid_post_fixture(&db).await;
    blog_post::Entity::update_many()
        .col_expr(
            blog_post::Column::PublishedAt,
            sea_orm::sea_query::Expr::value(Option::<chrono::DateTime<chrono::FixedOffset>>::None),
        )
        .filter(blog_post::Column::Id.eq(damaged_id))
        .exec(&db)
        .await
        .expect("the damaged row should be updatable");

    // Walk the scan one row per page. The damaged row must be skipped *and* the
    // cursor must move past it, otherwise a tenant is stuck on its first broken
    // row forever.
    let mut projected = Vec::new();
    let mut after = None;
    for _ in 0..4 {
        let page = posts
            .scan_published_posts(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                "en",
                Some("en"),
                after,
                1,
            )
            .await
            .expect("the scan should not fail on one damaged row");
        projected.extend(page.items.iter().map(|item| item.id));
        match page.next_after {
            Some(next) => after = Some(next),
            None => break,
        }
    }

    assert_eq!(
        projected,
        vec![healthy_id],
        "the row without a publication timestamp is not published to the sitemap, and the \
         healthy row is still reached"
    );
    let page = posts
        .scan_published_posts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "en",
            Some("en"),
            None,
            50,
        )
        .await
        .expect("the scan should not fail on one damaged row");
    let item = page.items.first().expect("the healthy post is projected");
    assert_eq!(item.slug, "seo-healthy");
    assert_eq!(item.effective_locale, "en");
    assert_eq!(
        item.available_locales,
        vec!["en".to_string()],
        "the projection carries the translated locale set the alternates need"
    );
}
