//! Regression tests for the Blog hardening work: preview-token lifecycle and
//! route/target-deletion consistency.
//!
//! The harness is the crate's sqlite unit-test harness (`rustok_test_utils`), so no
//! external database is required. Row locking and multi-writer races cannot be proven
//! on sqlite — `SQLiteQueryBuilder` discards `FOR UPDATE` — so the PostgreSQL
//! `comment_projection_*_postgres_test.rs` harness stays the authority for lock
//! behavior.

use std::sync::Arc;

use rustok_core::events::{EventEnvelope, EventHandler};
use rustok_core::{DomainEvent, MigrationSource, SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use rustok_test_utils::setup_test_db;
use sea_orm::{
    ActiveModelTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, Statement,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

use crate::dto::CreatePostInput;
use crate::integrations::target_lifecycle::BlogTargetDeletionRouteHandler;
use crate::services::{
    BLOG_POST_TARGET_TYPE, BlogPostRouteOwner, PostService, canonical_post_route,
};

/// Schema plus the outbox-backed event bus the production paths use, so events land in
/// `sys_events` where a test can assert them.
pub(crate) async fn setup_hardening_schema() -> (DatabaseConnection, TransactionalEventBus) {
    let db = setup_test_db().await;
    rustok_test_host::create_module_settings_schema(&db)
        .await
        .expect("module schema should exist");

    let manager = SchemaManager::new(&db);
    SysEventsMigration
        .up(&manager)
        .await
        .expect("outbox migration should apply");
    for migration in TaxonomyModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("taxonomy migration should apply");
    }
    for migration in crate::migrations::migrations() {
        migration
            .up(&manager)
            .await
            .expect("blog migration should apply");
    }

    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    (db, event_bus)
}

/// Applies the owner migration for the isolated PostgreSQL cursor fixture.
#[cfg(feature = "runtime")]
pub(crate) async fn setup_scheduled_publish_cursor_schema(db: &DatabaseConnection) {
    crate::migrations::m20261211_000001_create_blog_scheduled_publish_cursors::Migration
        .up(&SchemaManager::new(db))
        .await
        .expect("scheduled publish cursor migration should apply");
}

/// Enables or disables Blog for one tenant, mirroring the host module registry.
pub(crate) async fn set_blog_module_enabled(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    enabled: bool,
) {
    if enabled {
        rustok_test_host::insert_project(
            db,
            tenant_id,
            "Fixture",
            &tenant_id.to_string(),
            "en",
            None,
        )
        .await
        .unwrap();
        rustok_test_host::enable_module(db, tenant_id, "blog", serde_json::json!({}))
            .await
            .unwrap();
    } else {
        rustok_test_host::set_module_enabled(db, tenant_id, "blog", false)
            .await
            .unwrap();
    }
}

pub(crate) fn admin() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

/// Explicit test-only admission for fixtures that do not exercise Modules policy.
pub(crate) struct AllowScheduledPublishFixture;

#[async_trait::async_trait]
impl crate::services::ScheduledPublishAdmission for AllowScheduledPublishFixture {
    async fn admit(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _storage: rustok_api::StorageScope,
    ) -> crate::BlogResult<()> {
        Ok(())
    }
}

pub(crate) fn scheduled_publish_fixture() -> crate::services::SharedScheduledPublishAdmission {
    crate::services::SharedScheduledPublishAdmission(Arc::new(AllowScheduledPublishFixture))
}

pub(crate) fn post_service(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
) -> PostService {
    PostService::new(db.clone(), event_bus.clone())
        .with_scheduled_publish_admission(scheduled_publish_fixture())
}

pub(crate) async fn create_draft_post(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    tenant_id: Uuid,
    slug: &str,
) -> Uuid {
    post_service(db, event_bus)
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            post_input(slug),
        )
        .await
        .expect("draft post should be created")
}

