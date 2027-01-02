use std::sync::Arc;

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
    ForumCategoryAudiencePolicyService, ForumModule, ForumSettingsProviders,
    ForumTopicAudienceListService, ForumTopicAudiencePolicyService, ForumTopicAudienceReadService,
    ListTopicsFilter, SetForumCategoryAudiencePolicyInput, SetForumTopicAudiencePolicyInput,
    TopicListCursor, TopicService, UpdateCategoryInput, UpdateTopicInput,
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
            SeoTargetSitemapRequest {
                tenant_id: tenant,
                default_locale: "en",
            },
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
            SeoTargetSitemapRequest {
                tenant_id: tenant,
                default_locale: "en",
            },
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

    runtime.static_settings_reader = None;
    assert!(
        topic_provider
            .sitemap_candidates(
                &runtime,
                SeoTargetSitemapRequest {
                    tenant_id: tenant,
                    default_locale: "en",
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
