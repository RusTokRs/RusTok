use std::sync::Arc;

use rustok_blog::{
    BlogError, BlogModule, CreatePostInput, ListTagsFilter, PostService, TagService, UpdateTagInput,
};
use rustok_core::{
    MigrationSource, SecurityContext, UserRole,
    events::{EventTransport, ReliabilityLevel},
};
use rustok_events::{DomainEvent, EventEnvelope};
use rustok_outbox::{OutboxTransport, SysEvents, SysEventsMigration, TransactionalEventBus};
use rustok_taxonomy::{
    CreateTaxonomyTermInput, TaxonomyModule, TaxonomyScopeType, TaxonomyService, TaxonomyTermKind,
    entities::{taxonomy_term, taxonomy_term_translation},
};
use sea_orm::{
    ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection,
    DatabaseTransaction, DbBackend, EntityTrait, QueryFilter, Statement,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

async fn setup_blog_test_db() -> DatabaseConnection {
    let db_url = format!(
        "sqlite:file:blog_taxonomy_tags_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut opts = ConnectOptions::new(db_url);
    opts.max_connections(5)
        .min_connections(1)
        .sqlx_logging(false);

    Database::connect(opts)
        .await
        .expect("failed to connect blog sqlite database")
}

async fn setup() -> (DatabaseConnection, TransactionalEventBus, Uuid) {
    let db = setup_blog_test_db().await;
    let schema = SchemaManager::new(&db);
    SysEventsMigration
        .up(&schema)
        .await
        .expect("outbox migration should apply");
    for migration in TaxonomyModule.migrations() {
        migration
            .up(&schema)
            .await
            .expect("taxonomy migration should apply");
    }
    for migration in BlogModule.migrations() {
        migration
            .up(&schema)
            .await
            .expect("blog migration should apply");
    }

    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    (db, event_bus, Uuid::new_v4())
}

fn admin() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

#[tokio::test]
async fn tag_creation_without_attachments_needs_no_event_publisher() {
    let (db, _, tenant) = setup().await;
    db.execute_unprepared("DROP TABLE sys_events")
        .await
        .unwrap();
    let tags = TagService::new(db.clone(), TransactionalEventBus::read_only()).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let security = admin();
    let tag = tags
        .create_tag(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            security.clone(),
            rustok_blog::CreateTagInput {
                name: "Events".into(),
                slug: None,
                locale: "en".into(),
            },
        )
        .await
        .expect("an unattached tag does not require a Search refresh");
    assert!(
        taxonomy_term::Entity::find_by_id(tag)
            .one(&db)
            .await
            .unwrap()
            .is_some()
    );
    let (visible, total) = tags
        .list_tags(
            rustok_api::StorageScope::try_from(tenant).unwrap(),
            security,
            ListTagsFilter {
                locale: Some("en".into()),
                page: 1,
                per_page: 10,
            },
        )
        .await
        .unwrap();
    assert_eq!(total, 1);
    assert_eq!(visible[0].id, tag);
}

struct RecordingPublisher;

#[async_trait::async_trait]
impl EventTransport for RecordingPublisher {
    async fn publish(&self, _: EventEnvelope) -> rustok_core::Result<()> {
        panic!("expected publication inside the owner transaction");
    }

    fn supports_transactional_writes(&self) -> bool {
        true
    }

    async fn write_root_in_transaction(
        &self,
        txn: &DatabaseTransaction,
        event: EventEnvelope,
    ) -> rustok_core::Result<()> {
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO accepted_events (payload) VALUES (?)",
            [serde_json::to_string(&event)?.into()],
        ))
        .await?;
        Ok(())
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::Streaming
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[tokio::test]
async fn post_tags_create_blog_scoped_taxonomy_terms_and_usage_counts() {
    let (db, event_bus, tenant_id) = setup().await;
    let post_service = PostService::new(db.clone(), event_bus.clone()).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let tag_service = TagService::new(db.clone(), event_bus).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let security = admin();

    let post_id = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Tagged post".to_string(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("tagged-post".to_string()),
                publish: true,
                tags: vec![
                    "rust".to_string(),
                    "backend".to_string(),
                    "rust".to_string(),
                ],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("post should be created");

    let post = post_service
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            post_id,
            "en",
        )
        .await
        .expect("post should load");
    assert_eq!(post.tags.len(), 2);
    assert!(post.tags.contains(&"rust".to_string()));
    assert!(post.tags.contains(&"backend".to_string()));

    let terms = taxonomy_term::Entity::find()
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .all(&db)
        .await
        .expect("taxonomy terms should load");
    assert_eq!(terms.len(), 2);
    assert!(
        terms
            .iter()
            .all(|term| term.scope_type == TaxonomyScopeType::Module)
    );
    assert!(terms.iter().all(|term| term.scope_value == "blog"));

    let (tags, total) = tag_service
        .list_tags(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security,
            ListTagsFilter {
                locale: Some("en".to_string()),
                page: 1,
                per_page: 10,
            },
        )
        .await
        .expect("blog tags should list");
    assert_eq!(total, 2);
    assert!(tags.iter().all(|item| item.use_count == 1));
}

#[tokio::test]
async fn tag_list_is_bounded_by_database_pagination_and_preserves_zero_use_module_terms() {
    let (db, event_bus, tenant_id) = setup().await;
    let post_service = PostService::new(db.clone(), event_bus.clone()).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let tag_service = TagService::new(db.clone(), event_bus).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let security = admin();

    tag_service
        .create_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            rustok_blog::CreateTagInput {
                locale: "en".to_string(),
                name: "unused".to_string(),
                slug: None,
            },
        )
        .await
        .expect("unused tag should be created");

    post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Popular tag post".to_string(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("popular-tag-post".to_string()),
                publish: true,
                tags: vec!["popular".to_string(), "single".to_string()],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("first tagged post should be created");

    post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Second popular tag post".to_string(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("second-popular-tag-post".to_string()),
                publish: true,
                tags: vec!["popular".to_string()],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("second tagged post should be created");

    let (page_one, total) = tag_service
        .list_tags(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            ListTagsFilter {
                locale: Some("en".to_string()),
                page: 1,
                per_page: 2,
            },
        )
        .await
        .expect("first tag page should load");
    assert_eq!(total, 3);
    assert_eq!(page_one.len(), 2);
    assert_eq!(page_one[0].name, "popular");
    assert_eq!(page_one[0].use_count, 2);
    assert_eq!(page_one[1].name, "single");
    assert_eq!(page_one[1].use_count, 1);

    let (page_two, total_again) = tag_service
        .list_tags(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security,
            ListTagsFilter {
                locale: Some("en".to_string()),
                page: 2,
                per_page: 2,
            },
        )
        .await
        .expect("second tag page should load");
    assert_eq!(total_again, 3);
    assert_eq!(page_two.len(), 1);
    assert_eq!(page_two[0].name, "unused");
    assert_eq!(page_two[0].use_count, 0);

    post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            CreatePostInput {
                command_id: Uuid::new_v4(),
                locale: "en".to_owned(),
                title: "Draft only".to_owned(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("draft-only".to_owned()),
                publish: false,
                tags: vec!["draft-only".to_owned()],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("draft tagged post should be created");
    let directory = post_service
        .public_tag_directory(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            "fr",
            Some("en"),
            None,
        )
        .await
        .expect("public tag directory should load");
    assert_eq!(
        directory
            .iter()
            .map(|tag| tag.slug.as_str())
            .collect::<Vec<_>>(),
        ["popular", "single"],
    );
    assert!(directory.iter().all(|tag| tag.effective_locale == "en"));
}

#[tokio::test]
async fn post_tag_sync_reuses_existing_global_taxonomy_term() {
    let (db, event_bus, tenant_id) = setup().await;
    let post_service = PostService::new(db.clone(), event_bus.clone()).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let taxonomy_service = TaxonomyService::new(db.clone());
    let security = admin();

    let global_rust_term_id = taxonomy_service
        .create_term(
            tenant_id,
            security.clone(),
            CreateTaxonomyTermInput {
                kind: TaxonomyTermKind::Tag,
                scope_type: TaxonomyScopeType::Global,
                scope_value: None,
                locale: "en".to_string(),
                name: "rust".to_string(),
                slug: None,
                canonical_key: None,
                description: None,
                aliases: vec![],
            },
        )
        .await
        .expect("global term should be created");

    let _post_id = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security,
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Global tag reuse".to_string(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("global-tag-reuse".to_string()),
                publish: true,
                tags: vec!["rust".to_string(), "backend".to_string()],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("post should be created");

    let tag_service = TagService::new(db.clone(), event_bus).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let (visible_tags, _) = tag_service
        .list_tags(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            ListTagsFilter {
                locale: Some("en".to_string()),
                page: 1,
                per_page: 100,
            },
        )
        .await
        .expect("Blog tag projection should load");
    let rust_tag = visible_tags
        .iter()
        .find(|tag| tag.name == "rust")
        .expect("reused global rust tag should be visible");
    assert_eq!(rust_tag.id, global_rust_term_id);

    let blog_scoped_terms = taxonomy_term::Entity::find()
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term::Column::ScopeType.eq(TaxonomyScopeType::Module))
        .filter(taxonomy_term::Column::ScopeValue.eq("blog"))
        .all(&db)
        .await
        .expect("blog-scoped terms should load");
    assert_eq!(blog_scoped_terms.len(), 1);
    assert_eq!(blog_scoped_terms[0].canonical_key, "backend");

    let options = tag_service
        .editorial_tag_options(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            "en",
            "en",
        )
        .await
        .expect("routable tags should be suggested");
    assert!(options.iter().any(|tag| tag.id == global_rust_term_id));

    let scoped_id = tag_service
        .create_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            rustok_blog::CreateTagInput {
                locale: "en".into(),
                name: "Rust language".into(),
                slug: Some("rust".into()),
            },
        )
        .await
        .expect("Blog scope can have its own rust route");
    let options = tag_service
        .editorial_tag_options(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            "en",
            "en",
        )
        .await
        .expect("the picker should prefer the actually reachable tag");
    assert!(
        options
            .iter()
            .any(|tag| tag.id == scoped_id && tag.slug == "rust")
    );
    assert!(options.iter().all(|tag| tag.id != global_rust_term_id));

    let unprivileged = SecurityContext::from_permissions(UserRole::Admin, Some(Uuid::new_v4()), []);
    assert!(matches!(
        tag_service
            .editorial_tag_options(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                unprivileged,
                "en",
                "en"
            )
            .await,
        Err(BlogError::Forbidden(_)),
    ));
}