pub(crate) fn post_input(slug: &str) -> CreatePostInput {
    CreatePostInput {
        command_id: uuid::Uuid::new_v4(),
        locale: "en".to_string(),
        title: format!("Post {slug}"),
        content: crate::richtext::article_document_from_plain_text("Body"),
        excerpt: None,
        slug: Some(slug.to_string()),
        publish: false,
        tags: Vec::new(),
        category_id: None,
        featured_image_url: None,
        seo_title: None,
        seo_description: None,
        channel_slugs: None,
        metadata: None,
        scheduled_at: None,
    }
}

/// Seeds a retired route without invoking a slug rename command.
pub(crate) async fn insert_route(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    slug: &str,
    target_kind: &str,
    target_id: Uuid,
) -> String {
    let source_route = canonical_post_route(slug);
    let now = chrono::Utc::now().fixed_offset();
    let tx = sea_orm::TransactionTrait::begin(db).await.unwrap();
    rustok_api::StorageScope::try_from(tenant_id)
        .unwrap()
        .insert_on::<crate::entities::blog_post_route::Entity>(
            &tx,
            [crate::entities::blog_post_route::Model {
                source_route: source_route.clone(),
                target_kind: target_kind.to_string(),
                target_id,
                created_at: now,
                updated_at: now,
            }],
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    source_route
}

#[tokio::test]
async fn releasing_a_retired_slug_preserves_the_same_route_in_another_store() {
    let (db, events) = setup_hardening_schema().await;
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let first_target = create_draft_post(&db, &events, first, "first-current").await;
    let second_target = create_draft_post(&db, &events, second, "second-current").await;
    let slug = "shared-retired-slug";
    // The same retired route can belong to distinct projects, with each target
    // bound to its real owner by the canonical route-target tenant constraint.
    let route = insert_route(&db, first, slug, BLOG_POST_TARGET_TYPE, first_target).await;
    insert_route(&db, second, slug, BLOG_POST_TARGET_TYPE, second_target).await;
    let first = rustok_api::StorageScope::try_from(first).unwrap();
    let second = rustok_api::StorageScope::try_from(second).unwrap();
    let tx = sea_orm::TransactionTrait::begin(&db).await.unwrap();
    BlogPostRouteOwner::new(events)
        .release_slug_route_in_tx(&tx, first, None, slug)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(
        BlogPostRouteOwner::find_redirect(&db, first, &route)
            .await
            .unwrap()
            .is_none()
    );
    let kept = BlogPostRouteOwner::find_redirect(&db, second, &route)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.target_id, second_target);
    assert_eq!(kept.target_kind, BLOG_POST_TARGET_TYPE);
}

/// Deliberately bypass the SQLite test-only integrity update trigger when
/// simulating corrupted *legacy* publication state. Production writes must
/// never do this; the normal Blog migration rightly rejects new corruption.
/// These regression tests verify read-side defense in depth against imported
/// databases that have not yet satisfied the migration preflight.
pub(crate) async fn allow_legacy_invalid_post_fixture(db: &DatabaseConnection) {
    assert_eq!(db.get_database_backend(), DbBackend::Sqlite);
    db.execute_unprepared("DROP TRIGGER IF EXISTS blog_posts_column_integrity_update")
        .await
        .expect("test-only update trigger should be removable");
}

/// Clears publication time after the legacy-fixture trigger is disabled. This keeps
/// integration adapters on the PostService boundary even in adversarial tests.
pub(crate) async fn clear_post_published_at(db: &DatabaseConnection, post_id: Uuid) {
    let post = crate::entities::blog_post::Entity::find_by_id(post_id)
        .one(db)
        .await
        .expect("post read should not fail")
        .expect("post should exist");
    let mut active: crate::entities::blog_post::ActiveModel = post.into();
    active.published_at = sea_orm::Set(None);
    active
        .update(db)
        .await
        .expect("publication timestamp should be cleared");
}
/// Writes the schedule a post would have, which is how a draft reaches a due state once
/// the clock passes its `scheduled_at`. The owner commands refuse a schedule that is not in
/// the future, so a test that needs a due draft writes the row directly.
pub(crate) async fn set_post_schedule(
    db: &DatabaseConnection,
    post_id: Uuid,
    scheduled_at: Option<chrono::DateTime<chrono::Utc>>,
) {
    let post = crate::entities::blog_post::Entity::find_by_id(post_id)
        .one(db)
        .await
        .expect("post read should not fail")
        .expect("post should exist");
    let mut active: crate::entities::blog_post::ActiveModel = post.into();
    active.scheduled_at = sea_orm::Set(scheduled_at.map(|value| value.fixed_offset()));
    active
        .update(db)
        .await
        .expect("schedule write should not fail");
}

