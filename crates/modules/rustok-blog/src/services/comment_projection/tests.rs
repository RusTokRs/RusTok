use super::*;
use async_trait::async_trait;
use rustok_api::PortError;
use rustok_comments::{
    CommentsThreadRequest, CommentsThreadResponse, CommentsThreadTransport,
    remote_comments_thread_port,
};
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::Notify;

struct TestCommentsTransport {
    counts: Mutex<HashMap<(Uuid, Uuid), u64>>,
}
impl TestCommentsTransport {
    fn set_count(&self, tenant_id: Uuid, post_id: Uuid, count: u64) {
        self.counts
            .lock()
            .expect("comments test state")
            .insert((tenant_id, post_id), count);
    }
}
#[async_trait]
impl CommentsThreadTransport for TestCommentsTransport {
    async fn execute(
        &self,
        request: CommentsThreadRequest,
    ) -> Result<CommentsThreadResponse, PortError> {
        let (tenant_id, post_id) = match request {
            CommentsThreadRequest::ListPublicCommentsForTarget {
                context, target_id, ..
            } => (
                Uuid::parse_str(&context.tenant_id).unwrap_or_else(|_| Uuid::nil()),
                target_id,
            ),
            _ => {
                return Ok(CommentsThreadResponse::CommentsPage {
                    items: Vec::new(),
                    total: 0,
                });
            }
        };
        let total = self
            .counts
            .lock()
            .expect("comments test state")
            .get(&(tenant_id, post_id))
            .copied()
            .unwrap_or(0);
        Ok(CommentsThreadResponse::CommentsPage {
            items: Vec::new(),
            total,
        })
    }
}
fn test_comments_port() -> (Arc<dyn CommentsThreadPort>, Arc<TestCommentsTransport>) {
    let transport = Arc::new(TestCommentsTransport {
        counts: Mutex::new(HashMap::new()),
    });
    (remote_comments_thread_port(transport.clone()), transport)
}

struct NeverCompletingTransport;