#[tokio::test]
async fn shared_global_tags_are_readable_but_not_mutable_through_blog() {
    let (db, event_bus, tenant_id) = setup().await;
    let taxonomy_service = TaxonomyService::new(db.clone());
    let global_tag_id = taxonomy_service
        .create_term(
            tenant_id,
            admin(),
            CreateTaxonomyTermInput {
                kind: TaxonomyTermKind::Tag,
                scope_type: TaxonomyScopeType::Global,
                scope_value: None,
                locale: "en".to_string(),
                name: "shared".to_string(),
                slug: None,
                canonical_key: None,
                description: None,
                aliases: vec![],
            },
        )
        .await
        .expect("global tag should be created");

    let service = TagService::new(db.clone(), event_bus).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let update_error = service
        .update_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            global_tag_id,
            admin(),
            UpdateTagInput {
                locale: "en".to_string(),
                name: Some("renamed".to_string()),
                slug: None,
            },
        )
        .await
        .expect_err("Blog must not mutate shared Taxonomy tags");
    assert!(matches!(update_error, BlogError::Forbidden(_)));

    let delete_error = service
        .delete_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            global_tag_id,
            admin(),
        )
        .await
        .expect_err("Blog must not delete shared Taxonomy tags");
    assert!(matches!(delete_error, BlogError::Forbidden(_)));

    let global_term = taxonomy_term::Entity::find_by_id(global_tag_id)
        .one(&db)
        .await
        .expect("global tag should remain queryable")
        .expect("global tag should not be deleted");
    assert_eq!(global_term.scope_type, TaxonomyScopeType::Global);
    assert_eq!(global_term.scope_value, "");
    assert_eq!(global_term.canonical_key, "shared");
}

