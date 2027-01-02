use std::{collections::BTreeSet, sync::Arc};

use async_trait::async_trait;
use rustok_api::{
    PortError, SharedStaticModuleSettingsReader, SharedStaticModuleSettingsTransactionReader,
    StaticModuleSettingsReader, StaticModuleSettingsSnapshot,
    StaticModuleSettingsTransactionReader,
};
use rustok_core::{MigrationSource, ModuleRegistry, SecurityContext, UserRole};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseTransaction, Statement};
use sea_orm_migration::SchemaManager;

use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateTopicInput, ForumAudienceConstraints,
    ForumCategoryAudiencePolicyService, ForumCategoryAudienceReadService, ForumModule,
    ForumSettingsProviders, ForumTopicAudienceListService, ForumTopicAudiencePolicyService,
    ForumTopicAudienceReadService, ListTopicsFilter, SetForumCategoryAudiencePolicyInput,
    SetForumTopicAudiencePolicyInput, TopicListCursor, TopicService, UpdateCategoryInput,
    UpdateTopicInput,
};
use rustok_seo_targets::{
    SeoTargetBulkPageRequest, SeoTargetLoadRequest, SeoTargetLoadScope, SeoTargetProvider,
    SeoTargetRouteResolveRequest, SeoTargetRuntimeContext, SeoTargetSitemapRequest,
    seo_target_registry_from_extensions,
};
use uuid::Uuid;

struct OpenForum;

#[async_trait]
impl StaticModuleSettingsReader for OpenForum {
    async fn settings(
        &self,
        _tenant: Uuid,
        slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        assert_eq!(slug, "forum");
        Ok(Some(StaticModuleSettingsSnapshot {
            enabled: Some(true),
            settings: serde_json::json!({
                "allow_anonymous_reading": true,
                "rate_limit_new_topic_seconds": 0,
                "rate_limit_new_reply_seconds": 0,
                "use_reactions": false,
            }),
        }))
    }
}

#[async_trait]
impl StaticModuleSettingsTransactionReader for OpenForum {
    async fn settings_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        tenant: Uuid,
        slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        self.settings(tenant, slug).await
    }
}

fn page_request<'a>(tenant_id: Uuid, after: Option<&'a str>) -> SeoTargetBulkPageRequest<'a> {
    SeoTargetBulkPageRequest {
        tenant_id,
        default_locale: "en",
        locale: "en",
        after,
        limit: 1,
    }
}

