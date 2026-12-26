#[path = "support/postgres.rs"]
mod postgres_support;
mod support;

use std::{future::Future, sync::Arc, time::Duration};

use rustok_api::RichTextDocument;
use rustok_blog::{BlogError, CreateTagInput, PostService, TagService, dto::CreatePostInput};
use rustok_content_orchestration::in_process_blog_taxonomy_port;
use rustok_core::{SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_test_utils::{
    postgres_fixture::{PostgresDatabase, with_postgres_database as supervised_postgres_database},
    unique_postgres_database_name,
};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait,
};
use uuid::Uuid;

async fn insert_tenant(db: &DatabaseConnection) -> Uuid {
    let id = Uuid::new_v4();
    rustok_test_host::insert_project(db, id, "Fixture", &id.to_string(), "en", None).await.unwrap();
    id
}

async fn with_postgres_database<F, Fut>(prefix: &str, scenario: F)
where
    F: FnOnce(DatabaseConnection, PostgresDatabase) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let url = postgres_support::postgres_database_url().unwrap();
    let name = unique_postgres_database_name(prefix);
    supervised_postgres_database(&url, &name, |fixture| async move {
        scenario(fixture.connection(), fixture).await;
        Ok::<(), std::convert::Infallible>(())
    })
    .await
    .unwrap();
}

async fn postgres_waiter_connection(
    fixture: &PostgresDatabase,
    application_name: &str,
) -> DatabaseConnection {
    let worker = fixture.connect_single_session().await.unwrap();
    worker
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config('application_name', $1, false)",
            [application_name.to_owned().into()],
        ))
        .await
        .unwrap();
    worker
}

async fn wait_for_postgres_lock_waiter(db: &DatabaseConnection, application_name: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let row = db
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT COUNT(*) AS waiters FROM pg_stat_activity \
                     WHERE datname = current_database() AND application_name = $1 \
                       AND wait_event_type = 'Lock'",
                    [application_name.to_owned().into()],
                ))
                .await
                .unwrap()
                .unwrap();
            if row.try_get::<i64>("", "waiters").unwrap() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the competing route operation must wait on the target row lock");
}