#[tokio::test]
async fn post_read_does_not_resurrect_metadata_tags_after_relations_are_removed() {
    let (db, event_bus, tenant_id) = setup().await;
    let post_service = PostService::new(db.clone(), event_bus).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let security = admin();

    let post_id = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Canonical tag relation".to_string(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("canonical-tag-relation".to_string()),
                publish: true,
                tags: vec!["stale-metadata-tag".to_string()],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("post should be created");

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "DELETE FROM blog_post_tags WHERE post_id = ?",
        [post_id.into()],
    ))
    .await
    .expect("test should remove canonical relations directly at the persistence boundary");

    let post = post_service
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security,
            post_id,
            "en",
        )
        .await
        .expect("post should load after relation removal");
    assert!(post.tags.is_empty());
}

#[tokio::test]
async fn tag_update_commits_dictionary_change_and_blog_reindex_together() {
    let (db, event_bus, tenant_id) = setup().await;
    let post_service = PostService::new(db.clone(), event_bus.clone()).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let tag_service = TagService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(RecordingPublisher)),
    )
    .with_taxonomy_port(rustok_content_orchestration::in_process_blog_taxonomy_port(
        db.clone(),
    ));
    let security = admin();

    let post_id = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Atomic tag update".to_string(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("atomic-tag-update".to_string()),
                publish: true,
                tags: vec!["rust".to_string()],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("post should be created");
    let (visible_tags, _) = tag_service
        .list_tags(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            ListTagsFilter {
                locale: Some("en".to_string()),
                page: 1,
                per_page: 100,
            },
        )
        .await
        .expect("Blog tag projection should load");
    let tag_id = visible_tags
        .iter()
        .find(|tag| tag.name == "rust")
        .expect("post should expose the rust tag")
        .id;

    db.execute_unprepared(
        "DROP TABLE sys_events;
         CREATE TABLE accepted_events (payload text NOT NULL)",
    )
    .await
    .unwrap();

    let updated = tag_service
        .update_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            tag_id,
            security.clone(),
            UpdateTagInput {
                locale: "en".to_string(),
                name: Some("backend".to_string()),
                slug: None,
            },
        )
        .await
        .expect("tag update should commit");
    assert_eq!(updated.name, "backend");
    assert_eq!(updated.slug, "backend");

    let post = post_service
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security,
            post_id,
            "en",
        )
        .await
        .expect("post should resolve renamed taxonomy tag");
    assert_eq!(post.tags, vec!["backend".to_string()]);

    let rows = db
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT payload FROM accepted_events",
        ))
        .await
        .unwrap();
    let [event] = rows.as_slice() else {
        panic!("expected a single post refresh through the selected publisher");
    };
    let payload: String = event.try_get("", "payload").unwrap();
    let envelope: EventEnvelope = serde_json::from_str(&payload).unwrap();
    assert_eq!(envelope.tenant_id, tenant_id);
    assert!(matches!(
        envelope.event,
        DomainEvent::ReindexRequested { ref target_type, target_id: Some(id) }
            if target_type == "blog" && id == post_id
    ));
}