#[async_trait]
impl CommentsThreadTransport for NeverCompletingTransport {
    async fn execute(
        &self,
        _request: CommentsThreadRequest,
    ) -> Result<CommentsThreadResponse, PortError> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn authoritative_comment_count_enforces_the_caller_side_deadline() {
    let comments_port = remote_comments_thread_port(Arc::new(NeverCompletingTransport));
    let tenant_id = id(1);
    let post_id = id(2);
    let timeout = Duration::from_millis(1);
    let context = comments_public_read_port_context(
        rustok_api::StorageScope::try_from(tenant_id).unwrap(),
        PLATFORM_FALLBACK_LOCALE,
        post_id,
        timeout,
    );

    let error = read_authoritative_comment_count(comments_port.as_ref(), context, post_id, timeout)
        .await
        .expect_err("a stalled Comments provider must be cancelled at the caller deadline");

    assert!(matches!(error, Error::External(message) if message.contains("timed out")));
}

struct DelayedFirstReadTransport {
    calls: AtomicUsize,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

#[async_trait]
impl CommentsThreadTransport for DelayedFirstReadTransport {
    async fn execute(
        &self,
        request: CommentsThreadRequest,
    ) -> Result<CommentsThreadResponse, PortError> {
        if !matches!(
            request,
            CommentsThreadRequest::ListPublicCommentsForTarget { .. }
        ) {
            panic!("unexpected Comments projection port request");
        }
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        let total = if call == 0 {
            self.entered.notify_one();
            self.release.notified().await;
            1
        } else {
            2
        };
        Ok(CommentsThreadResponse::CommentsPage {
            items: Vec::new(),
            total,
        })
    }
}

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

#[test]
fn classifies_blog_comment_lifecycle_events_as_identity_only_invalidations() {
    let events = [
        DomainEvent::CommentCreated {
            comment_id: id(1),
            target_type: BLOG_POST_TARGET_TYPE.into(),
            target_id: id(2),
            author_id: id(3),
        },
        DomainEvent::CommentUpdated {
            comment_id: id(4),
            target_type: BLOG_POST_TARGET_TYPE.into(),
            target_id: id(5),
            author_id: id(6),
        },
        DomainEvent::CommentStatusChanged {
            comment_id: id(7),
            target_type: BLOG_POST_TARGET_TYPE.into(),
            target_id: id(8),
            author_id: id(9),
            old_status: "approved".into(),
            new_status: "spam".into(),
        },
        DomainEvent::CommentDeleted {
            comment_id: id(10),
            target_type: BLOG_POST_TARGET_TYPE.into(),
            target_id: id(11),
            author_id: id(12),
        },
    ];
    for (index, expected) in [
        (
            0,
            CommentProjectionChange {
                comment_id: id(1),
                post_id: id(2),
            },
        ),
        (
            1,
            CommentProjectionChange {
                comment_id: id(4),
                post_id: id(5),
            },
        ),
        (
            2,
            CommentProjectionChange {
                comment_id: id(7),
                post_id: id(8),
            },
        ),
        (
            3,
            CommentProjectionChange {
                comment_id: id(10),
                post_id: id(11),
            },
        ),
    ] {
        assert_eq!(comment_projection_change(&events[index]), Some(expected));
    }
}

#[test]
fn ignores_non_blog_targets_and_unrelated_events() {
    let other_target = DomainEvent::CommentCreated {
        comment_id: id(7),
        target_type: "forum_topic".into(),
        target_id: id(8),
        author_id: id(9),
    };
    let unrelated = DomainEvent::BlogPostUpdated {
        post_id: id(10),
        locale: "en".into(),
    };
    assert_eq!(comment_projection_change(&other_target), None);
    assert_eq!(comment_projection_change(&unrelated), None);
}

#[test]
fn authoritative_count_rejects_values_outside_blog_storage_range() {
    assert_eq!(authoritative_comment_count(0).expect("zero"), 0);
    assert_eq!(
        authoritative_comment_count(i32::MAX as u64).expect("maximum"),
        i32::MAX
    );
    assert!(authoritative_comment_count(i32::MAX as u64 + 1).is_err());
}

#[tokio::test]
async fn out_of_order_events_converge_to_authoritative_owner_state() {
    use crate::tests::hardening::{create_draft_post, outbox_event_count, setup_hardening_schema};
    let (db, bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let post_id = create_draft_post(&db, &bus, tenant_id, "projection-out-of-order").await;
    let actor_id = Uuid::new_v4();
    let comment_id = Uuid::new_v4();
    let before = outbox_event_count(&db, "index.reindex_requested").await;
    let post_before = blog_post::Entity::find_by_id(post_id)
        .one(&db)
        .await
        .expect("post read")
        .expect("post");
    let (comments_port, comments_state) = test_comments_port();
    comments_state.set_count(tenant_id, post_id, 1);
    let handler = BlogCommentProjectionHandler::new(db.clone(), bus, Some(comments_port));
    let mut body_update = EventEnvelope::new(
        tenant_id,
        Some(actor_id),
        DomainEvent::CommentUpdated {
            comment_id,
            target_type: BLOG_POST_TARGET_TYPE.into(),
            target_id: post_id,
            author_id: actor_id,
        },
    );
    body_update.id = id(200);
    let mut stale_spam = EventEnvelope::new(
        tenant_id,
        Some(actor_id),
        DomainEvent::CommentStatusChanged {
            comment_id,
            target_type: BLOG_POST_TARGET_TYPE.into(),
            target_id: post_id,
            author_id: actor_id,
            old_status: "approved".into(),
            new_status: "spam".into(),
        },
    );
    stale_spam.id = id(100);
    handler
        .handle(&body_update)
        .await
        .expect("body invalidation");
    handler
        .handle(&stale_spam)
        .await
        .expect("stale moderation invalidation");
    let post = blog_post::Entity::find_by_id(post_id)
        .one(&db)
        .await
        .expect("post read")
        .expect("post");
    assert_eq!(post.comment_count, 1);
    assert_eq!(post.version, post_before.version);
    let deliveries = blog_comment_projection_delivery::Entity::find()
        .filter(
            rustok_api::StorageScope::try_from(tenant_id)
                .unwrap()
                .predicate::<blog_comment_projection_delivery::Entity>(),
        )
        .filter(blog_comment_projection_delivery::Column::PostId.eq(post_id))
        .all(&db)
        .await
        .expect("delivery read");
    assert_eq!(deliveries.len(), 2);
    assert_eq!(
        deliveries.iter().map(|d| d.projection_revision).max(),
        Some(2)
    );
    assert_eq!(
        outbox_event_count(&db, "index.reindex_requested").await,
        before + 1
    );
}

#[tokio::test]
async fn stale_owner_read_retries_after_a_newer_projection_commits() {
    use crate::tests::hardening::{create_draft_post, outbox_event_count, setup_hardening_schema};

    let (db, bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let post_id = create_draft_post(&db, &bus, tenant_id, "projection-stale-read").await;
    let actor_id = Uuid::new_v4();
    let delayed = Arc::new(DelayedFirstReadTransport {
        calls: AtomicUsize::new(0),
        entered: Arc::new(Notify::new()),
        release: Arc::new(Notify::new()),
    });
    let stale_port = remote_comments_thread_port(delayed.clone());
    let (current_port, current_state) = test_comments_port();
    current_state.set_count(tenant_id, post_id, 2);

    let mut stale_event = EventEnvelope::new(
        tenant_id,
        Some(actor_id),
        DomainEvent::CommentUpdated {
            comment_id: Uuid::new_v4(),
            target_type: BLOG_POST_TARGET_TYPE.into(),
            target_id: post_id,
            author_id: actor_id,
        },
    );
    stale_event.id = id(200);
    let mut current_event = EventEnvelope::new(
        tenant_id,
        Some(actor_id),
        DomainEvent::CommentStatusChanged {
            comment_id: Uuid::new_v4(),
            target_type: BLOG_POST_TARGET_TYPE.into(),
            target_id: post_id,
            author_id: actor_id,
            old_status: "pending".into(),
            new_status: "approved".into(),
        },
    );
    current_event.id = id(100);

    let stale_handler = Arc::new(BlogCommentProjectionHandler::new(
        db.clone(),
        bus.clone(),
        Some(stale_port),
    ));
    let stale_task = {
        let handler = stale_handler.clone();
        tokio::spawn(async move { handler.handle(&stale_event).await })
    };

    // The first worker has captured projection revision 0 and is paused
    // inside its owner read. Let a second worker commit the newer count.
    delayed.entered.notified().await;
    let current_handler = BlogCommentProjectionHandler::new(db.clone(), bus, Some(current_port));
    current_handler
        .handle(&current_event)
        .await
        .expect("newer projection");
    delayed.release.notify_one();
    stale_task
        .await
        .expect("stale worker task")
        .expect("stale worker retries");

    let post = blog_post::Entity::find_by_id(post_id)
        .one(&db)
        .await
        .expect("post read")
        .expect("post");
    assert_eq!(post.comment_count, 2);
    assert_eq!(delayed.calls.load(Ordering::SeqCst), 2);
    let deliveries = blog_comment_projection_delivery::Entity::find()
        .filter(
            rustok_api::StorageScope::try_from(tenant_id)
                .unwrap()
                .predicate::<blog_comment_projection_delivery::Entity>(),
        )
        .filter(blog_comment_projection_delivery::Column::PostId.eq(post_id))
        .all(&db)
        .await
        .expect("delivery read");
    assert_eq!(deliveries.len(), 2);
    assert_eq!(
        deliveries.iter().map(|d| d.projection_revision).max(),
        Some(2)
    );
    assert_eq!(outbox_event_count(&db, "index.reindex_requested").await, 1);
}

#[tokio::test]
async fn retained_event_identity_cannot_be_reused_for_another_post() {
    use crate::tests::hardening::{create_draft_post, outbox_event_count, setup_hardening_schema};
    let (db, bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let first = create_draft_post(&db, &bus, tenant_id, "projection-first").await;
    let second = create_draft_post(&db, &bus, other_tenant, "projection-second").await;
    let comment_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let approval = |post_id| DomainEvent::CommentStatusChanged {
        comment_id,
        target_type: BLOG_POST_TARGET_TYPE.into(),
        target_id: post_id,
        author_id: actor_id,
        old_status: "pending".into(),
        new_status: "approved".into(),
    };
    let original = EventEnvelope::new(tenant_id, Some(actor_id), approval(first));
    let before = outbox_event_count(&db, "index.reindex_requested").await;
    let (comments_port, comments_state) = test_comments_port();
    comments_state.set_count(tenant_id, first, 1);
    comments_state.set_count(other_tenant, second, 0);
    let handler = BlogCommentProjectionHandler::new(db.clone(), bus, Some(comments_port));
    handler.handle(&original).await.expect("first delivery");
    handler.handle(&original).await.expect("exact replay");
    let mut collision = original.clone();
    collision.tenant_id = other_tenant;
    collision.event = approval(second);
    assert!(handler.handle(&collision).await.is_err());
    let first_post = blog_post::Entity::find_by_id(first)
        .one(&db)
        .await
        .expect("post read")
        .expect("first post");
    let second_post = blog_post::Entity::find_by_id(second)
        .one(&db)
        .await
        .expect("post read")
        .expect("second post");
    assert_eq!(first_post.comment_count, 1);
    assert_eq!(second_post.comment_count, 0);
    let receipt = blog_comment_projection_delivery::Entity::find_by_id(original.id)
        .filter(
            rustok_api::StorageScope::try_from(tenant_id)
                .unwrap()
                .predicate::<blog_comment_projection_delivery::Entity>(),
        )
        .one(&db)
        .await
        .expect("receipt read")
        .expect("original receipt");

    assert_eq!(receipt.post_id, first);
    assert_eq!(receipt.projection_revision, 1);
    assert_eq!(
        outbox_event_count(&db, "index.reindex_requested").await,
        before + 1
    );
}

#[tokio::test]
async fn invalid_owner_count_rolls_back_without_acknowledging_delivery() {
    use crate::tests::hardening::{create_draft_post, outbox_event_count, setup_hardening_schema};
    let (db, bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let post_id = create_draft_post(&db, &bus, tenant_id, "projection-overflow").await;
    let actor_id = Uuid::new_v4();
    let event = EventEnvelope::new(
        tenant_id,
        Some(actor_id),
        DomainEvent::CommentStatusChanged {
            comment_id: Uuid::new_v4(),
            target_type: BLOG_POST_TARGET_TYPE.into(),
            target_id: post_id,
            author_id: actor_id,
            old_status: "pending".into(),
            new_status: "approved".into(),
        },
    );
    let before = outbox_event_count(&db, "index.reindex_requested").await;
    let (comments_port, comments_state) = test_comments_port();
    comments_state.set_count(tenant_id, post_id, i32::MAX as u64 + 1);
    let handler = BlogCommentProjectionHandler::new(db.clone(), bus, Some(comments_port));
    assert!(handler.handle(&event).await.is_err());
    assert!(
        blog_comment_projection_delivery::Entity::find_by_id(event.id)
            .one(&db)
            .await
            .expect("receipt lookup")
            .is_none()
    );
    let post = blog_post::Entity::find_by_id(post_id)
        .one(&db)
        .await
        .expect("post read")
        .expect("post");
    assert_eq!(post.comment_count, 0);
    assert_eq!(
        outbox_event_count(&db, "index.reindex_requested").await,
        before
    );
}

#[tokio::test]
async fn comment_count_reconciliation_is_bounded_tenant_scoped_and_idempotent() {
    use crate::tests::hardening::{create_draft_post, outbox_event_count, setup_hardening_schema};

    let (db, bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let first_created = create_draft_post(&db, &bus, tenant_id, "reconcile-first").await;
    let second_created = create_draft_post(&db, &bus, tenant_id, "reconcile-second").await;
    let foreign = create_draft_post(&db, &bus, other_tenant, "reconcile-foreign").await;
    let (first, second) = if first_created < second_created {
        (first_created, second_created)
    } else {
        (second_created, first_created)
    };

    for (post_id, owner_tenant, stale_count) in [
        (first, tenant_id, 11),
        (second, tenant_id, 12),
        (foreign, other_tenant, 13),
    ] {
        blog_post::Entity::update_many()
            .col_expr(blog_post::Column::CommentCount, Expr::value(stale_count))
            .filter(
                rustok_api::StorageScope::try_from(owner_tenant)
                    .unwrap()
                    .predicate::<blog_post::Entity>(),
            )
            .filter(blog_post::Column::Id.eq(post_id))
            .exec(&db)
            .await
            .expect("stale count fixture should be stored");
    }

    let before_first = blog_post::Entity::find_by_id(first)
        .one(&db)
        .await
        .expect("post read")
        .expect("post exists");
    let (comments_port, comments_state) = test_comments_port();
    comments_state.set_count(tenant_id, first, 2);
    comments_state.set_count(tenant_id, second, 3);
    comments_state.set_count(other_tenant, foreign, 99);
    let before_reindex = outbox_event_count(&db, "index.reindex_requested").await;
    let handler = BlogCommentProjectionHandler::new(db.clone(), bus, Some(comments_port));

    let dry_run = handler
        .reconcile_comment_counts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            None,
            1,
            true,
        )
        .await
        .expect("dry run should read authoritative count");
    assert_eq!(dry_run.scanned, 1);
    assert_eq!(dry_run.would_change, 1);
    assert_eq!(dry_run.updated, 0);
    assert_eq!(
        dry_run.changes,
        vec![BlogCommentCountReconciliationChange {
            post_id: first,
            previous_count: 11,
            authoritative_count: 2,
        }]
    );
    assert_eq!(dry_run.next_after_post_id, Some(first));
    assert_eq!(
        blog_post::Entity::find_by_id(first)
            .one(&db)
            .await
            .expect("post read")
            .expect("post exists")
            .comment_count,
        11,
        "dry run must not write"
    );
    assert_eq!(
        outbox_event_count(&db, "index.reindex_requested").await,
        before_reindex
    );

    let first_page = handler
        .reconcile_comment_counts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            None,
            1,
            false,
        )
        .await
        .expect("first reconciliation page should commit");
    assert_eq!(first_page.updated, 1);
    assert_eq!(
        first_page.changes,
        vec![BlogCommentCountReconciliationChange {
            post_id: first,
            previous_count: 11,
            authoritative_count: 2,
        }]
    );
    assert_eq!(first_page.next_after_post_id, Some(first));
    let after_first = blog_post::Entity::find_by_id(first)
        .one(&db)
        .await
        .expect("post read")
        .expect("post exists");
    assert_eq!(after_first.comment_count, 2);
    assert_eq!(after_first.version, before_first.version);
    assert_eq!(after_first.updated_at, before_first.updated_at);

    let second_page = handler
        .reconcile_comment_counts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            Some(first),
            1,
            false,
        )
        .await
        .expect("second reconciliation page should commit");
    assert_eq!(second_page.updated, 1);
    assert_eq!(
        second_page.changes,
        vec![BlogCommentCountReconciliationChange {
            post_id: second,
            previous_count: 12,
            authoritative_count: 3,
        }]
    );
    assert_eq!(second_page.next_after_post_id, Some(second));
    assert_eq!(
        blog_post::Entity::find_by_id(second)
            .one(&db)
            .await
            .expect("post read")
            .expect("post exists")
            .comment_count,
        3
    );
    assert_eq!(
        blog_post::Entity::find_by_id(foreign)
            .one(&db)
            .await
            .expect("foreign post read")
            .expect("foreign post exists")
            .comment_count,
        13,
        "a reconciliation page never crosses tenant scope"
    );

    let replay = handler
        .reconcile_comment_counts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            None,
            100,
            false,
        )
        .await
        .expect("a repeated reconciliation is safe");
    assert_eq!(replay.scanned, 2);
    assert_eq!(replay.would_change, 0);
    assert_eq!(replay.updated, 0);
    assert!(replay.changes.is_empty());
    assert_eq!(
        outbox_event_count(&db, "index.reindex_requested").await,
        before_reindex + 2
    );
    assert!(
        blog_comment_projection_delivery::Entity::find()
            .filter(
                rustok_api::StorageScope::try_from(tenant_id)
                    .unwrap()
                    .predicate::<blog_comment_projection_delivery::Entity>()
            )
            .all(&db)
            .await
            .expect("delivery ledger read")
            .is_empty(),
        "maintenance reconciliation must not invent event receipt identities"
    );
}

#[tokio::test]
async fn stale_reconciliation_retries_after_newer_unchanged_reconciliation() {
    use crate::tests::hardening::{create_draft_post, outbox_event_count, setup_hardening_schema};

    let (db, bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let post_id = create_draft_post(&db, &bus, tenant_id, "reconcile-noop-fence").await;
    let (current_port, current_state) = test_comments_port();
    current_state.set_count(tenant_id, post_id, 2);
    let current_handler =
        BlogCommentProjectionHandler::new(db.clone(), bus.clone(), Some(current_port));
    current_handler
        .reconcile_comment_counts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            None,
            1,
            false,
        )
        .await
        .expect("seed count");

    let delayed = Arc::new(DelayedFirstReadTransport {
        calls: AtomicUsize::new(0),
        entered: Arc::new(Notify::new()),
        release: Arc::new(Notify::new()),
    });
    let stale_handler = BlogCommentProjectionHandler::new(
        db.clone(),
        bus,
        Some(remote_comments_thread_port(delayed.clone())),
    );
    let stale_task = tokio::spawn(async move {
        stale_handler
            .reconcile_comment_counts(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                None,
                1,
                false,
            )
            .await
    });

    delayed.entered.notified().await;
    let newer = current_handler
        .reconcile_comment_counts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            None,
            1,
            false,
        )
        .await
        .expect("newer unchanged owner read");
    assert_eq!(newer.updated, 0);
    delayed.release.notify_one();
    let stale = stale_task.await.expect("stale task").expect("retry");
    assert_eq!(stale.updated, 0);
    assert_eq!(delayed.calls.load(Ordering::SeqCst), 2);

    let post = blog_post::Entity::find_by_id(post_id)
        .one(&db)
        .await
        .expect("post lookup")
        .expect("post");
    assert_eq!(post.comment_count, 2);
    assert_eq!(post.comment_projection_revision, 3);
    assert_eq!(outbox_event_count(&db, "index.reindex_requested").await, 1);
    assert!(
        blog_comment_projection_delivery::Entity::find()
            .all(&db)
            .await
            .expect("receipt lookup")
            .is_empty()
    );
}

#[tokio::test]
async fn stale_event_retries_after_reconciliation_commits() {
    use crate::tests::hardening::{create_draft_post, outbox_event_count, setup_hardening_schema};

    let (db, bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let post_id = create_draft_post(&db, &bus, tenant_id, "event-reconcile-fence").await;
    let actor_id = Uuid::new_v4();
    let event = EventEnvelope::new(
        tenant_id,
        Some(actor_id),
        DomainEvent::CommentUpdated {
            comment_id: Uuid::new_v4(),
            target_type: BLOG_POST_TARGET_TYPE.into(),
            target_id: post_id,
            author_id: actor_id,
        },
    );
    let event_id = event.id;
    let delayed = Arc::new(DelayedFirstReadTransport {
        calls: AtomicUsize::new(0),
        entered: Arc::new(Notify::new()),
        release: Arc::new(Notify::new()),
    });
    let stale_handler = BlogCommentProjectionHandler::new(
        db.clone(),
        bus.clone(),
        Some(remote_comments_thread_port(delayed.clone())),
    );
    let stale_task = tokio::spawn(async move { stale_handler.handle(&event).await });
    delayed.entered.notified().await;

    let (current_port, current_state) = test_comments_port();
    current_state.set_count(tenant_id, post_id, 2);
    let current_handler = BlogCommentProjectionHandler::new(db.clone(), bus, Some(current_port));
    current_handler
        .reconcile_comment_counts(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            None,
            1,
            false,
        )
        .await
        .expect("newer reconciliation");
    delayed.release.notify_one();
    stale_task.await.expect("event task").expect("event retry");

    let post = blog_post::Entity::find_by_id(post_id)
        .one(&db)
        .await
        .expect("post lookup")
        .expect("post");
    assert_eq!(post.comment_count, 2);
    assert_eq!(post.comment_projection_revision, 2);
    assert_eq!(delayed.calls.load(Ordering::SeqCst), 2);
    let receipt = blog_comment_projection_delivery::Entity::find_by_id(event_id)
        .one(&db)
        .await
        .expect("receipt lookup")
        .expect("event receipt");
    assert_eq!(receipt.projection_revision, 2);
    assert_eq!(receipt.delta, 0);
    assert_eq!(outbox_event_count(&db, "index.reindex_requested").await, 1);
}
