#[path = "support/postgres.rs"]
mod postgres_support;
mod support;

use std::{future::Future, sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{Patch, RichTextDocument};
use rustok_blog::{
    BlogCategoryDeleteCleanupPort, BlogError, CategoryService, CreateCategoryInput, CreateTagInput,
    NoopBlogCategoryDeleteCleanupPort, PostService, TagService, UpdateCategoryInput,
    dto::{CreatePostInput, ListTagsFilter, PublicPostsPageQuery, UpdatePostInput, UpdateTagInput},
};
use rustok_content_orchestration::in_process_blog_taxonomy_port;
use rustok_core::{SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::{TaxonomyService, TaxonomyTermKind};
use rustok_test_utils::{
    postgres_fixture::{PostgresDatabase, with_postgres_database as supervised_postgres_database},
    unique_postgres_database_name,
};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait,
    sea_query::{Alias, Expr, Query},
};
use uuid::Uuid;

// The identical owner scenario runs on both supported profiles. PostgreSQL's
// trigger/lock enforcement still has its separate contention tests; a portable
// scenario must never imply that SQLite proves those engine-specific effects.
async fn channel_publication_and_locale_contract(db: DatabaseConnection) {
    support::apply_blog_schema(&db).await.unwrap();
    let tenant = insert_tenant(&db).await;
    let foreign_tenant = insert_tenant(&db).await;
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
    let posts = PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    )
    .with_channel_runtime(support::native_channel_runtime(&db));
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let mut expected = Vec::new();
    for (owner, slug, published, channels, visible) in [
        (tenant, "web-a", true, Some(vec!["web".into()]), true),
        (tenant, "web-b", true, None, true),
        (
            tenant,
            "mobile-only",
            true,
            Some(vec!["mobile".into()]),
            false,
        ),
        (tenant, "draft", false, None, false),
        (foreign_tenant, "foreign", true, None, false),
    ] {
        let id = posts
            .create_post(
                rustok_api::StorageScope::try_from(owner).unwrap(),
                admin.clone(),
                CreatePostInput {
                    command_id: uuid::Uuid::new_v4(),
                    locale: "en".into(),
                    title: slug.into(),
                    content: RichTextDocument::single_paragraph("Fixture body"),
                    excerpt: None,
                    slug: Some(slug.into()),
                    publish: published,
                    tags: vec![],
                    category_id: None,
                    featured_image_url: None,
                    seo_title: None,
                    seo_description: None,
                    channel_slugs: channels,
                    metadata: None,
                    scheduled_at: None,
                },
            )
            .await
            .unwrap();
        if visible {
            expected.push(id);
        }
    }
    let mut cursor = None;
    let mut actual = Vec::new();
    loop {
        let page = posts
            .list_public_visible_keyset(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                PublicPostsPageQuery {
                    locale: Some("fr".into()),
                    per_page: Some(1),
                    after: cursor,
                    ..Default::default()
                },
                Some("en"),
                Some("web"),
            )
            .await
            .unwrap();
        assert_eq!(
            page.items.len(),
            1,
            "hidden rows must be filtered before page limits"
        );
        let post = &page.items[0];
        assert_eq!(post.locale, "fr");
        assert_eq!(post.effective_locale, "en");
        assert_eq!(post.available_locales, ["en"]);
        actual.push(post.id);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
        assert!(
            actual.len() < 3,
            "keyset traversal must not loop or repeat rows"
        );
    }
    actual.sort();
    expected.sort();
    assert_eq!(
        actual, expected,
        "one page per visible owner row, no draft/channel/tenant leaks"
    );
}