fn draft_post(title: &str) -> CreatePostInput {
    CreatePostInput {
        command_id: Uuid::new_v4(),
        locale: "en".into(),
        title: title.into(),
        content: RichTextDocument::single_paragraph("Fixture body"),
        excerpt: None,
        slug: None,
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

// identity. Exercise the shipped DDL rather than relying on service checks.
async fn blog_storage_identity_contract(db: DatabaseConnection) {
    support::apply_blog_schema(&db).await.unwrap();
    let tenant = insert_tenant(&db).await;
    let foreign_tenant = insert_tenant(&db).await;
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let posts = PostService::new(db.clone(), bus.clone());
    for slug in ["web", "mobile"] {
        rustok_channel::ChannelService::new(db.clone())
            .create_channel(rustok_channel::CreateChannelInput {
                tenant_id: tenant,
                slug: slug.into(),
                name: slug.into(),
                settings: None,
            })
            .await
            .unwrap();
    }
    let tags = TagService::new(db.clone(), bus.clone())
        .with_taxonomy_port(in_process_blog_taxonomy_port(db.clone()));
    let first_tag = tags
        .create_tag(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            CreateTagInput {
                locale: "en".into(),
                name: "Identity tag A".into(),
                slug: Some("identity-tag-a".into()),
            },
        )
        .await
        .unwrap();
    let second_tag = tags
        .create_tag(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            CreateTagInput {
                locale: "en".into(),
                name: "Identity tag B".into(),
                slug: Some("identity-tag-b".into()),
            },
        )
        .await
        .unwrap();
    let first = posts
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            draft_post("Identity source"),
        )
        .await
        .unwrap();
    let second = posts
        .create_post(
            rustok_api::StorageScope::try_from(foreign_tenant).unwrap(),
            admin.clone(),
            draft_post("Identity destination"),
        )
        .await
        .unwrap();
    let tokens = rustok_blog::PreviewTokenService::new(db.clone(), bus);
    let token = tokens
        .create_token(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            first,
            admin.clone(),
            None,
        )
        .await
        .unwrap();
    let category = Uuid::new_v4();
    let backend = db.get_database_backend();

    db.execute_raw(Statement::from_sql_and_values(
        backend,
        "INSERT INTO blog_categories (id, tenant_id) VALUES ($1, $2)",
        [category.into(), tenant.into()],
    ))
    .await
    .unwrap();

    let source_route = String::from("/modules/blog?slug=identity-source");
    let visibility_id = Uuid::new_v4();
    let projection_event_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        "INSERT INTO blog_post_routes (tenant_id, source_route, target_kind, target_id) \
         VALUES ($1, $2, 'blog_post', $3)",
        [tenant.into(), source_route.clone().into(), first.into()],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        "INSERT INTO blog_post_channel_visibility (id, tenant_id, post_id, channel_slug) \
         VALUES ($1, $2, $3, 'web')",
        [visibility_id.into(), tenant.into(), first.into()],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        "INSERT INTO blog_post_tags (tenant_id, post_id, tag_id) VALUES ($1, $2, $3)",
        [tenant.into(), first.into(), first_tag.into()],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        "DELETE FROM blog_tag_usage WHERE tenant_id = $1 AND tag_id = $2",
        [tenant.into(), second_tag.into()],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        "INSERT INTO blog_comment_projection_deliveries \
         (event_id, tenant_id, comment_id, post_id, delta, projection_revision) \
         VALUES ($1, $2, $3, $4, 0, 1)",
        [
            projection_event_id.into(),
            tenant.into(),
            Uuid::new_v4().into(),
            first.into(),
        ],
    ))
    .await
    .unwrap();

    for (sql, values) in [
        (
            "UPDATE blog_posts SET tenant_id = $1 WHERE id = $2",
            vec![foreign_tenant.into(), first.into()],
        ),
        (
            "UPDATE blog_posts SET id = $1 WHERE id = $2",
            vec![Uuid::new_v4().into(), first.into()],
        ),
        (
            "UPDATE blog_categories SET tenant_id = $1 WHERE id = $2",
            vec![foreign_tenant.into(), category.into()],
        ),
        (
            "UPDATE blog_post_translations SET post_id = $1 WHERE post_id = $2",
            vec![second.into(), first.into()],
        ),
        (
            "UPDATE blog_preview_tokens SET tenant_id = $1, post_id = $2 WHERE id = $3",
            vec![foreign_tenant.into(), second.into(), token.id.into()],
        ),
        (
            "UPDATE blog_post_translations SET locale = 'ru' WHERE post_id = $1 AND locale = 'en'",
            vec![first.into()],
        ),
        (
            "UPDATE blog_post_routes SET source_route = $1 WHERE tenant_id = $2 AND source_route = $3",
            vec![
                String::from("/modules/blog?slug=identity-renamed").into(),
                tenant.into(),
                source_route.clone().into(),
            ],
        ),
        (
            "UPDATE blog_post_channel_visibility SET channel_slug = 'mobile' WHERE id = $1",
            vec![visibility_id.into()],
        ),
        (
            "UPDATE blog_post_tags SET tag_id = $1 WHERE tenant_id = $2 AND post_id = $3 AND tag_id = $4",
            vec![
                second_tag.into(),
                tenant.into(),
                first.into(),
                first_tag.into(),
            ],
        ),
        (
            "UPDATE blog_tag_usage SET tag_id = $1 WHERE tenant_id = $2 AND tag_id = $3",
            vec![second_tag.into(), tenant.into(), first_tag.into()],
        ),
        (
            "UPDATE blog_comment_projection_deliveries SET projection_revision = 2 WHERE event_id = $1",
            vec![projection_event_id.into()],
        ),
    ] {
        let error = db
            .execute_raw(Statement::from_sql_and_values(backend, sql, values))
            .await
            .expect_err("stored identity must not be transferable");
        assert!(
            error.to_string().contains("Blog identity is immutable"),
            "{error}"
        );
    }

    let target_update_error = db
        .execute_raw(Statement::from_sql_and_values(
            backend,
            "UPDATE blog_post_routes SET target_id = $1 WHERE tenant_id = $2 AND source_route = $3",
            [second.into(), tenant.into(), source_route.clone().into()],
        ))
        .await
        .expect_err("a Blog redirect cannot target another tenant's post");
    assert!(
        target_update_error
            .to_string()
            .contains("Blog route target must belong to route tenant"),
        "{target_update_error}"
    );

    let target_insert_error = db
        .execute_raw(Statement::from_sql_and_values(
            backend,
            "INSERT INTO blog_post_routes (tenant_id, source_route, target_kind, target_id) \
             VALUES ($1, '/modules/blog?slug=foreign-target', 'blog_post', $2)",
            [tenant.into(), second.into()],
        ))
        .await
        .expect_err("a Blog redirect cannot target another tenant's post");
    assert!(
        target_insert_error
            .to_string()
            .contains("Blog route target must belong to route tenant"),
        "{target_insert_error}"
    );

    let route_delete_error = db
        .execute_raw(Statement::from_sql_and_values(
            backend,
            "DELETE FROM blog_posts WHERE id = $1 AND tenant_id = $2",
            [first.into(), tenant.into()],
        ))
        .await
        .expect_err("a post with Blog redirects cannot be deleted");
    assert!(
        route_delete_error
            .to_string()
            .contains("Blog post routes must be removed before deleting the post"),
        "{route_delete_error}"
    );

    if backend == DbBackend::Sqlite {
        for (sql, values) in [
            (
                "INSERT OR REPLACE INTO blog_posts (id, tenant_id, author_id, slug) \
                 SELECT id, $1, author_id, slug FROM blog_posts WHERE id = $2",
                vec![foreign_tenant.into(), first.into()],
            ),
            (
                "INSERT OR REPLACE INTO blog_posts (id, tenant_id, author_id, slug) \
                 SELECT id, tenant_id, author_id, slug FROM blog_posts WHERE id = $1",
                vec![first.into()],
            ),
            (
                "INSERT OR REPLACE INTO blog_categories (id, tenant_id) \
                 SELECT id, tenant_id FROM blog_categories WHERE id = $1",
                vec![category.into()],
            ),
            (
                "INSERT OR REPLACE INTO blog_posts (id, tenant_id, author_id, slug) \
                 SELECT $1, tenant_id, author_id, slug FROM blog_posts WHERE id = $2",
                vec![Uuid::new_v4().into(), first.into()],
            ),
            (
                "INSERT OR REPLACE INTO blog_post_translations (id, post_id, locale, title, body) \
                 SELECT $1, post_id, locale, title, body FROM blog_post_translations \
                 WHERE post_id = $2 AND locale = 'en'",
                vec![Uuid::new_v4().into(), first.into()],
            ),
            (
                "INSERT OR REPLACE INTO blog_post_channel_visibility (id, tenant_id, post_id, channel_slug) \
                 SELECT $1, tenant_id, post_id, channel_slug FROM blog_post_channel_visibility WHERE id = $2",
                vec![Uuid::new_v4().into(), visibility_id.into()],
            ),
            (
                "INSERT OR REPLACE INTO blog_comment_projection_deliveries \
                 (event_id, tenant_id, comment_id, post_id, delta, projection_revision, processed_at) \
                 SELECT event_id, tenant_id, comment_id, post_id, delta, projection_revision + 1, processed_at \
                 FROM blog_comment_projection_deliveries WHERE event_id = $1",
                vec![projection_event_id.into()],
            ),
            (
                "INSERT OR REPLACE INTO blog_preview_tokens \
                 (id, tenant_id, post_id, token, created_by, expires_at, created_at) \
                 SELECT id, $1, $2, token, created_by, expires_at, created_at \
                 FROM blog_preview_tokens WHERE id = $3",
                vec![foreign_tenant.into(), second.into(), token.id.into()],
            ),
        ] {
            let error = db
                .execute_raw(Statement::from_sql_and_values(backend, sql, values))
                .await
                .expect_err("REPLACE must not bypass the identity guard");
            let message = error.to_string();
            if sql.contains("blog_posts") {
                assert!(
                    message.contains("Blog identity is immutable")
                        || message.contains(
                            "Blog posts cannot be replaced; use the canonical owner update",
                        ),
                    "{error}"
                );
            } else if sql.contains("blog_categories") {
                assert!(
                    message.contains(
                        "Blog categories cannot be replaced; use the canonical owner update"
                    ),
                    "{error}"
                );
            } else {
                assert!(message.contains("Blog identity is immutable"), "{error}");
            }
        }
    }

    // Ordinary lifecycle writes and credential deletion remain permitted.
    let original = posts
        .get_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            first,
            "en",
        )
        .await
        .unwrap();
    assert_eq!(original.title, "Identity source");
    assert!(matches!(
        posts
            .get_post(
                rustok_api::StorageScope::try_from(foreign_tenant).unwrap(),
                admin.clone(),
                first,
                "en"
            )
            .await,
        Err(BlogError::PostNotFound(_))
    ));
    assert_eq!(
        tokens
            .list_tokens(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                first,
                admin.clone()
            )
            .await
            .unwrap()
            .len(),
        1
    );
    tokens
        .revoke_token(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            token.id,
            admin.clone(),
        )
        .await
        .unwrap();
    posts
        .publish_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            first,
            admin,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn sqlite_blog_storage_identity_is_immutable() {
    blog_storage_identity_contract(rustok_test_utils::setup_test_db().await).await;
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn postgres_blog_storage_identity_is_immutable() {
    with_postgres_database("blog_storage_identity", |db, _| {
        blog_storage_identity_contract(db)
    })
    .await;
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn postgres_blog_route_target_insert_and_delete_are_serialized() {
    with_postgres_database("blog_route_target_lock", |db, fixture| async move {
        support::apply_blog_schema(&db).await.unwrap();
        let tenant = insert_tenant(&db).await;
        let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        let posts = PostService::new(db.clone(), events);
        let post = posts
            .create_post(rustok_api::StorageScope::try_from(tenant).unwrap(), admin, draft_post("Route target"))
            .await
            .unwrap();

        // A route insertion owns the target row's key-share lock. A concurrent
        // delete must wait, then observe the committed route and fail.
        let route = String::from("/modules/blog?slug=route-lock-a");
        let insert_hold = db.begin().await.unwrap();
        insert_hold
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO blog_post_routes (tenant_id, source_route, target_kind, target_id) \
                 VALUES ($1, $2, 'blog_post', $3)",
                [tenant.into(), route.clone().into(), post.into()],
            ))
            .await
            .unwrap();

        let delete_worker =
            postgres_waiter_connection(&fixture, "blog_route_delete_waiter").await;
        let mut delete = tokio::task::JoinSet::new();
        delete.spawn(async move {
            delete_worker
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "DELETE FROM blog_posts WHERE tenant_id = $1 AND id = $2",
                    [tenant.into(), post.into()],
                ))
                .await
        });
        wait_for_postgres_lock_waiter(&db, "blog_route_delete_waiter").await;
        insert_hold.commit().await.unwrap();
        let error = delete.join_next()
            .await
            .unwrap()
            .unwrap()
            .expect_err("the post delete must observe the committed route");
        assert!(
            error
                .to_string()
                .contains("Blog post routes must be removed before deleting the post"),
            "{error}"
        );

        // If deletion owns the post row first, a route insert must wait for the
        // target and then reject the now-missing post.
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM blog_post_routes WHERE tenant_id = $1 AND source_route = $2",
            [tenant.into(), route.into()],
        ))
        .await
        .unwrap();
        let delete_hold = db.begin().await.unwrap();
        delete_hold
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "DELETE FROM blog_posts WHERE tenant_id = $1 AND id = $2",
                [tenant.into(), post.into()],
            ))
            .await
            .unwrap();

        let insert_worker =
            postgres_waiter_connection(&fixture, "blog_route_insert_waiter").await;
        let mut insert = tokio::task::JoinSet::new();
        insert.spawn(async move {
            insert_worker
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "INSERT INTO blog_post_routes (tenant_id, source_route, target_kind, target_id) \
                     VALUES ($1, '/modules/blog?slug=route-lock-b', 'blog_post', $2)",
                    [tenant.into(), post.into()],
                ))
                .await
        });
        wait_for_postgres_lock_waiter(&db, "blog_route_insert_waiter").await;
        delete_hold.commit().await.unwrap();
        let error = insert.join_next()
            .await
            .unwrap()
            .unwrap()
            .expect_err("the route insert must reject the deleted target");
        assert!(
            error
                .to_string()
                .contains("Blog route target must belong to route tenant"),
            "{error}"
        );

        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT COUNT(*) AS orphan_routes FROM blog_post_routes \
                 WHERE tenant_id = $1 AND target_kind = 'blog_post' AND target_id = $2",
                [tenant.into(), post.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<i64>("", "orphan_routes").unwrap(),
            0
        );
    })
    .await;
}