/// Makes a draft due, i.e. scheduled `hours_ago` hours in the past.
pub(crate) async fn make_post_due(db: &DatabaseConnection, post_id: Uuid, hours_ago: i64) {
    set_post_schedule(
        db,
        post_id,
        Some(chrono::Utc::now() - chrono::Duration::hours(hours_ago)),
    )
    .await;
}

pub(crate) async fn outbox_event_count(db: &DatabaseConnection, event_type: &str) -> i64 {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM sys_events WHERE event_type = ?",
            vec![event_type.to_string().into()],
        ))
        .await
        .expect("outbox count query should run")
        .expect("outbox count query should return one row");
    row.try_get::<i64>("", "count")
        .expect("outbox count query should return a count")
}

/// The route of a deleted target must not resolve, and the row must stay behind for
/// reconciliation instead of being reported as a live redirect.
#[tokio::test]
async fn dangling_blog_route_does_not_resolve_to_a_redirect() {
    let (db, event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
    let deleted_target = create_draft_post(&db, &event_bus, tenant_id, "live-target").await;
    let source_route = insert_route(
        &db,
        tenant_id,
        "ghost-post",
        BLOG_POST_TARGET_TYPE,
        deleted_target,
    )
    .await;

    let guarded_delete = crate::entities::blog_post::Entity::delete_by_id(deleted_target)
        .exec(&db)
        .await
        .expect_err("a normal delete must not orphan a route");
    assert!(
        guarded_delete
            .to_string()
            .contains("Blog post routes must be removed")
    );
    // Simulate a legacy external delete in this disposable SQLite database
    // only. The guard lives in the production schema and is asserted above.
    db.execute_unprepared("DROP TRIGGER blog_posts_route_delete_guard")
        .await
        .expect("legacy fixture should remove only the route-delete guard");
    assert_eq!(
        crate::entities::blog_post::Entity::delete_by_id(deleted_target)
            .exec(&db)
            .await
            .expect("legacy delete should leave its retired route")
            .rows_affected,
        1,
    );

    let resolved = post_service(&db, &event_bus)
        .get_post_by_slug(storage, admin(), "en", "ghost-post")
        .await
        .expect("slug lookup should not fail on a dangling route");
    assert!(
        resolved.is_none(),
        "a route whose target post is gone must not resolve"
    );

    let kept = BlogPostRouteOwner::find_redirect(&db, storage, &source_route)
        .await
        .expect("route read should not fail");
    assert!(
        kept.is_some(),
        "the dangling row stays for the reconciliation worker to report"
    );
    assert_eq!(
        outbox_event_count(&db, "content.url_alias.purged").await,
        0,
        "a dangling route is not reported as purged by the read path"
    );
}

/// `TargetDeleted` for a Blog post removes its routes and reports them through
/// `UrlAliasPurged`; a repeated delivery is a no-op.
#[tokio::test]
async fn target_deleted_listener_purges_blog_routes_once() {
    let (db, event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let post_id = create_draft_post(&db, &event_bus, tenant_id, "live-post").await;
    let retired_route = insert_route(
        &db,
        tenant_id,
        "retired-slug",
        BLOG_POST_TARGET_TYPE,
        post_id,
    )
    .await;

    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let handler = BlogTargetDeletionRouteHandler::new(db.clone(), event_bus);
    let envelope = EventEnvelope::new(
        tenant_id,
        None,
        DomainEvent::TargetDeleted {
            target_type: BLOG_POST_TARGET_TYPE.to_string(),
            target_id: post_id,
        },
    );

    handler
        .handle(&envelope)
        .await
        .expect("target deletion delivery should succeed");
    assert!(
        BlogPostRouteOwner::find_redirect(
            &db,
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &retired_route
        )
        .await
        .expect("route read")
        .is_none(),
        "the routes of a deleted target must be removed"
    );
    assert_eq!(
        outbox_event_count(&db, "content.url_alias.purged").await,
        1,
        "the removal must be reported through UrlAliasPurged"
    );

    handler
        .handle(&envelope)
        .await
        .expect("repeated target deletion delivery should succeed");
    assert_eq!(
        outbox_event_count(&db, "content.url_alias.purged").await,
        1,
        "a repeated delivery must not publish a second purge event"
    );

    assert!(
        !handler.handles(&DomainEvent::TargetDeleted {
            target_type: "forum_topic".to_string(),
            target_id: post_id,
        }),
        "the listener claims Blog post targets only"
    );
}

/// A route of another owner stays untouched when Blog reports the same id.
#[tokio::test]
async fn target_deleted_listener_keeps_routes_of_other_target_kinds() {
    let (db, _event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let shared_target = Uuid::new_v4();
    let foreign_route =
        insert_route(&db, tenant_id, "forum-slug", "forum_topic", shared_target).await;

    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    BlogTargetDeletionRouteHandler::new(db.clone(), event_bus)
        .handle(&EventEnvelope::new(
            tenant_id,
            None,
            DomainEvent::TargetDeleted {
                target_type: BLOG_POST_TARGET_TYPE.to_string(),
                target_id: shared_target,
            },
        ))
        .await
        .expect("target deletion delivery should succeed");

    assert!(
        BlogPostRouteOwner::find_redirect(
            &db,
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &foreign_route
        )
        .await
        .expect("route read")
        .is_some(),
        "Blog must not delete routes owned by another target kind"
    );
    assert_eq!(
        outbox_event_count(&db, "content.url_alias.purged").await,
        0,
        "nothing was removed, so nothing is reported"
    );
}

#[tokio::test]
async fn nil_uuid_validation_guards_reject_invalid_identifiers() {
    let (db, event_bus) = setup_hardening_schema().await;
    let post_service = PostService::new(db.clone(), event_bus.clone());
    let category_service = crate::services::CategoryService::new(db.clone(), event_bus.clone());
    let tag_service = crate::services::TagService::new(db.clone(), event_bus.clone());
    let preview_service = crate::services::PreviewTokenService::new(db.clone(), event_bus.clone());

    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    assert!(rustok_api::StorageScope::try_from(Uuid::nil()).is_err());
    // PostService guards

    let err = post_service
        .find_post(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            Uuid::nil(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Post ID must not be nil"));

    let create_post = CreatePostInput {
        command_id: uuid::Uuid::new_v4(),
        locale: "en".into(),
        title: "Test Post".into(),
        content: crate::richtext::article_document_from_plain_text("Test content"),
        excerpt: None,
        slug: None,
        publish: false,
        tags: vec![],
        category_id: Some(Uuid::nil()),
        featured_image_url: None,
        seo_title: None,
        seo_description: None,
        channel_slugs: None,
        metadata: None,
        scheduled_at: None,
    };

    let err = post_service
        .create_post(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            admin.clone(),
            create_post,
        )
        .await
        .unwrap_err();
    // Input rejection after admission is stored as a safe public outcome; its
    // internal validation detail is not part of the replay acknowledgement.
    assert!(matches!(err, crate::BlogError::CreationRejected(public) if public.status == 400));

    // CategoryService guards
    let create_cat = crate::dto::CreateCategoryInput {
        locale: "en".into(),
        name: "Test Cat".into(),
        slug: None,
        description: None,
        parent_id: Some(Uuid::nil()),
        position: Some(0),
        settings: serde_json::json!({}),
    };

    let err = category_service
        .create(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            admin.clone(),
            create_cat,
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("Parent category ID must not be nil")
    );

    let err = category_service
        .get(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            admin.clone(),
            Uuid::nil(),
            "en",
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Category ID must not be nil"));

    // TagService guards

    let err = tag_service
        .get_tag(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            admin.clone(),
            Uuid::nil(),
            "en",
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Tag ID must not be nil"));

    // PreviewTokenService guards

    let err = preview_service
        .revoke_token(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            Uuid::nil(),
            admin.clone(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Token ID must not be nil"));
}

/// The REST preview is intentionally an unscoped bearer-token read, while
/// GraphQL is tenant-bound. A valid token from tenant A must never make a
/// tenant B GraphQL request return A's draft or its localized content.
#[tokio::test]
async fn graphql_preview_read_refuses_a_token_from_another_tenant() {
    let (db, events) = setup_hardening_schema().await;
    let owner_tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    set_blog_module_enabled(&db, owner_tenant, true).await;
    set_blog_module_enabled(&db, other_tenant, true).await;
    let post_id = create_draft_post(&db, &events, owner_tenant, "tenant-preview").await;

    let preview = crate::services::PreviewTokenService::new(db.clone(), events.clone());
    let minted = preview
        .create_token(
            rustok_api::StorageScope::try_from(owner_tenant).unwrap(),
            post_id,
            admin(),
            Some(1),
        )
        .await
        .expect("authorized draft owner may mint a token");
    let token = minted.token.expect("plaintext is returned exactly once");

    assert_eq!(
        preview
            .get_post_by_token_in_scope(
                rustok_api::StorageScope::try_from(owner_tenant).unwrap(),
                &token,
                "en",
                Some("en")
            )
            .await
            .expect("owner-tenant preview read must succeed")
            .map(|post| post.id),
        Some(post_id)
    );
    assert!(
        preview
            .get_post_by_token_in_scope(
                rustok_api::StorageScope::try_from(other_tenant).unwrap(),
                &token,
                "en",
                Some("en")
            )
            .await
            .expect("foreign-tenant preview lookup must not error")
            .is_none(),
        "GraphQL may not resolve a foreign tenant's bearer token"
    );
    assert_eq!(
        preview
            .get_post_by_token(&token, "en", Some("en"))
            .await
            .expect("REST bearer-token read is intentionally unscoped")
            .map(|post| post.id),
        Some(post_id),
        "preserve the existing REST preview contract"
    );
    assert!(rustok_api::StorageScope::try_from(Uuid::nil()).is_err());
}

#[tokio::test]
async fn bounded_route_cleanup_reports_only_removed_bindings() {
    use sea_orm::TransactionTrait;

    let (db, event_bus) = setup_hardening_schema().await;
    let tenant_id = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
    let target_id = create_draft_post(&db, &event_bus, tenant_id, "live-target").await;
    let first = insert_route(
        &db,
        tenant_id,
        "a-retired",
        BLOG_POST_TARGET_TYPE,
        target_id,
    )
    .await;
    let second = insert_route(
        &db,
        tenant_id,
        "b-retired",
        BLOG_POST_TARGET_TYPE,
        target_id,
    )
    .await;
    let foreign = insert_route(&db, tenant_id, "c-foreign", "forum_topic", target_id).await;
    let owner = BlogPostRouteOwner::new(event_bus);

    for (removed_route, remaining_route) in [
        (first.as_str(), second.as_str()),
        (second.as_str(), foreign.as_str()),
    ] {
        let txn = db.begin().await.unwrap();
        assert_eq!(
            owner
                .remove_target_routes_up_to_in_tx(&txn, storage, None, target_id, 1)
                .await
                .unwrap(),
            1
        );
        txn.commit().await.unwrap();
        assert!(
            BlogPostRouteOwner::find_redirect(&db, storage, removed_route)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            BlogPostRouteOwner::find_redirect(&db, storage, remaining_route)
                .await
                .unwrap()
                .is_some()
        );
    }
    let txn = db.begin().await.unwrap();
    assert_eq!(
        owner
            .remove_target_routes_up_to_in_tx(&txn, storage, None, target_id, 1)
            .await
            .unwrap(),
        0
    );
    txn.commit().await.unwrap();
    assert_eq!(outbox_event_count(&db, "content.url_alias.purged").await, 2);
}