async fn insert_tenant(db: &DatabaseConnection) -> Uuid {
    let id = Uuid::new_v4();
    rustok_test_host::insert_project(db, id, "Fixture", &id.to_string(), "en", None)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn sqlite_shipped_migrations_preserve_channel_publication_and_locale_contract() {
    channel_publication_and_locale_contract(rustok_test_utils::setup_test_db().await).await;
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn postgres_shipped_migrations_preserve_channel_publication_and_locale_contract() {
    with_postgres_database("blog_profiles", |db, _| {
        channel_publication_and_locale_contract(db)
    })
    .await;
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn postgres_channel_visibility_lock_conflict_retries_same_command() {
    with_postgres_database("blog_channel_lock", |db, _| async move {
        support::apply_blog_schema(&db).await.unwrap();
        let tenant = insert_tenant(&db).await;
        let channel = rustok_channel::ChannelService::new(db.clone())
            .create_channel(rustok_channel::CreateChannelInput {
                tenant_id: tenant,
                slug: "web".into(),
                name: "Web".into(),
                settings: None,
            })
            .await
            .unwrap();
        let posts = PostService::new(
            db.clone(),
            TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
        )
        .with_channel_runtime(support::native_channel_runtime(&db));
        let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let count = |table: &'static str| {
            let db = db.clone();
            async move {
                db.query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    format!("SELECT COUNT(*) AS count FROM {table}"),
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<i64>("", "count")
                .unwrap()
            }
        };
        let before_events = count("sys_events").await;
        let locker = db.begin().await.unwrap();
        locker
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT id FROM channels WHERE id = $1 FOR UPDATE",
                [channel.id.into()],
            ))
            .await
            .unwrap()
            .unwrap();

        let mut input = draft_post("Locked channel visibility");
        input.channel_slugs = Some(vec!["web".into()]);
        let failure = tokio::time::timeout(
            Duration::from_secs(5),
            posts.create_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                admin.clone(),
                input.clone(),
            ),
        )
        .await
        .expect("Channel lock admission must not wait for the competing writer")
        .unwrap_err();
        assert!(matches!(failure, BlogError::Rich(_)));
        assert_eq!(
            rustok_blog::BlogPublicError::from(failure).code,
            "blog.channel_write_retry"
        );
        assert_eq!(count("blog_posts").await, 0);
        assert_eq!(count("blog_post_channel_visibility").await, 0);
        assert_eq!(count("sys_events").await, before_events);
        locker.rollback().await.unwrap();

        let id = posts
            .create_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                admin.clone(),
                input,
            )
            .await
            .unwrap();
        assert_eq!(
            posts
                .get_post(
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    admin,
                    id,
                    "en"
                )
                .await
                .unwrap()
                .channel_slugs,
            ["web"]
        );
        assert_eq!(count("blog_posts").await, 1);
        assert_eq!(count("blog_post_channel_visibility").await, 1);
    })
    .await;
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn postgres_embedded_blog_taxonomy_lifecycle() {
    with_postgres_database("blog_taxonomy", |db, _| embedded_taxonomy_lifecycle(db)).await;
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

// This is a test-owned attachment witness, not a substitute for the
// production host/Flex adapter. It exercises transaction propagation without
// importing a foreign owner schema into the isolated Blog profile.
struct FixtureAttachedCleanup {
    fail_after_delete: bool,
}

#[async_trait]
impl BlogCategoryDeleteCleanupPort for FixtureAttachedCleanup {
    async fn cleanup_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: rustok_api::StorageScope,
        category_id: Uuid,
    ) -> Result<(), BlogError> {
        let removed = txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "DELETE FROM blog_fixture_attached_cleanup WHERE tenant_id = $1 AND category_id = $2",
            [tenant_id.for_adapter().into(), category_id.into()],
        )).await?;
        if removed.rows_affected() != 1 {
            return Err(BlogError::conflict(
                "fixture attachment was not removed exactly once",
            ));
        }
        if self.fail_after_delete {
            return Err(BlogError::conflict("fixture rejected attached cleanup"));
        }
        Ok(())
    }
}

async fn fixture_attachment_exists(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    category_id: Uuid,
) -> bool {
    db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT EXISTS (SELECT 1 FROM blog_fixture_attached_cleanup WHERE tenant_id = $1 AND category_id = $2) AS present",
        [tenant_id.into(), category_id.into()],
    )).await.unwrap().unwrap().try_get("", "present").unwrap()
}