// Reproduce the predecessor's SQLite parent-side gap, then exercise the
// upgrade preflight and prove it is non-destructive and retryable.
#[tokio::test]
async fn sqlite_blog_identity_upgrade_rejects_existing_tenant_mismatch() {
    use rustok_blog::migrations::m20261204_000001_guard_blog_storage_identity::Migration;
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    let db = rustok_test_utils::setup_test_db().await;
    support::apply_blog_schema(&db).await.unwrap();
    let manager = SchemaManager::new(&db);
    Migration.down(&manager).await.unwrap();

    let tenant = insert_tenant(&db).await;
    let foreign_tenant = insert_tenant(&db).await;
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let posts = PostService::new(db.clone(), bus.clone());
    let post = posts
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            draft_post("Upgrade source"),
        )
        .await
        .unwrap();
    let tokens = rustok_blog::PreviewTokenService::new(db.clone(), bus);
    let token = tokens
        .create_token(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            post,
            admin.clone(),
            None,
        )
        .await
        .unwrap();
    let move_post = |destination: Uuid| {
        Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE blog_posts SET tenant_id = $1 WHERE id = $2",
            [destination.into(), post.into()],
        )
    };
    db.execute_raw(move_post(foreign_tenant)).await.unwrap();

    let error = Migration
        .up(&manager)
        .await
        .expect_err("dirty upgrade must stop");
    assert!(
        error
            .to_string()
            .contains("inconsistent blog_preview_tokens tenant relation"),
        "{error}"
    );
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS remaining FROM blog_preview_tokens WHERE id = $1",
            [token.id.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "remaining").unwrap(), 1);

    db.execute_raw(move_post(tenant)).await.unwrap();
    Migration.up(&manager).await.unwrap();
    let error = db
        .execute_raw(move_post(foreign_tenant))
        .await
        .expect_err("the repaired schema must reject another tenant move");
    assert!(error.to_string().contains("Blog identity is immutable"));
    assert_eq!(
        tokens
            .list_tokens(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                post,
                admin
            )
            .await
            .unwrap()
            .len(),
        1
    );
}