#[tokio::test]
async fn open_forum_seo_loads_topics_and_pages_only_public_owner_candidates() {
    let database_url = format!(
        "sqlite:file:forum_public_seo_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(5)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("SEO fixture database");
    db.execute_unprepared(
        "CREATE TABLE users (id TEXT NOT NULL PRIMARY KEY, tenant_id TEXT NOT NULL)",
    )
    .await
    .expect("platform users fixture");
    let schema = SchemaManager::new(&db);
    for migration in OutboxModule.migrations() {
        migration.up(&schema).await.expect("outbox migration");
    }
    for migration in TaxonomyModule.migrations() {
        migration.up(&schema).await.expect("taxonomy migration");
    }
    flex::cache_generation::create_field_definition_cache_generation_table(&schema)
        .await
        .expect("Flex cache generation migration prerequisite");
    for migration in ForumModule.migrations() {
        migration.up(&schema).await.expect("forum migration");
    }

    let tenant = Uuid::new_v4();
    let admin_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::Sqlite,
        "INSERT INTO users (id, tenant_id) VALUES (?1, ?2)",
        vec![admin_id.into(), tenant.into()],
    ))
    .await
    .expect("SEO admin fixture");
    let admin = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let reader = SharedStaticModuleSettingsReader(Arc::new(OpenForum));
    let settings = ForumSettingsProviders::default().with_static_readers(
        reader.clone(),
        SharedStaticModuleSettingsTransactionReader(Arc::new(OpenForum)),
    );
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));

    let mut categories = Vec::new();
    for number in 0..4 {
        let category = CategoryService::new(db.clone())
            .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
                db.clone(),
            ))
            .create(
                rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
                admin.clone(),
                CreateCategoryInput {
                    locale: "en".into(),
                    name: format!("Category {number}"),
                    slug: format!("category-{number}"),
                    description: None,
                    icon: None,
                    color: None,
                    parent_id: None,
                    position: Some(0),
                    moderated: false,
                },
            )
            .await
            .expect("SEO category fixture");
        categories.push(category.id);
    }
    categories.sort(); // Category SEO keysets are ordered by id.
    let hidden_category = categories[1];
    ForumCategoryAudiencePolicyService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .set(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            hidden_category,
            admin.clone(),
            SetForumCategoryAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    roles_any: vec![UserRole::Customer],
                    ..ForumAudienceConstraints::default()
                },
            },
        )
        .await
        .expect("category audience fixture");

    for number in 0..3 {
        TopicService::new(db.clone(), event_bus.clone())
            .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
                db.clone(),
            ))
            .with_settings_providers(settings.clone())
            .create(
                rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
                admin.clone(),
                CreateTopicInput {
                    locale: "en".into(),
                    category_id: categories[0],
                    title: format!("Topic {number}"),
                    slug: Some(format!("topic-{number}")),
                    body: rustok_api::RichTextDocument::single_paragraph("Public SEO fixture"),
                    metadata: serde_json::json!({}),
                    tags: Vec::new(),
                    channel_slugs: None,
                },
            )
            .await
            .expect("SEO topic fixture");
    }
    let ordered_topics = ForumTopicAudienceListService::new(db.clone(), event_bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_settings_providers(settings.clone())
        .list_public_storefront_visible_with_locale_fallback(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            ListTopicsFilter {
                search: None,
                order: Default::default(),
                solved_only: false,
                tag_id: None,
                category_id: None,
                status: None,
                locale: Some("en".into()),
                after: None,
                per_page: 10,
            },
            Some("en"),
            None,
        )
        .await
        .expect("unrestricted SEO topic list");
    assert_eq!(ordered_topics.items.len(), 3);
    let hidden_topic = ordered_topics.items[1].id;
    ForumTopicAudiencePolicyService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .set(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            hidden_topic,
            admin.clone(),
            SetForumTopicAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    roles_any: vec![UserRole::Customer],
                    ..ForumAudienceConstraints::default()
                },
            },
        )
        .await
        .expect("topic audience fixture");
    // Add owner-managed translations, not synthetic SEO rows.
    let storage = rustok_api::StorageScope::try_from(tenant).unwrap();
    let visible_topic_id = ordered_topics.items[0].id;
    CategoryService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .update(
            storage,
            categories[0],
            admin.clone(),
            UpdateCategoryInput {
                locale: "fr".into(),
                name: Some("Catégorie française".into()),
                slug: Some("categorie-francaise".into()),
                description: None,
                icon: None,
                color: None,
                position: None,
                moderated: None,
            },
        )
        .await
        .expect("French category translation");
    TopicService::new(db.clone(), event_bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_settings_providers(settings.clone())
        .update(
            storage,
            visible_topic_id,
            admin,
            UpdateTopicInput {
                locale: "fr".into(),
                title: Some("Sujet français".into()),
                body: Some(rustok_api::RichTextDocument::single_paragraph(
                    "Texte français",
                )),
                metadata: None,
                tags: None,
                channel_slugs: None,
            },
        )
        .await
        .expect("French topic translation");
    let taxonomy = rustok_distribution::in_process_forum_taxonomy_port(db.clone());
    let mut runtime_extensions = ModuleRegistry::new()
        .register(ForumModule)
        .build_runtime_extensions()
        .expect("Forum runtime extensions");
    runtime_extensions.insert(taxonomy);
    let seo_registry = seo_target_registry_from_extensions(&runtime_extensions).unwrap();
    let category_provider = seo_registry.get_by_str("forum_category").unwrap();
    let topic_provider = seo_registry.get_by_str("forum_topic").unwrap();
    let mut runtime = SeoTargetRuntimeContext {
        runtime_extensions,
        publication: None,
        db,
        event_bus,
        static_settings_reader: Some(reader),
    };

    let visible_topic = topic_provider
        .load_target(
            &runtime,
            SeoTargetLoadRequest {
                tenant_id: tenant,
                default_locale: "en",
                locale: "en",
                target_id: ordered_topics.items[0].id,
                scope: SeoTargetLoadScope::PublicRoute,
                channel_slug: None,
            },
        )
        .await
        .expect("public topic SEO load must receive settings");
    assert!(visible_topic.is_some());
    assert!(
        topic_provider
            .load_target(
                &runtime,
                SeoTargetLoadRequest {
                    tenant_id: tenant,
                    default_locale: "en",
                    locale: "en",
                    target_id: hidden_topic,
                    scope: SeoTargetLoadScope::PublicRoute,
                    channel_slug: None,
                },
            )
            .await
            .expect("hidden topic SEO load")
            .is_none()
    );
    assert!(
        category_provider
            .load_target(
                &runtime,
                SeoTargetLoadRequest {
                    tenant_id: tenant,
                    default_locale: "en",
                    locale: "en",
                    target_id: hidden_category,
                    scope: SeoTargetLoadScope::PublicRoute,
                    channel_slug: None,
                },
            )
            .await
            .expect("hidden category SEO load")
            .is_none()
    );

    let topic_sitemap = topic_provider
        .sitemap_candidates(
            &runtime,
            SeoTargetSitemapRequest::independent(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
            ),
        )
        .await
        .expect("public topic sitemap must receive settings");
    assert_eq!(topic_sitemap.len(), 2);
    assert!(
        !topic_sitemap
            .iter()
            .any(|candidate| candidate.target_id == hidden_topic)
    );
    let category_sitemap = category_provider
        .sitemap_candidates(
            &runtime,
            SeoTargetSitemapRequest::independent(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
            ),
        )
        .await
        .expect("public category sitemap");
    assert_eq!(category_sitemap.len(), 3);
    assert!(
        !category_sitemap
            .iter()
            .any(|candidate| candidate.target_id == hidden_category)
    );

    let first_category_page = category_provider
        .list_bulk_summaries_page(&runtime, page_request(tenant, None))
        .await
        .expect("first public category SEO page");
    assert_eq!(first_category_page.items.len(), 1);
    assert_eq!(first_category_page.items[0].target_id, categories[0]);
    assert_eq!(
        first_category_page
            .next_cursor
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .unwrap(),
        Some(categories[0])
    );
    let second_category_page = category_provider
        .list_bulk_summaries_page(
            &runtime,
            page_request(tenant, first_category_page.next_cursor.as_deref()),
        )
        .await
        .expect("second public category SEO page");
    assert_eq!(second_category_page.items.len(), 1);
    assert_eq!(second_category_page.items[0].target_id, categories[2]);
    assert_eq!(
        second_category_page
            .next_cursor
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .unwrap(),
        Some(categories[2])
    );
    let last_category_page = category_provider
        .list_bulk_summaries_page(
            &runtime,
            page_request(tenant, second_category_page.next_cursor.as_deref()),
        )
        .await
        .expect("last public category SEO page");
    assert_eq!(last_category_page.items.len(), 1);
    assert_eq!(last_category_page.items[0].target_id, categories[3]);
    assert!(last_category_page.next_cursor.is_none());

    let first_topic_page = topic_provider
        .list_bulk_summaries_page(&runtime, page_request(tenant, None))
        .await
        .expect("first public topic SEO page");
    assert_eq!(first_topic_page.items.len(), 1);
    assert_eq!(
        first_topic_page.items[0].target_id,
        ordered_topics.items[0].id
    );
    assert_eq!(
        TopicListCursor::decode(
            first_topic_page
                .next_cursor
                .as_deref()
                .expect("public topic cursor")
        )
        .expect("topic cursor")
        .id,
        ordered_topics.items[0].id
    );
    let last_topic_page = topic_provider
        .list_bulk_summaries_page(
            &runtime,
            page_request(tenant, first_topic_page.next_cursor.as_deref()),
        )
        .await
        .expect("last public topic SEO page");
    assert_eq!(last_topic_page.items.len(), 1);
    assert_eq!(
        last_topic_page.items[0].target_id,
        ordered_topics.items[2].id
    );
    assert!(last_topic_page.next_cursor.is_none());

    // Same project, independent selected Web Channel projections. Reuse the
    // exact saved language without a write when another channel disables it.
    let a_id = Uuid::new_v4();
    let b_id = Uuid::new_v4();
    let make_policy = |slug: &str, channel_id, revision, enabled: &[&str]| {
        let has_fr = enabled.contains(&"fr");
        rustok_api::SiteLocaleAdmission::new(enabled.iter().copied(), "en".into())
            .with_channel_policy(
                rustok_api::ChannelPublicationScope {
                    tenant_id: tenant,
                    channel_id,
                    slug: slug.into(),
                    revision,
                },
                if has_fr {
                    [(
                        rustok_api::RuntimeLocale::new("fr-CA").unwrap(),
                        rustok_api::RuntimeLocale::new("fr").unwrap(),
                    )]
                    .into_iter()
                    .collect()
                } else {
                    Default::default()
                },
            )
            .unwrap()
    };
    let mut a = runtime.clone();
    let mut b = runtime.clone();
    a.publication = Some(make_policy("a", a_id, 1, &["en", "fr", "fr-CA"]));
    b.publication = Some(make_policy("b", b_id, 1, &["en", "fr", "fr-CA"]));
    let host_request = rustok_api::RequestContext {
        tenant_id: tenant,
        user_id: None,
        channel_id: Some(a_id),
        channel_slug: Some("a".into()),
        channel_resolution_source: None,
        locale: "en".into(),
        correlation_id: "forum-publication-route".into(),
    };
    let selected_route_locale = rustok_forum::ForumPublicationLocale::admit(
        storage,
        Some(&host_request),
        a.publication.as_ref(),
        Some("fr-CA"),
    )
    .unwrap();
    let category_routes = rustok_forum::ForumCategoryRouteService::new(runtime.db.clone())
        .with_port(rustok_distribution::in_process_forum_taxonomy_port(
            runtime.db.clone(),
        ));
    let en_category = category_routes
        .canonical_descriptor(storage, categories[0], "en", None)
        .await
        .unwrap();
    let raw_category = category_routes
        .resolve(storage, "fr-CA", &en_category.slug, Some("en"))
        .await
        .unwrap();
    let selected_category_route = selected_route_locale
        .category_route(&category_routes, storage, raw_category)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected_category_route.canonical.category_id, categories[0]);
    assert_eq!(selected_category_route.canonical.locale, "fr");
    assert_eq!(
        selected_category_route.disposition,
        rustok_forum::ForumCategoryRouteDisposition::Redirect
    );
    let topic_routes = rustok_forum::ForumTopicRouteService::new(runtime.db.clone());
    let french_route = topic_routes
        .canonical_descriptor(storage, visible_topic_id, "fr")
        .await
        .unwrap();
    let raw_topic = topic_routes
        .resolve(storage, "fr", &french_route.short_id, &french_route.slug)
        .await
        .unwrap();
    let exact_route_locale = rustok_forum::ForumPublicationLocale::admit(
        storage,
        Some(&host_request),
        a.publication.as_ref(),
        Some("fr"),
    )
    .unwrap();
    let exact_topic_route = exact_route_locale
        .topic_route(&topic_routes, storage, raw_topic)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exact_topic_route.canonical.unwrap(), french_route);
    assert!(
        rustok_forum::ForumPublicationLocale::admit(
            storage,
            Some(&host_request),
            Some(&make_policy("a", a_id, 2, &["en", "fr-CA"])),
            Some("fr")
        )
        .is_none()
    );

    // Exact storefront reads use the same selected policy before returning
    // localized body, revision identity and available-locale inventory.
    let selected_topic_read = |policy: Option<&rustok_api::SiteLocaleAdmission>| {
        ForumTopicAudienceReadService::new(runtime.db.clone(), runtime.event_bus.clone())
            .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
                runtime.db.clone(),
            ))
            .with_settings_providers(
                ForumSettingsProviders::default()
                    .with_static_reader(runtime.static_settings_reader.clone().unwrap()),
            )
            .with_publication_locales(policy)
    };
    let warm_topic = selected_topic_read(a.publication.as_ref())
        .get_public_storefront_visible_with_locale_fallback(
            storage,
            visible_topic_id,
            "fr-CA",
            Some("ru"),
            Some("a"),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(warm_topic.effective_locale, "fr");
    assert_eq!(warm_topic.title, "Sujet français");
    assert_eq!(warm_topic.body_plain_text, "Texte français");
    assert!(warm_topic.quote_revision_id.is_some());
    assert!(
        selected_topic_read(b.publication.as_ref())
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                visible_topic_id,
                "fr-CA",
                Some("ru"),
                Some("a")
            )
            .await
            .unwrap()
            .is_none()
    );
    let disabled = make_policy("a", a_id, 2, &["en", "fr-CA"]);
    let fallback_topic = selected_topic_read(Some(&disabled))
        .get_public_storefront_visible_with_locale_fallback(
            storage,
            visible_topic_id,
            "fr-CA",
            Some("ru"),
            Some("a"),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fallback_topic.effective_locale, "en");
    assert_eq!(fallback_topic.available_locales, ["en"]);
    assert_ne!(
        fallback_topic.quote_revision_id,
        warm_topic.quote_revision_id
    );
    assert!(
        selected_topic_read(Some(&disabled))
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                visible_topic_id,
                "fr",
                Some("ru"),
                Some("a")
            )
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        selected_topic_read(a.publication.as_ref())
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                hidden_topic,
                "en",
                Some("ru"),
                Some("a")
            )
            .await
            .unwrap()
            .is_none()
    );
    let restored = make_policy("a", a_id, 3, &["en", "fr", "fr-CA"]);
    let restored_topic = selected_topic_read(Some(&restored))
        .get_public_storefront_visible_with_locale_fallback(
            storage,
            visible_topic_id,
            "fr-CA",
            Some("ru"),
            Some("a"),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        restored_topic.quote_revision_id,
        warm_topic.quote_revision_id
    );
    assert_eq!(restored_topic.body_plain_text, warm_topic.body_plain_text);

    let providers: [(&dyn SeoTargetProvider, Uuid, &str); 2] = [
        (
            category_provider.as_ref(),
            categories[0],
            "Catégorie française",
        ),
        (topic_provider.as_ref(), visible_topic_id, "Sujet français"),
    ];
    for (provider, id, french_title) in providers {
        let request = SeoTargetLoadRequest {
            tenant_id: tenant,
            target_id: id,
            default_locale: "ru",
            locale: "fr-CA",
            scope: SeoTargetLoadScope::PublicRoute,
            channel_slug: Some("a"),
        };
        assert!(
            provider
                .load_target(&runtime, request)
                .await
                .unwrap()
                .is_none(),
            "missing selected policy"
        );
        assert!(
            provider.load_target(&b, request).await.unwrap().is_none(),
            "foreign selected channel"
        );
        assert!(
            provider
                .load_target(
                    &a,
                    SeoTargetLoadRequest {
                        tenant_id: Uuid::new_v4(),
                        ..request
                    }
                )
                .await
                .unwrap()
                .is_none(),
            "foreign storage policy"
        );
        let warm = provider.load_target(&a, request).await.unwrap().unwrap();
        assert_eq!(warm.effective_locale, "fr");
        assert_eq!(warm.requested_locale.as_deref(), Some("fr-CA"));
        assert_eq!(warm.title, french_title);
        assert!(warm.canonical_route.starts_with("/fr/forum/"));
        assert_eq!(
            warm.alternates
                .iter()
                .map(|item| item.locale.as_str())
                .collect::<Vec<_>>(),
            ["en", "fr"]
        );
        let old_route = warm.canonical_route;
        let route_request = SeoTargetRouteResolveRequest {
            tenant_id: tenant,
            default_locale: "ru",
            locale: "en",
            route: &old_route,
            channel_slug: Some("a"),
        };
        assert_eq!(
            provider
                .resolve_route(&a, route_request)
                .await
                .unwrap()
                .unwrap()
                .target_id,
            id
        );

        a.publication = Some(make_policy("a", a_id, 2, &["en", "fr-CA"]));
        let fallback = provider.load_target(&a, request).await.unwrap().unwrap();
        assert_eq!(fallback.effective_locale, "en");
        assert!(fallback.canonical_route.starts_with("/en/forum/"));
        assert_eq!(
            fallback
                .alternates
                .iter()
                .map(|item| item.locale.as_str())
                .collect::<Vec<_>>(),
            ["en"]
        );
        assert!(
            provider
                .load_target(
                    &a,
                    SeoTargetLoadRequest {
                        locale: "fr",
                        ..request
                    }
                )
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            provider
                .resolve_route(&a, route_request)
                .await
                .unwrap()
                .is_none(),
            "disabled route locale must not resolve from an enabled request"
        );
        let neighbor = provider
            .load_target(
                &b,
                SeoTargetLoadRequest {
                    channel_slug: Some("b"),
                    ..request
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(neighbor.title, french_title);
        let authoring = provider
            .load_target(
                &a,
                SeoTargetLoadRequest {
                    locale: "fr",
                    scope: SeoTargetLoadScope::Authoring,
                    ..request
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            authoring.title, french_title,
            "independent authoring keeps saved translation"
        );
        a.publication = Some(make_policy("a", a_id, 3, &["en", "fr", "fr-CA"]));
        let restored = provider.load_target(&a, request).await.unwrap().unwrap();
        assert_eq!(restored.canonical_route, old_route);
        assert_eq!(restored.title, french_title);
    }
    for (provider, id) in [
        (category_provider.as_ref(), hidden_category),
        (topic_provider.as_ref(), hidden_topic),
    ] {
        assert!(
            provider
                .load_target(
                    &a,
                    SeoTargetLoadRequest {
                        tenant_id: tenant,
                        target_id: id,
                        default_locale: "en",
                        locale: "en",
                        scope: SeoTargetLoadScope::PublicRoute,
                        channel_slug: Some("a"),
                    }
                )
                .await
                .unwrap()
                .is_none(),
            "selected language is not an audience grant"
        );
    }

    // A live selected feed must filter before cursor/lookahead, not after a
    // browser page. Use a French-only and an unrelated German-only topic.
    let author = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let writer = TopicService::new(runtime.db.clone(), runtime.event_bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            runtime.db.clone(),
        ))
        .with_settings_providers(settings.clone());
    let mut language_only = Vec::new();
    for (locale, title) in [("fr", "Un seul sujet français"), ("de", "Nur Deutsch")] {
        let row = writer
            .create(
                storage,
                author.clone(),
                CreateTopicInput {
                    locale: locale.into(),
                    category_id: categories[0],
                    title: title.into(),
                    slug: Some(format!("only-{locale}")),
                    body: rustok_api::RichTextDocument::single_paragraph(title),
                    metadata: serde_json::json!({}),
                    tags: vec![],
                    channel_slugs: None,
                },
            )
            .await
            .unwrap();
        language_only.push(row.id);
    }
    writer
        .update(
            storage,
            visible_topic_id,
            author,
            UpdateTopicInput {
                locale: "fr".into(),
                title: None,
                body: None,
                metadata: None,
                tags: Some(vec!["balise-francaise".into()]),
                channel_slugs: None,
            },
        )
        .await
        .unwrap();
    let list = |policy: &rustok_api::SiteLocaleAdmission| {
        ForumTopicAudienceListService::new(runtime.db.clone(), runtime.event_bus.clone())
            .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
                runtime.db.clone(),
            ))
            .with_settings_providers(settings.clone())
            .with_list_publication(Some(policy))
    };
    let list_filter = ListTopicsFilter {
        search: None,
        order: Default::default(),
        solved_only: false,
        tag_id: None,
        category_id: None,
        status: None,
        locale: Some("fr-CA".into()),
        after: None,
        per_page: 1,
    };
    let warm_policy = make_policy("a", a_id, 4, &["en", "fr", "fr-CA"]);
    let warm_list = list(&warm_policy);
    let mut filter = list_filter.clone();
    let mut warm_items = Vec::new();
    let mut first_cursor = None;
    loop {
        let page = warm_list
            .list_public_storefront_visible_with_locale_fallback(
                storage,
                filter.clone(),
                Some("ru"),
                Some("a"),
            )
            .await
            .unwrap();
        assert_eq!(page.items.len(), 1);
        warm_items.extend(page.items);
        if first_cursor.is_none() {
            first_cursor = page.next_cursor.clone();
        }
        let Some(after) = page.next_cursor else {
            break;
        };
        filter.after = Some(after);
    }
    assert_eq!(warm_items.len(), 3);
    assert!(
        warm_items
            .iter()
            .any(|item| item.id == language_only[0] && item.effective_locale == "fr")
    );
    assert!(
        !warm_items
            .iter()
            .any(|item| item.id == language_only[1] || item.id == hidden_topic)
    );
    let translated = warm_items
        .iter()
        .find(|item| item.id == visible_topic_id)
        .unwrap();
    assert_eq!(translated.title, "Sujet français");
    assert!(
        translated
            .tag_terms
            .iter()
            .any(|tag| tag.name == "balise-francaise")
    );
    let disabled_policy = make_policy("a", a_id, 5, &["en", "fr-CA"]);
    let disabled_list = list(&disabled_policy);
    assert!(
        disabled_list
            .list_public_storefront_visible_with_locale_fallback(
                storage,
                ListTopicsFilter {
                    after: first_cursor.clone(),
                    ..list_filter.clone()
                },
                Some("ru"),
                Some("a")
            )
            .await
            .is_err(),
        "cursor bound to previous Channel policy must be refused"
    );
    let fresh = disabled_list
        .list_public_storefront_visible_with_locale_fallback(
            storage,
            ListTopicsFilter {
                per_page: 10,
                ..list_filter.clone()
            },
            Some("ru"),
            Some("a"),
        )
        .await
        .unwrap();
    assert_eq!(fresh.items.len(), 2);
    assert!(fresh.next_cursor.is_none());
    assert!(
        fresh
            .items
            .iter()
            .all(|item| item.effective_locale == "en" && item.available_locales == ["en"])
    );
    let fallback_item = fresh
        .items
        .iter()
        .find(|item| item.id == visible_topic_id)
        .unwrap();
    assert!(
        fallback_item.tag_terms.is_empty(),
        "disabled Taxonomy label must not leak"
    );
    let search = disabled_list
        .list_public_storefront_visible_with_locale_fallback(
            storage,
            ListTopicsFilter {
                search: Some("français".into()),
                per_page: 10,
                ..list_filter.clone()
            },
            Some("ru"),
            Some("a"),
        )
        .await
        .unwrap();
    assert!(search.items.is_empty());
    assert!(search.next_cursor.is_none());
    let neighbor = list(b.publication.as_ref().unwrap())
        .list_public_storefront_visible_with_locale_fallback(
            storage,
            ListTopicsFilter {
                per_page: 10,
                ..list_filter.clone()
            },
            Some("ru"),
            Some("b"),
        )
        .await
        .unwrap();
    assert_eq!(neighbor.items.len(), 3);
    let restored_policy = make_policy("a", a_id, 6, &["en", "fr", "fr-CA"]);
    let restored = list(&restored_policy)
        .list_public_storefront_visible_with_locale_fallback(
            storage,
            ListTopicsFilter {
                per_page: 10,
                ..list_filter
            },
            Some("ru"),
            Some("a"),
        )
        .await
        .unwrap();
    assert_eq!(restored.items.len(), 3);
    assert!(
        restored
            .items
            .iter()
            .any(|item| item.id == language_only[0])
    );

    // Tree and flat/detail views share language admission and ancestry.
    // A child with an enabled translation must not become an orphan root
    // or appear in list/detail when its parent has only a disabled translation.
    let writer = CategoryService::new(runtime.db.clone()).with_taxonomy_port(
        rustok_distribution::in_process_forum_taxonomy_port(runtime.db.clone()),
    );
    let mut branch_ids = Vec::new();
    for (locale, name, slug, parent_id) in [
        ("fr", "Branche française", "branche-fr", None),
        ("en", "Child in English", "child-en", None),
        ("de", "Nur Deutsch", "category-de", None),
    ] {
        let parent_id = if slug == "child-en" {
            Some(branch_ids[0])
        } else {
            parent_id
        };
        let row = writer
            .create(
                storage,
                SecurityContext::new(UserRole::Admin, Some(admin_id)),
                CreateCategoryInput {
                    locale: locale.into(),
                    name: name.into(),
                    slug: slug.into(),
                    description: None,
                    icon: None,
                    color: None,
                    parent_id,
                    position: Some(0),
                    moderated: false,
                },
            )
            .await
            .unwrap();
        branch_ids.push(row.id);
    }
    let category_read = |policy: &rustok_api::SiteLocaleAdmission| {
        ForumCategoryAudienceReadService::new(runtime.db.clone())
            .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
                runtime.db.clone(),
            ))
            .with_settings_providers(settings.clone())
            .with_publication_locales(Some(policy))
    };
    let current_policy = make_policy("a", a_id, 7, &["en", "fr", "fr-CA"]);
    let current_categories = category_read(&current_policy);
    let warm_tree = current_categories
        .tree_public_storefront_visible_with_locale_fallback(storage, "fr-CA", Some("ru"))
        .await
        .unwrap();
    assert_eq!(warm_tree.total_nodes, 5);
    assert_eq!(warm_tree.max_depth, 1);
    let branch = warm_tree
        .roots
        .iter()
        .find(|node| node.id == branch_ids[0])
        .unwrap();
    assert_eq!(branch.effective_locale, "fr");
    assert_eq!(branch.children_count, 1);
    assert_eq!(branch.children[0].id, branch_ids[1]);
    assert_eq!(branch.children[0].effective_locale, "en");
    assert!(!warm_tree.roots.iter().any(|node| node.id == branch_ids[2]));
    let mut flat_ids = BTreeSet::new();
    for page_no in 1..=5 {
        let page = current_categories
            .list_public_storefront_visible_with_locale_fallback(
                storage,
                "fr-CA",
                page_no,
                1,
                Some("ru"),
            )
            .await
            .unwrap();
        assert_eq!(page.total, 5);
        assert_eq!(page.items.len(), 1);
        assert!(flat_ids.insert(page.items[0].id));
    }
    assert!(flat_ids.contains(&branch_ids[0]) && flat_ids.contains(&branch_ids[1]));
    assert!(!flat_ids.contains(&branch_ids[2]) && !flat_ids.contains(&hidden_category));
    let closed_policy = make_policy("a", a_id, 8, &["en", "fr-CA"]);
    let closed_categories = category_read(&closed_policy);
    let closed_tree = closed_categories
        .tree_public_storefront_visible_with_locale_fallback(storage, "fr-CA", Some("ru"))
        .await
        .unwrap();
    assert_eq!(closed_tree.total_nodes, 3);
    assert_eq!(closed_tree.max_depth, 0);
    assert!(
        closed_tree
            .roots
            .iter()
            .all(|node| node.effective_locale == "en" && node.available_locales == ["en"])
    );
    let closed_page = closed_categories
        .list_public_storefront_visible_with_locale_fallback(storage, "fr-CA", 1, 10, Some("ru"))
        .await
        .unwrap();
    assert_eq!(closed_page.total, 3);
    assert_eq!(closed_page.items.len(), 3);
    assert!(
        closed_page
            .items
            .iter()
            .all(|item| !branch_ids.contains(&item.id))
    );
    assert!(matches!(
        closed_categories
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                branch_ids[1],
                "fr-CA",
                Some("ru"),
            )
            .await,
        Err(rustok_forum::ForumError::CategoryNotFound(_))
    ));
    let neighbor = category_read(b.publication.as_ref().unwrap())
        .tree_public_storefront_visible_with_locale_fallback(storage, "fr-CA", Some("ru"))
        .await
        .unwrap();
    assert_eq!(neighbor.total_nodes, 5);
    let restored_policy = make_policy("a", a_id, 9, &["en", "fr", "fr-CA"]);
    let restored_tree = category_read(&restored_policy)
        .tree_public_storefront_visible_with_locale_fallback(storage, "fr-CA", Some("ru"))
        .await
        .unwrap();
    assert_eq!(restored_tree.total_nodes, 5);
    assert_eq!(
        restored_tree
            .roots
            .iter()
            .find(|node| node.id == branch_ids[0])
            .unwrap()
            .name,
        "Branche française"
    );
    let owner_read = ForumCategoryAudienceReadService::new(runtime.db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            runtime.db.clone(),
        ))
        .with_settings_providers(settings.clone());
    assert_eq!(
        owner_read
            .get_public_storefront_visible_with_locale_fallback(storage, branch_ids[0], "fr", None,)
            .await
            .unwrap()
            .name,
        "Branche française"
    );

    // Reply pagination and localized relation revision derive from the same
    // selected Channel proof and owner snapshot, not the Tenant default.
    use rustok_forum::{
        CreateReplyInput, ForumReplyAudienceReadService, ListRepliesFilter, ReplyService,
        ReplyStatus, UpdateReplyInput,
    };
    let reply_writer = ReplyService::new(runtime.db.clone(), runtime.event_bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            runtime.db.clone(),
        ))
        .with_settings_providers(settings.clone());
    let author = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let mut reply_ids = Vec::new();
    for (locale, content) in [
        ("fr", "Réponse française"),
        ("de", "Deutsche Antwort"),
        ("en", "English answer"),
        ("en", "Last answer"),
    ] {
        let reply = reply_writer
            .create(
                storage,
                author.clone(),
                visible_topic_id,
                CreateReplyInput {
                    locale: locale.into(),
                    content: rustok_api::RichTextDocument::single_paragraph(content),
                    parent_reply_id: None,
                },
            )
            .await
            .unwrap();
        reply_ids.push(reply.id);
    }
    let translated = reply_writer
        .update(
            storage,
            reply_ids[2],
            author.clone(),
            UpdateReplyInput {
                locale: "fr".into(),
                content: Some(rustok_api::RichTextDocument::single_paragraph(
                    "Réponse traduite",
                )),
            },
        )
        .await
        .unwrap();
    let english = reply_writer
        .get(storage, author.clone(), reply_ids[2], "en")
        .await
        .unwrap();
    assert_ne!(translated.quote_revision_id, english.quote_revision_id);
    let reader = |policy: &rustok_api::SiteLocaleAdmission| {
        ForumReplyAudienceReadService::new(runtime.db.clone(), runtime.event_bus.clone())
            .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
                runtime.db.clone(),
            ))
            .with_settings_providers(settings.clone())
            .with_publication_locales(Some(policy))
    };
    let warm = make_policy("a", a_id, 10, &["en", "fr", "fr-CA"]);
    let closed = make_policy("a", a_id, 11, &["en", "fr-CA"]);
    let filter = ListRepliesFilter {
        locale: Some("fr-CA".into()),
        per_page: 1,
        after: None,
    };
    let statuses = [ReplyStatus::Approved];
    let first = reader(&warm)
        .list_public_storefront_visible_with_locale_fallback(
            storage,
            visible_topic_id,
            filter.clone(),
            Some("de"),
            Some("a"),
            Some(&statuses),
        )
        .await
        .unwrap();
    assert_eq!(first.items[0].id, reply_ids[0]);
    let cursor = first.next_cursor.expect("selected next page");
    let next = ListRepliesFilter {
        after: Some(cursor),
        ..filter.clone()
    };
    let second = reader(&warm)
        .list_public_storefront_visible_with_locale_fallback(
            storage,
            visible_topic_id,
            next.clone(),
            None,
            Some("a"),
            Some(&statuses),
        )
        .await
        .unwrap();
    assert_eq!(second.items[0].id, reply_ids[2]);
    assert_eq!(second.items[0].effective_locale, "fr");
    assert_eq!(
        second.items[0].quote_revision_id,
        translated.quote_revision_id
    );
    assert!(
        reader(&closed)
            .list_public_storefront_visible_with_locale_fallback(
                storage,
                visible_topic_id,
                next.clone(),
                None,
                Some("a"),
                Some(&statuses)
            )
            .await
            .is_err()
    );
    assert!(
        reader(b.publication.as_ref().unwrap())
            .list_public_storefront_visible_with_locale_fallback(
                storage,
                visible_topic_id,
                next,
                None,
                Some("b"),
                Some(&statuses)
            )
            .await
            .is_err()
    );
    let first_closed = reader(&closed)
        .list_public_storefront_visible_with_locale_fallback(
            storage,
            visible_topic_id,
            filter,
            Some("fr"),
            Some("a"),
            Some(&statuses),
        )
        .await
        .unwrap();
    assert_eq!(first_closed.items[0].id, reply_ids[2]);
    assert_eq!(first_closed.items[0].effective_locale, "en");
    assert_eq!(
        first_closed.items[0].quote_revision_id,
        english.quote_revision_id
    );
    assert_eq!(first_closed.items[0].available_locales, vec!["en"]);
    assert!(
        reader(&closed)
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                reply_ids[0],
                "fr-CA",
                None,
                Some("a"),
                Some(&statuses)
            )
            .await
            .unwrap()
            .is_none()
    );
    let restored = make_policy("a", a_id, 12, &["en", "fr", "fr-CA"]);
    let exact = reader(&restored)
        .get_public_storefront_visible_with_locale_fallback(
            storage,
            reply_ids[2],
            "fr-CA",
            None,
            Some("a"),
            Some(&statuses),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exact.quote_revision_id, translated.quote_revision_id);
    assert_eq!(
        reply_writer
            .get(storage, author, reply_ids[0], "fr")
            .await
            .unwrap()
            .effective_locale,
        "fr"
    );

    // Historical quotes assert their exact saved locale, rather than
    // substituting an enabled fallback for the pinned revision.
    let relation_revision = translated
        .quote_revision_id
        .as_ref()
        .unwrap()
        .parse::<i64>()
        .unwrap();
    let target = rustok_forum::ForumContentTarget::reply(reply_ids[2]);
    let quote_reader = |policy: &rustok_api::SiteLocaleAdmission| {
        rustok_forum::ForumQuoteContentReadService::new(runtime.db.clone(), None)
            .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
                runtime.db.clone(),
            ))
            .with_settings_providers(settings.clone())
            .with_publication_locales(Some(policy))
    };
    let selected = quote_reader(&warm)
        .resolve_public_storefront_visible(tenant, target, relation_revision, "fr", Some("a"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.locale, "fr");
    assert_eq!(selected.content_plain_text, "Réponse traduite");
    assert!(
        quote_reader(&closed)
            .resolve_public_storefront_visible(tenant, target, relation_revision, "fr", Some("a"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        quote_reader(&closed)
            .resolve_public_storefront_visible(tenant, target, relation_revision, "en", Some("a"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        quote_reader(&warm)
            .resolve_public_storefront_visible(tenant, target, relation_revision, "fr", Some("b"))
            .await
            .unwrap()
            .is_none()
    );
    let restored_quote = quote_reader(&restored)
        .resolve_public_storefront_visible(tenant, target, relation_revision, "fr", Some("a"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.snapshot_id, restored_quote.snapshot_id);

    // Same selected owner for the page-builder widget's list, detail and
    // reply continuation, including the bounded offset count.
    let widget = |policy: &rustok_api::SiteLocaleAdmission| {
        rustok_forum::ForumWidgetPreviewService::new(
            runtime.db.clone(),
            runtime.event_bus.clone(),
            None,
        )
        .with_settings_providers(settings.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            runtime.db.clone(),
        ))
        .with_publication_locales(Some(policy))
    };
    let widget_context = |channel: &str| {
        rustok_api::PortContext::new(
            tenant.to_string(),
            rustok_api::PortActor::user(admin_id.to_string()),
            "fr-CA",
            "widget-publication",
        )
        .with_channel(channel.to_owned())
        .with_deadline(std::time::Duration::from_secs(30))
    };
    let widget_input = |ty: &str, props| rustok_forum::PreviewForumWidgetInput {
        widget_type: ty.to_owned(),
        props,
    };
    let admin = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let rustok_forum::ForumWidgetPreviewPayload::TopicList(warm_list) = widget(&warm)
        .preview(
            storage,
            admin.clone(),
            widget_context("a"),
            Some("de"),
            widget_input(
                "forum.topic_list",
                serde_json::json!({"category_id": categories[0], "page": 1, "per_page": 100}),
            ),
        )
        .await
        .unwrap()
        .payload
        .unwrap()
    else {
        panic!("expected topic list");
    };
    let rustok_forum::ForumWidgetPreviewPayload::TopicList(closed_list) = widget(&closed)
        .preview(
            storage,
            admin.clone(),
            widget_context("a"),
            Some("de"),
            widget_input(
                "forum.topic_list",
                serde_json::json!({"category_id": categories[0], "page": 1, "per_page": 100}),
            ),
        )
        .await
        .unwrap()
        .payload
        .unwrap()
    else {
        panic!("expected topic list");
    };
    assert_eq!(warm_list.total, closed_list.total + 1);
    assert!(
        warm_list
            .items
            .iter()
            .any(|item| item.id == language_only[0])
    );
    assert!(
        closed_list
            .items
            .iter()
            .all(|item| item.id != language_only[0] && item.id != language_only[1])
    );
    let rustok_forum::ForumWidgetPreviewPayload::TopicList(page_two) = widget(&warm)
        .preview(
            storage,
            admin.clone(),
            widget_context("a"),
            None,
            widget_input(
                "forum.topic_list",
                serde_json::json!({"category_id": categories[0], "page": 2, "per_page": 1}),
            ),
        )
        .await
        .unwrap()
        .payload
        .unwrap()
    else {
        panic!("expected topic list");
    };
    assert_eq!(page_two.total, warm_list.total);
    assert_eq!(page_two.items[0].id, warm_list.items[1].id);
    assert!(
        widget(&closed)
            .preview(
                storage,
                admin.clone(),
                widget_context("a"),
                None,
                widget_input(
                    "forum.topic_detail",
                    serde_json::json!({"topic_id": visible_topic_id, "locale": "fr"})
                )
            )
            .await
            .is_err()
    );
    let rustok_forum::ForumWidgetPreviewPayload::ReplyStream(stream) = widget(&warm)
        .preview(
            storage,
            admin.clone(),
            widget_context("a"),
            None,
            widget_input(
                "forum.reply_stream",
                serde_json::json!({"topic_id": visible_topic_id, "per_page": 1}),
            ),
        )
        .await
        .unwrap()
        .payload
        .unwrap()
    else {
        panic!("expected reply stream");
    };
    assert_eq!(stream.items[0].id, reply_ids[0]);
    let cursor = stream.next_cursor.unwrap();
    let continuation = widget_input(
        "forum.reply_stream",
        serde_json::json!({"topic_id": visible_topic_id, "per_page": 1, "after": cursor}),
    );
    let rustok_forum::ForumWidgetPreviewPayload::ReplyStream(next) = widget(&warm)
        .preview(
            storage,
            admin.clone(),
            widget_context("a"),
            None,
            continuation.clone(),
        )
        .await
        .unwrap()
        .payload
        .unwrap()
    else {
        panic!("expected reply continuation");
    };
    assert_eq!(next.items[0].id, reply_ids[2]);
    assert_eq!(
        next.items[0].quote_revision_id,
        translated.quote_revision_id
    );
    assert!(
        widget(&closed)
            .preview(
                storage,
                admin.clone(),
                widget_context("a"),
                None,
                continuation
            )
            .await
            .is_err()
    );
    assert!(
        widget(&warm)
            .preview(
                storage,
                admin,
                widget_context("b"),
                None,
                widget_input("forum.topic_list", serde_json::json!({}))
            )
            .await
            .is_err()
    );

    let channel_topic = TopicService::new(runtime.db.clone(), runtime.event_bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            runtime.db.clone(),
        ))
        .with_settings_providers(settings.clone())
        .create(
            storage,
            SecurityContext::new(UserRole::Admin, Some(admin_id)),
            CreateTopicInput {
                locale: "fr".into(),
                category_id: categories[0],
                title: "Sujet limité au canal A".into(),
                slug: Some("only-channel-a".into()),
                body: rustok_api::RichTextDocument::single_paragraph("Canal A"),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: Some(vec!["a".into()]),
            },
        )
        .await
        .unwrap();
    let snapshot = |policy: &rustok_api::SiteLocaleAdmission| {
        let mut selected = runtime.clone();
        selected.publication = Some(policy.clone());
        selected
    };
    let selected_a = snapshot(&warm);
    let disabled_a = snapshot(&closed);
    let neighbor = b.publication.as_ref().unwrap();
    let selected_b = snapshot(neighbor);
    let warm_request = SeoTargetSitemapRequest::selected(storage, &warm).unwrap();
    let disabled_request = SeoTargetSitemapRequest::selected(storage, &closed).unwrap();
    let neighbor_request = SeoTargetSitemapRequest::selected(storage, neighbor).unwrap();
    let warm_topics = topic_provider
        .sitemap_candidates(&selected_a, warm_request)
        .await
        .unwrap();
    assert!(
        warm_topics
            .iter()
            .any(|item| item.target_id == language_only[0] && item.locale == "fr")
    );
    assert!(
        warm_topics
            .iter()
            .any(|item| item.target_id == channel_topic.id && item.locale == "fr")
    );
    assert!(
        warm_topics
            .iter()
            .all(|item| item.target_id != language_only[1] && item.target_id != hidden_topic)
    );
    let closed_topics = topic_provider
        .sitemap_candidates(&disabled_a, disabled_request)
        .await
        .unwrap();
    assert!(
        closed_topics
            .iter()
            .all(|item| item.target_id != language_only[0] && item.target_id != channel_topic.id)
    );
    assert!(closed_topics.iter().all(|item| closed.admits(&item.locale)
        && item.alternates.iter().all(|alt| closed.admits(&alt.locale))));
    let neighboring_topics = topic_provider
        .sitemap_candidates(&selected_b, neighbor_request)
        .await
        .unwrap();
    assert!(
        neighboring_topics
            .iter()
            .any(|item| item.target_id == language_only[0])
    );
    assert!(
        neighboring_topics
            .iter()
            .all(|item| item.target_id != channel_topic.id)
    );
    assert!(
        topic_provider
            .sitemap_candidates(&disabled_a, warm_request)
            .await
            .is_err(),
        "old revision must not be admitted"
    );
    assert!(
        topic_provider
            .sitemap_candidates(&selected_b, warm_request)
            .await
            .is_err(),
        "foreign Channel must not be admitted"
    );
    assert!(
        topic_provider
            .sitemap_candidates(&selected_a, SeoTargetSitemapRequest::independent(storage))
            .await
            .is_err(),
        "selected runtime cannot become independent"
    );
    let warm_categories = category_provider
        .sitemap_candidates(&selected_a, warm_request)
        .await
        .unwrap();
    assert!(
        warm_categories
            .iter()
            .any(|item| item.target_id == branch_ids[0])
    );
    let closed_categories = category_provider
        .sitemap_candidates(&disabled_a, disabled_request)
        .await
        .unwrap();
    assert!(
        closed_categories
            .iter()
            .all(|item| item.target_id != branch_ids[0] && item.target_id != branch_ids[1])
    );
    let restored_a = snapshot(&restored);
    let restored_topics = topic_provider
        .sitemap_candidates(
            &restored_a,
            SeoTargetSitemapRequest::selected(storage, &restored).unwrap(),
        )
        .await
        .unwrap();
    assert!(
        restored_topics
            .iter()
            .any(|item| item.target_id == channel_topic.id)
    );
    // A selected batch is neither an existence oracle nor permission to
    // accept malformed owner receipts. Reject substituted or incomplete IDs.
    struct InvalidSitemapBatch(u8);
    #[async_trait]
    impl SeoTargetProvider for InvalidSitemapBatch {
        fn slug(&self) -> rustok_seo_targets::SeoTargetSlug {
            rustok_seo_targets::SeoTargetSlug::new("forum-topic").unwrap()
        }
        fn display_name(&self) -> &'static str {
            "Invalid test owner"
        }
        fn owner_module_slug(&self) -> &'static str {
            "forum"
        }
        fn capabilities(&self) -> rustok_seo_targets::SeoTargetCapabilities {
            rustok_seo_targets::SeoTargetCapabilities::new(false, true, false, true)
        }
        async fn load_target(
            &self,
            _runtime: &SeoTargetRuntimeContext,
            _request: SeoTargetLoadRequest<'_>,
        ) -> rustok_seo_targets::SeoTargetResult<Option<rustok_seo_targets::SeoLoadedTargetRecord>>
        {
            panic!("selected materializer must use the batched owner")
        }
        async fn load_targets(
            &self,
            _runtime: &SeoTargetRuntimeContext,
            request: rustok_seo_targets::SeoTargetLoadTargetsRequest<'_>,
        ) -> rustok_seo_targets::SeoTargetResult<
            Vec<(Uuid, Option<rustok_seo_targets::SeoLoadedTargetRecord>)>,
        > {
            let id = request.target_ids[0];
            Ok(match self.0 {
                0 => vec![],
                1 => vec![(id, None), (id, None)],
                _ => vec![(Uuid::new_v4(), None)],
            })
        }
    }
    for mode in 0..3 {
        assert!(
            warm_request
                .materialize_selected(&InvalidSitemapBatch(mode), &selected_a, &[visible_topic_id])
                .await
                .is_err()
        );
    }
    assert!(
        warm_request
            .materialize_selected(
                &InvalidSitemapBatch(0),
                &selected_a,
                &[visible_topic_id, visible_topic_id]
            )
            .await
            .is_err()
    );
    assert!(
        warm_request
            .materialize_selected(
                &InvalidSitemapBatch(0),
                &selected_a,
                &(0..101).map(|_| Uuid::new_v4()).collect::<Vec<_>>()
            )
            .await
            .is_err()
    );

    runtime.static_settings_reader = None;
    assert!(
        topic_provider
            .sitemap_candidates(
                &runtime,
                SeoTargetSitemapRequest::independent(
                    rustok_api::StorageScope::try_from(tenant).unwrap()
                ),
            )
            .await
            .is_err()
    );
    assert!(
        topic_provider
            .load_target(
                &runtime,
                SeoTargetLoadRequest {
                    tenant_id: tenant,
                    default_locale: "en",
                    locale: "en",
                    target_id: ordered_topics.items[0].id,
                    scope: SeoTargetLoadScope::PublicRoute,
                    channel_slug: None,
                },
            )
            .await
            .is_err()
    );
    assert!(
        topic_provider
            .load_target(
                &runtime,
                SeoTargetLoadRequest {
                    tenant_id: tenant,
                    default_locale: "en",
                    locale: "en",
                    target_id: hidden_topic,
                    scope: SeoTargetLoadScope::Authoring,
                    channel_slug: None,
                },
            )
            .await
            .expect("authoring SEO must not depend on a public settings reader")
            .is_some()
    );
}