async fn embedded_taxonomy_lifecycle(db: DatabaseConnection) {
    support::apply_blog_schema(&db).await.unwrap();
    let tenant = insert_tenant(&db).await;
    let foreign_tenant = insert_tenant(&db).await;
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let port = in_process_blog_taxonomy_port(db.clone());
    let bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let categories = CategoryService::new(db.clone(), bus.clone())
        .with_taxonomy_port(port.clone())
        .with_category_delete_cleanup(Arc::new(FixtureAttachedCleanup {
            fail_after_delete: true,
        }));
    let posts = PostService::new(db.clone(), bus.clone()).with_taxonomy_port(port.clone());
    let tags = TagService::new(db.clone(), bus).with_taxonomy_port(port);
    let taxonomy = TaxonomyService::new(db.clone());

    let category_id = categories
        .create(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Field notes".into(),
                slug: Some("field-notes".into()),
                description: None,
                parent_id: None,
                position: Some(0),
                settings: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    db.execute_unprepared("CREATE TABLE blog_fixture_attached_cleanup (tenant_id uuid NOT NULL, category_id uuid NOT NULL, PRIMARY KEY (tenant_id, category_id))").await.unwrap();
    for owner in [tenant, foreign_tenant] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO blog_fixture_attached_cleanup VALUES ($1, $2)",
            [owner.into(), category_id.into()],
        ))
        .await
        .unwrap();
    }
    let mut draft = draft_post("An expedition");
    draft.tags = vec!["Expedition".into()];
    draft.category_id = Some(category_id);
    let post_id = posts
        .create_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            draft,
        )
        .await
        .unwrap();
    let category = categories
        .update(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            category_id,
            admin.clone(),
            UpdateCategoryInput {
                locale: "en".into(),
                name: Some("Dispatches".into()),
                slug: Some("dispatches".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(category.slug, "dispatches");
    let old_route = taxonomy
        .resolve_term_route_for_module(
            tenant,
            TaxonomyTermKind::Category,
            "blog",
            "en",
            None,
            "field-notes",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old_route.term_id, category_id);
    assert!(old_route.alias_id.is_some());

    let (items, total) = tags
        .list_tags(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            ListTagsFilter::default(),
        )
        .await
        .unwrap();
    assert_eq!(total, 1);
    let tag_id = items[0].id;
    assert!(matches!(
        tags.get_tag(
            rustok_api::StorageScope::try_from(foreign_tenant).unwrap(),
            admin.clone(),
            tag_id,
            "en"
        )
        .await,
        Err(BlogError::TagNotFound(_))
    ));
    tags.update_tag(
        rustok_api::StorageScope::try_from(tenant).unwrap(),
        tag_id,
        admin.clone(),
        UpdateTagInput {
            locale: "en".into(),
            name: Some("Journey".into()),
            slug: None,
        },
    )
    .await
    .unwrap();
    let before = posts
        .get_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            post_id,
            "en",
        )
        .await
        .unwrap();
    assert_eq!(before.category_name.as_deref(), Some("Dispatches"));
    assert_eq!(before.tags, ["Journey"]);

    assert!(matches!(
        categories.delete(rustok_api::StorageScope::try_from(tenant).unwrap(), category_id, admin.clone()).await,
        Err(BlogError::Conflict(message)) if message == "fixture rejected attached cleanup"
    ));
    let rolled_back = posts
        .get_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            post_id,
            "en",
        )
        .await
        .unwrap();
    assert_eq!(rolled_back.category_id, Some(category_id));
    assert_eq!(rolled_back.version, before.version);

    assert!(fixture_attachment_exists(&db, tenant, category_id).await);
    assert!(fixture_attachment_exists(&db, foreign_tenant, category_id).await);
    // The production Noop is a fail-closed sentinel, not a successful adapter.
    let categories =
        categories.with_category_delete_cleanup(Arc::new(NoopBlogCategoryDeleteCleanupPort));
    assert!(matches!(
        categories
            .delete(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                category_id,
                admin.clone()
            )
            .await,
        Err(BlogError::CategoryCleanupUnavailable)
    ));
    assert!(fixture_attachment_exists(&db, tenant, category_id).await);
    let still_attached = posts
        .get_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            post_id,
            "en",
        )
        .await
        .unwrap();
    assert_eq!(still_attached.category_id, Some(category_id));
    assert_eq!(still_attached.version, before.version);

    let categories = categories.with_category_delete_cleanup(Arc::new(FixtureAttachedCleanup {
        fail_after_delete: false,
    }));
    categories
        .delete(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            category_id,
            admin.clone(),
        )
        .await
        .unwrap();
    assert!(!fixture_attachment_exists(&db, tenant, category_id).await);
    assert!(fixture_attachment_exists(&db, foreign_tenant, category_id).await);
    tags.delete_tag(
        rustok_api::StorageScope::try_from(tenant).unwrap(),
        tag_id,
        admin.clone(),
    )
    .await
    .unwrap();
    let detached = posts
        .get_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin,
            post_id,
            "en",
        )
        .await
        .unwrap();
    assert_eq!(detached.category_id, None);
    assert!(detached.tags.is_empty());
    assert_eq!(detached.version, before.version + 2);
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

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn postgres_concurrent_tag_removals_keep_the_usage_projection_current() {
    with_postgres_database("blog_tag_usage", concurrent_tag_removals).await;
}