/// Exercise the actual predecessor migrations, then seed legacy receipt
/// history and apply the forward generation migration on both DB profiles.
async fn blog_projection_generation_upgrade(db: DatabaseConnection) {
    use rustok_blog::migrations::{
        m20261208_000001_add_blog_comment_projection_revision::Migration, migrations,
    };
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    let predecessor = migrations()
        .into_iter()
        .filter(|migration| {
            migration.name() != "m20261208_000001_add_blog_comment_projection_revision"
        })
        .collect();
    support::schema::apply_blog_schema(&db, predecessor)
        .await
        .expect("predecessor Blog schema");
    let tenant = insert_tenant(&db).await;
    let other_tenant = insert_tenant(&db).await;
    let first = Uuid::new_v4();
    let empty = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let backend = db.get_database_backend();
    for (post_id, tenant_id, slug) in [
        (first, tenant, "legacy-receipts"),
        (empty, tenant, "legacy-empty"),
        (foreign, other_tenant, "legacy-foreign"),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "INSERT INTO blog_posts (id, tenant_id, author_id, slug, comment_count, version) \
             VALUES ($1, $2, $3, $4, 9, 4)",
            [
                post_id.into(),
                tenant_id.into(),
                Uuid::new_v4().into(),
                slug.to_owned().into(),
            ],
        ))
        .await
        .expect("legacy post");
    }
    for (post_id, tenant_id, revision) in [
        (first, tenant, 7_i64),
        (first, tenant, 2_i64),
        (foreign, other_tenant, 3_i64),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "INSERT INTO blog_comment_projection_deliveries \
             (event_id, tenant_id, comment_id, post_id, delta, projection_revision) \
             VALUES ($1, $2, $3, $4, 0, $5)",
            [
                Uuid::new_v4().into(),
                tenant_id.into(),
                Uuid::new_v4().into(),
                post_id.into(),
                revision.into(),
            ],
        ))
        .await
        .expect("legacy receipt");
    }
    let manager = SchemaManager::new(&db);
    Migration.up(&manager).await.expect("generation migration");

    for (post_id, expected_revision) in [(first, 7_i64), (empty, 0), (foreign, 3)] {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                "SELECT comment_projection_revision, comment_count, version \
                 FROM blog_posts WHERE id = $1",
                [post_id.into()],
            ))
            .await
            .expect("read migrated post")
            .expect("post exists");
        assert_eq!(
            row.try_get::<i64>("", "comment_projection_revision")
                .unwrap(),
            expected_revision
        );
        assert_eq!(row.try_get::<i32>("", "comment_count").unwrap(), 9);
        assert_eq!(row.try_get::<i32>("", "version").unwrap(), 4);
    }
    let receipt_count = db
        .query_one_raw(Statement::from_string(
            backend,
            "SELECT COUNT(*) AS remaining FROM blog_comment_projection_deliveries".to_owned(),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipt_count.try_get::<i64>("", "remaining").unwrap(), 3);
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "UPDATE blog_posts SET comment_projection_revision = -1 WHERE id = $1",
            [first.into()],
        ))
        .await
        .is_err(),
        "negative projection generation must be rejected"
    );
}

#[tokio::test]
async fn sqlite_blog_projection_generation_upgrade_preserves_receipts() {
    blog_projection_generation_upgrade(rustok_test_utils::setup_test_db().await).await;
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn postgres_blog_projection_generation_upgrade_preserves_receipts() {
    with_postgres_database("blog_projection_generation", |db, _| {
        blog_projection_generation_upgrade(db)
    })
    .await;
}