#[tokio::test]
async fn tag_update_rolls_back_when_blog_reindex_outbox_write_fails() {
    let (db, event_bus, tenant_id) = setup().await;
    let post_service = PostService::new(db.clone(), event_bus.clone()).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let tag_service = TagService::new(db.clone(), event_bus).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let security = admin();

    let _post_id = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Rollback tag update".to_string(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("rollback-tag-update".to_string()),
                publish: true,
                tags: vec!["rust".to_string()],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("post should be created");
    let (visible_tags, _) = tag_service
        .list_tags(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            ListTagsFilter {
                locale: Some("en".to_string()),
                page: 1,
                per_page: 100,
            },
        )
        .await
        .expect("Blog tag projection should load");
    let tag_id = visible_tags
        .iter()
        .find(|tag| tag.name == "rust")
        .expect("post should expose the rust tag")
        .id;

    db.execute_unprepared("DROP TABLE sys_events")
        .await
        .expect("test should make canonical outbox persistence unavailable");

    tag_service
        .update_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            tag_id,
            security,
            UpdateTagInput {
                locale: "en".to_string(),
                name: Some("backend".to_string()),
                slug: None,
            },
        )
        .await
        .expect_err("outbox failure must abort the owner transaction");

    let translation = taxonomy_term_translation::Entity::find()
        .filter(taxonomy_term_translation::Column::TermId.eq(tag_id))
        .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term_translation::Column::Locale.eq("en"))
        .one(&db)
        .await
        .expect("translation lookup should work")
        .expect("rolled-back translation should remain");
    assert_eq!(translation.name, "rust");
    assert_eq!(translation.slug, "rust");
    assert_eq!(translation.revision, 1);

    let term = taxonomy_term::Entity::find_by_id(tag_id)
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .one(&db)
        .await
        .expect("term lookup should work")
        .expect("rolled-back term should remain");
    assert_eq!(term.revision, 1);
}