async fn concurrent_tag_removals(db: DatabaseConnection, fixture: PostgresDatabase) {
    support::apply_blog_schema(&db).await.unwrap();
    let tenant = insert_tenant(&db).await;
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let tags = TagService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    )
    .with_taxonomy_port(in_process_blog_taxonomy_port(db.clone()));
    let tag_id = tags
        .create_tag(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin.clone(),
            CreateTagInput {
                locale: "en".into(),
                name: "Shared".into(),
                slug: None,
            },
        )
        .await
        .unwrap();
    let posts = tag_aware_posts(db.clone());
    let mut post_ids = Vec::new();
    for title in ["First draft", "Second draft"] {
        let mut draft = draft_post(title);
        draft.tags = vec!["Shared".into()];
        post_ids.push(
            posts
                .create_post(
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    admin.clone(),
                    draft,
                )
                .await
                .unwrap(),
        );
    }

    let hold = db.begin().await.unwrap();
    hold.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT tag_id FROM blog_tag_usage WHERE tenant_id = $1 AND tag_id = $2 FOR UPDATE",
        [tenant.into(), tag_id.into()],
    ))
    .await
    .unwrap()
    .expect("attached tag has a usage projection row");

    let mut writers = tokio::task::JoinSet::new();
    for (post, name) in post_ids
        .into_iter()
        .zip(["blog_tag_writer_a", "blog_tag_writer_b"])
    {
        let worker = fixture.connect_single_session().await.unwrap();
        worker
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT set_config('application_name', $1, false)",
                [name.into()],
            ))
            .await
            .unwrap();
        let service = tag_aware_posts(worker);
        let actor = admin.clone();
        writers.spawn(async move {
            service
                .update_post(
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    post,
                    actor,
                    uuid::Uuid::new_v4(),
                    UpdatePostInput {
                        locale: Some("en".into()),
                        title: None,
                        content: None,
                        excerpt: Patch::Keep,
                        slug: None,
                        tags: Some(Vec::new()),
                        category_id: Patch::Keep,
                        featured_image_url: Patch::Keep,
                        seo_title: Patch::Keep,
                        seo_description: Patch::Keep,
                        channel_slugs: None,
                        metadata: None,
                        version: 1,
                        scheduled_at: Patch::Keep,
                    },
                )
                .await
        });
    }
    let wait = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let row = db.query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT COUNT(*) AS waiters FROM pg_stat_activity WHERE datname = current_database() \
                 AND application_name IN ('blog_tag_writer_a', 'blog_tag_writer_b') AND wait_event_type = 'Lock'",
            )).await.unwrap().unwrap();
            if row.try_get::<i64>("", "waiters").unwrap() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await;
    hold.commit().await.unwrap();
    while let Some(writer) = writers.join_next().await {
        writer.unwrap().unwrap();
    }
    wait.expect("both writers should reach contention while the usage row is held");
    let tag = tags
        .get_tag(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            admin,
            tag_id,
            "en",
        )
        .await
        .unwrap();
    assert_eq!(tag.use_count, 0);
}

fn tag_aware_posts(db: DatabaseConnection) -> PostService {
    let taxonomy = in_process_blog_taxonomy_port(db.clone());
    PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db))),
    )
    .with_taxonomy_port(taxonomy)
}

// A valid destination tenant/post is not permission to move an existing

#[tokio::test]
async fn sqlite_newsletter_content_uses_registered_blog_provider() {
    newsletter_content_contract(rustok_test_utils::setup_test_db().await).await;
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn postgres_newsletter_content_uses_registered_blog_provider() {
    with_postgres_database("blog_newsletter", |db, _| newsletter_content_contract(db)).await;
}

async fn newsletter_content_contract(db: DatabaseConnection) {
    use rustok_api::HostRuntimeContext;
    use rustok_core::ModuleRegistry;
    use rustok_newsletter_embedded::NewsletterContentSources;
    use rustok_newsletter_ports::{
        ContentFetchRequest, ContentSourceSlug, NewsletterStorefrontBase,
    };

    support::apply_blog_schema(&db).await.unwrap();
    let tenant = insert_tenant(&db).await;
    let foreign = insert_tenant(&db).await;
    let empty_tenant = insert_tenant(&db).await;

    rustok_channel::ChannelService::new(db.clone())
        .create_channel(rustok_channel::CreateChannelInput {
            tenant_id: tenant,
            slug: "web".into(),
            name: "Web".into(),
            settings: None,
        })
        .await
        .unwrap();
    let posts = PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    )
    .with_channel_runtime(support::native_channel_runtime(&db));
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    let now = chrono::Utc::now();
    let mut created = Vec::new();
    for (owner, title, published, restricted, age) in [
        (tenant, "Older pinned post", true, false, 3),
        (tenant, "Newest public post", true, false, 2),
        (tenant, "Channel-only post", true, true, 1),
        (tenant, "Draft post", false, false, 1),
        (tenant, "Archived post", true, false, 1),
        (foreign, "Foreign public post", true, false, 1),
    ] {
        let mut input = draft_post(title);
        input.publish = published;
        if title == "Newest public post" {
            input.locale = "fr".into();
        }
        input.channel_slugs = restricted.then(|| vec!["web".into()]);
        input.excerpt = Some("Public excerpt".into());
        let id = posts
            .create_post(
                rustok_api::StorageScope::try_from(owner).unwrap(),
                admin.clone(),
                input,
            )
            .await
            .unwrap();
        if published {
            let update = Query::update()
                .table(Alias::new("blog_posts"))
                .value(
                    Alias::new("published_at"),
                    Expr::value((now - chrono::Duration::hours(age)).fixed_offset()),
                )
                .and_where(sea_orm::ExprTrait::eq(Expr::col(Alias::new("id")), id))
                .to_owned();
            db.execute_raw(db.get_database_backend().build(&update))
                .await
                .unwrap();
        }
        created.push(id);
    }
    posts
        .pin_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            created[0],
            admin.clone(),
        )
        .await
        .unwrap();
    posts
        .archive_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            created[4],
            admin.clone(),
            None,
        )
        .await
        .unwrap();

    let host = ModuleRegistry::new()
        .register(rustok_blog::BlogModule)
        .build_runtime_extensions()
        .unwrap()
        .apply_to_host_runtime(HostRuntimeContext::new(db));
    let sources = host.shared_get::<NewsletterContentSources>().unwrap();
    let slug = ContentSourceSlug::new("blog").unwrap();
    let source = sources.get(&slug).unwrap();
    assert_eq!(source.owner(), "blog");
    let provider = source.build(&host).unwrap();
    let request = ContentFetchRequest {
        tenant_id: tenant,
        source_slug: slug,
        locale: Some("fr".into()),
        since: None,
        limit: 10,
    };

    let items = provider.fetch_content(request.clone()).await.unwrap();
    assert_eq!(
        items.iter().map(|item| item.source_id).collect::<Vec<_>>(),
        [created[1], created[0]]
    );
    assert_eq!(items[0].locale, "fr");
    assert_eq!(items[1].locale, "en");
    assert_eq!(items[0].summary.as_deref(), Some("Public excerpt"));
    assert!(items[0].url.is_none());
    let route = items[0].storefront_route.as_ref().unwrap();
    assert_eq!(
        route.as_str(),
        rustok_blog::canonical_post_route("newest-public-post")
    );
    assert_eq!(
        route
            .resolve_on(
                &NewsletterStorefrontBase::new("https://store.example.test/store/fr").unwrap()
            )
            .as_str(),
        "https://store.example.test/store/fr/modules/blog?slug=newest-public-post",
    );

    let latest = provider
        .fetch_content(ContentFetchRequest {
            limit: 1,
            ..request.clone()
        })
        .await
        .unwrap();
    assert_eq!(latest[0].source_id, created[1]);

    let recent = provider
        .fetch_content(ContentFetchRequest {
            since: Some(now - chrono::Duration::minutes(150)),
            ..request.clone()
        })
        .await
        .unwrap();
    assert_eq!(
        recent.iter().map(|item| item.source_id).collect::<Vec<_>>(),
        [created[1]]
    );

    posts
        .unpublish_post(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            created[1],
            admin,
        )
        .await
        .unwrap();
    let remaining = provider.fetch_content(request).await.unwrap();
    assert_eq!(
        remaining
            .iter()
            .map(|item| item.source_id)
            .collect::<Vec<_>>(),
        [created[0]]
    );
    assert!(provider.has_content(tenant).await);
    assert!(!provider.has_content(empty_tenant).await);
}