#[tokio::test]
async fn tag_delete_relies_on_taxonomy_fk_cascade_and_retains_reindex() {
    let (db, event_bus, tenant_id) = setup().await;
    let post_service = PostService::new(db.clone(), event_bus.clone()).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let tag_service = TagService::new(db.clone(), event_bus).with_taxonomy_port(
        rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone()),
    );
    let security = admin();

    let post_id = post_service
        .create_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            CreatePostInput {
                command_id: uuid::Uuid::new_v4(),
                locale: "en".to_string(),
                title: "Atomic tag delete".to_string(),
                content: rustok_blog::richtext::article_document_from_plain_text("Body"),
                excerpt: None,
                slug: Some("atomic-tag-delete".to_string()),
                publish: true,
                tags: vec!["rust".to_string()],
                category_id: None,
                featured_image_url: None,
                seo_title: None,
                seo_description: None,
                channel_slugs: None,
                metadata: None,
                scheduled_at: None,
            },
        )
        .await
        .expect("post should be created");
    let (visible_tags, _) = tag_service
        .list_tags(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            security.clone(),
            ListTagsFilter {
                locale: Some("en".to_string()),
                page: 1,
                per_page: 100,
            },
        )
        .await
        .expect("Blog tag projection should load");
    let tag_id = visible_tags
        .iter()
        .find(|tag| tag.name == "rust")
        .expect("post should expose the rust tag")
        .id;

    // A forged usage projection for another tenant must fail at the database
    // boundary even if the referenced Taxonomy Tag ID exists.
    let other_tenant = Uuid::new_v4();
    let forged_usage = Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO blog_tag_usage (tenant_id, tag_id, canonical_key, use_count) VALUES (?, ?, ?, ?)",
        [
            other_tenant.into(),
            tag_id.into(),
            "forged".into(),
            0_i32.into(),
        ],
    );
    assert!(
        db.execute_raw(forged_usage).await.is_err(),
        "a projection row cannot reference another tenant's Taxonomy Tag",
    );
    let previous_events = SysEvents::find()
        .all(&db)
        .await
        .expect("existing outbox events should load");

    tag_service
        .delete_tag(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            tag_id,
            security,
        )
        .await
        .expect("tag delete should commit");

    assert!(
        taxonomy_term::Entity::find_by_id(tag_id)
            .one(&db)
            .await
            .expect("term lookup should work")
            .is_none()
    );
    let post = post_service
        .get_post(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            admin(),
            post_id,
            "en",
        )
        .await
        .expect("post should still be readable after tag deletion");
    assert!(post.tags.is_empty());
    // The dictionary owner delete must cascade through both Blog-owned tables.
    // Reading only the projected post tags is insufficient: stale usage rows
    // can leave the list/search projections inconsistent after deletion.
    for table in ["blog_post_tags", "blog_tag_usage"] {
        let statement = Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!("SELECT COUNT(*) AS count FROM {table} WHERE tenant_id = ? AND tag_id = ?"),
            [tenant_id.into(), tag_id.into()],
        );
        let result = db
            .query_one_raw(statement)
            .await
            .expect("tag attachment count query should succeed")
            .expect("count query must return one row");
        let count: i64 = result
            .try_get("", "count")
            .expect("count must be an integer");
        assert_eq!(count, 0, "{table} must not retain a deleted taxonomy term");
    }
    let events = SysEvents::find()
        .filter(
            rustok_outbox::entity::Column::Id
                .is_not_in(previous_events.into_iter().map(|event| event.id)),
        )
        .all(&db)
        .await
        .expect("new outbox events should load");
    let [event] = events.as_slice() else {
        panic!("tag delete must append exactly one new outbox event");
    };
    let envelope: EventEnvelope = serde_json::from_value(event.payload.clone())
        .expect("outbox payload should decode as canonical event envelope");
    assert_eq!(envelope.tenant_id, tenant_id);
    assert!(matches!(
        envelope.event,
        DomainEvent::ReindexRequested { ref target_type, target_id: Some(id) }
            if target_type == "blog" && id == post_id
    ));
}
