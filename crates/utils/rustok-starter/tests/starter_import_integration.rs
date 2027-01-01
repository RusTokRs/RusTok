use std::error::Error;
use std::sync::Arc;

use chrono::Utc;
use rustok_api::HostRuntimeContext;
use rustok_blog::{BlogPostStatus, PostService};
use rustok_channel::homepage_assignments::{
    ChannelHomepages, HomepageEdit, in_process_homepage_read_port,
};
use rustok_channel::{ChannelModule, ChannelService};
use rustok_core::{MigrationSource, SecurityContext};
use rustok_forum::TopicService;
use rustok_forum::dto::ListTopicsFilter;
use rustok_navigation::services::MenuBindingService;
use rustok_navigation::{MenuLocation, NavigationModule};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_pages::PageStatus;
use rustok_pages::dto::{CreatePageInput, PageTranslationInput};
use rustok_pages::services::PageService;
use rustok_pages::{ChannelHomepageSelection, PagesModule};
use rustok_starter::{StarterEngine, default_starter};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

async fn setup_db(tenant_id: Uuid, bilingual: bool) -> TestResult<(DatabaseConnection, Uuid)> {
    let database_url = format!(
        "sqlite:file:starter_integration_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;

    // 1. Core tenant tables expected by platform checks
    db.execute_raw(Statement::from_string(
        DbBackend::Sqlite,
        "CREATE TABLE tenants (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            slug TEXT NOT NULL UNIQUE,
            domain TEXT NULL UNIQUE,
            settings TEXT NOT NULL DEFAULT '{}',
            default_locale TEXT NOT NULL DEFAULT 'en',
            is_active BOOLEAN NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )"
        .to_string(),
    ))
    .await?;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants (id, name, slug) VALUES (?, 'Demo', 'demo')",
        [tenant_id.into()],
    ))
    .await?;

    db.execute_raw(Statement::from_string(
        DbBackend::Sqlite,
        "CREATE TABLE users (id TEXT NOT NULL, tenant_id TEXT NOT NULL, PRIMARY KEY (id), UNIQUE (tenant_id, id))".to_string(),
    ))
    .await?;

    let now = Utc::now();
    db.execute_raw(Statement::from_string(
        DbBackend::Sqlite,
        "CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, \
            id TEXT PRIMARY KEY NOT NULL, \
            tenant_id TEXT NOT NULL, \
            module_slug TEXT NOT NULL, \
            enabled INTEGER NOT NULL, \
            settings TEXT NOT NULL, \
            created_at TEXT NOT NULL, \
            updated_at TEXT NOT NULL\
        )"
        .to_string(),
    ))
    .await?;
    db.execute_unprepared(
        "CREATE VIEW IF NOT EXISTS tenant_identity_keys AS SELECT id FROM tenants",
    )
    .await?;

    for slug in [
        "pages",
        "page_builder",
        "blog",
        "forum",
        "navigation",
        "taxonomy",
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
            [
                Uuid::new_v4().into(),
                tenant_id.into(),
                slug.into(),
                1i32.into(),
                "{\"builder\":{\"publish\":{\"enabled\":true}}}".into(),
                now.to_rfc3339().into(),
                now.to_rfc3339().into(),
            ],
        ))
        .await?;
    }

    // 2. Run migrations for all affected domain modules
    let manager = SchemaManager::new(&db);
    db.execute_unprepared(
        "CREATE TABLE oauth_apps (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL REFERENCES tenants(id) ON DELETE CASCADE, UNIQUE (tenant_id, id))",
    ).await?;
    for migration in OutboxModule.migrations() {
        migration.up(&manager).await?;
    }

    flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
    for migration in ChannelModule.migrations() {
        migration.up(&manager).await?;
    }
    for migration in TaxonomyModule.migrations() {
        migration.up(&manager).await?;
    }
    for migration in PagesModule.migrations() {
        migration.up(&manager).await?;
    }
    for migration in rustok_blog::BlogModule.migrations() {
        migration.up(&manager).await?;
    }
    for migration in rustok_forum::ForumModule.migrations() {
        migration.up(&manager).await?;
    }
    for migration in NavigationModule.migrations() {
        migration.up(&manager).await?;
    }

    // Use the real initial channel slug ("default"), not a test-only "web".
    let channels = ChannelService::new(db.clone());
    channels.ensure_initial_default_channel(tenant_id).await?;
    let channel_id = channels
        .get_default_channel(tenant_id)
        .await?
        .expect("default channel")
        .channel
        .id;

    if bilingual {
        let languages =
            rustok_channel::locale_policy::in_process_channel_locale_policy_port(db.clone(), None);
        languages
            .replace_publication_locale_policy(
                rustok_api::PortContext::new(
                    tenant_id.to_string(),
                    rustok_api::PortActor::user(Uuid::new_v4().to_string()),
                    "en",
                    "starter-fixture-language",
                )
                .with_claim(rustok_channel_ports::CHANNEL_LOCALE_POLICY_WRITE_CLAIM)
                .with_deadline(std::time::Duration::from_secs(2)),
                channel_id,
                rustok_channel_ports::ReplaceChannelLocalePolicy {
                    expected_revision: 0,
                    policy: rustok_channel_ports::ChannelLocalePolicy {
                        default_locale: rustok_api::RuntimeLocale::new("en")?,
                        locales: vec![
                            rustok_api::RuntimeLocale::new("en")?,
                            rustok_api::RuntimeLocale::new("ru")?,
                        ],
                        fallbacks: Default::default(),
                    },
                },
            )
            .await?;
    }

    Ok((db, channel_id))
}

#[tokio::test]
async fn test_starter_engine_import_default_blueprint_and_verify_storefront_visibility()
-> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let (db, channel_id) = setup_db(tenant_id, true).await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let blog_taxonomy = rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone());
    let forum_taxonomy = rustok_distribution::in_process_forum_taxonomy_port(db.clone());
    let builder_host = rustok_core::ModuleRegistry::new()
        .register(rustok_page_builder::PageBuilderModule::new())
        .build_runtime_extensions()?
        .apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
    let engine = StarterEngine::new(db.clone(), event_bus.clone())
        .with_page_builder_host(&builder_host)
        .with_blog_taxonomy_port(blog_taxonomy.clone())
        .with_forum_taxonomy_port(forum_taxonomy.clone());
    let blueprint = default_starter();

    // The importer must reject a fabricated/missing author before any writes.
    assert!(matches!(
        engine
            .import_blueprint(tenant_id, &SecurityContext::system(), &blueprint)
            .await,
        Err(rustok_starter::StarterError::Validation(_))
    ));
    let author_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO users (id, tenant_id) VALUES (?, ?)",
        [author_id.into(), tenant_id.into()],
    ))
    .await?;
    let mut security = SecurityContext::system();
    security.user_id = Some(author_id);
    // Unpublishable source must fail before categories or a draft are
    // written. The subsequent valid import proves no earlier owner writes.
    let mut invalid = blueprint.clone();
    invalid.content.pages.as_mut().unwrap()[0].body.document["styles"] = serde_json::json!([
        {"selectors":[{"name":"demo-unbound","type":2}],"style":{"color":"red"}}
    ]);
    assert!(matches!(
        engine
            .import_blueprint(tenant_id, &security, &invalid)
            .await,
        Err(rustok_starter::StarterError::Pages(_))
    ));

    let report = engine
        .import_blueprint(tenant_id, &security, &blueprint)
        .await?;

    assert_eq!(report.tenant_id, tenant_id);
    assert_eq!(report.blueprint_id, "default-starter");
    assert_eq!(report.pages_created, 1);
    assert_eq!(report.blog_categories_created, 3);
    assert_eq!(report.blog_posts_created, 5);
    assert_eq!(report.forum_categories_created, 4);
    assert_eq!(report.forum_topics_created, 4);
    assert_eq!(report.forum_replies_created, 2);
    assert_eq!(report.menus_created, 1);
    assert_eq!(report.skipped_existing, 0);

    // 1. Verify Page is published and queryable by slug with storefront locale fallback
    let channel = ChannelService::new(db.clone())
        .get_channel_for_tenant(tenant_id, channel_id)
        .await?;
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(in_process_homepage_read_port(db.clone()));
    let page_service =
        PageService::new(db.clone(), event_bus.clone()).with_homepage_channel_host(Some(&host));
    let page = page_service
        .get_by_slug_with_locale_fallback(tenant_id, SecurityContext::system(), "ru", "home", None)
        .await?
        .expect("Home page should be found and published");

    assert_eq!(page.status, PageStatus::Published);
    assert!(page.published_at.is_some());
    let profile = ChannelHomepages::from_channel_settings(&channel.settings)?;
    let page_id = page.id;
    for (locale, expected) in [
        ("en", "One platform. Many solutions."),
        ("ru", "Одна платформа. Множество решений."),
    ] {
        assert_eq!(profile.explicit(None, locale, "site"), Some(page_id));
        let root = page_service
            .storefront_home(
                tenant_id,
                locale,
                "en",
                Some(&ChannelHomepageSelection {
                    id: channel_id,
                    slug: channel.slug.clone(),
                    web_domain: None,
                }),
            )
            .await?
            .expect("assigned site root must deliver an exact published artifact");
        assert_eq!(root.landing.page_id, page_id);
        assert_eq!(root.landing.locale, locale);
        assert!(root.landing.body_html.contains(expected));
        // An explicit language document must not navigate through the tenant
        // default language when following its authored section links.
        for section in ["blog", "forum"] {
            assert!(
                root.landing
                    .body_html
                    .contains(&format!("href=\"/{locale}/modules/{section}\""))
            );
            assert!(
                !root
                    .landing
                    .body_html
                    .contains(&format!("href=\"/modules/{section}\""))
            );
        }
        // Fly owns the published component hook; GrapesJS editor classes
        // are not a promise of the static public HTML contract.
        assert!(
            root.landing
                .body_html
                .contains("data-fly-style-id=\"hero-section\"")
        );
        let hero_css = root
            .landing
            .css
            .split_once("[data-fly-style-id=\"hero-section\"]{")
            .and_then(|(_, suffix)| suffix.split_once('}'))
            .map(|(declarations, _)| declarations)
            .expect("hero must have its own published CSS rule");
        assert!(
            hero_css
                .split(';')
                .any(|declaration| declaration == "background-color:#102434")
        );
    }

    // 2. Verify Blog Posts are published and accessible
    let post_service =
        PostService::new(db.clone(), event_bus.clone()).with_taxonomy_port(blog_taxonomy);
    let post = post_service
        .get_post_by_slug(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            SecurityContext::system(),
            "ru",
            "welcome-to-rustok",
        )
        .await?
        .expect("Blog post should be found and published");
    assert_eq!(post.slug, "welcome-to-rustok");
    assert_eq!(post.status, BlogPostStatus::Published);
    assert_eq!(post.author_id, author_id);
    assert!(post.category_name.is_some());
    assert!(post.tags.iter().any(|tag| tag == "release"));

    // 3. Verify Forum Topics are listed
    let topic_service =
        TopicService::new(db.clone(), event_bus.clone()).with_taxonomy_port(forum_taxonomy);
    let page = topic_service
        .list(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            SecurityContext::system(),
            ListTopicsFilter {
                per_page: 20,
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(page.items.len(), 4);
    assert!(
        page.items
            .iter()
            .all(|topic| topic.author_id == Some(author_id))
    );
    assert!(page.items.iter().any(|topic| topic.is_pinned));
    assert!(
        page.items
            .iter()
            .any(|topic| topic.solution_reply_id.is_some())
    );
    assert!(page.next_cursor.is_none());

    // 4. Verify Navigation Menu is bound to default channel and active
    let binding_service = MenuBindingService::new(db.clone());
    let active_header = binding_service
        .get_active(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            SecurityContext::system(),
            channel_id,
            MenuLocation::Header,
            "ru",
        )
        .await?
        .expect("Header menu should be bound and active for default channel");

    assert_eq!(active_header.items.len(), 3);
    assert_eq!(active_header.items[0].url, "/");
    assert_eq!(active_header.items[1].url, "/modules/blog");
    assert_eq!(active_header.items[2].url, "/modules/forum");

    // 5. Verify Idempotency: Re-running import should not fail and should skip existing
    let report_second_run = engine
        .import_blueprint(tenant_id, &security, &blueprint)
        .await?;

    assert_eq!(report_second_run.pages_created, 0);
    assert_eq!(report_second_run.blog_categories_created, 0);
    assert_eq!(report_second_run.blog_posts_created, 0);
    assert_eq!(report_second_run.forum_categories_created, 0);
    assert_eq!(report_second_run.forum_topics_created, 0);
    assert_eq!(report_second_run.menus_created, 0);
    assert!(report_second_run.skipped_existing > 0);
    let channel_after = ChannelService::new(db.clone())
        .get_channel_for_tenant(tenant_id, channel_id)
        .await?;
    assert_eq!(
        profile,
        ChannelHomepages::from_channel_settings(&channel_after.settings)?
    );

    // Channel removes a cleared non-legacy slot. Repeated demo import must
    // preserve that absence rather than resurrecting the site homepage.
    let channel_service = ChannelService::new(db.clone());
    channel_service
        .set_homepage_assignment(
            tenant_id,
            channel_id,
            HomepageEdit {
                target_id: None,
                expected_revision: profile.revision,
                locale: "ru".into(),
                section: "site".into(),
                page_id: None,
            },
        )
        .await?;
    let cleared = ChannelHomepages::from_channel_settings(
        &channel_service
            .get_channel_for_tenant(tenant_id, channel_id)
            .await?
            .settings,
    )?;
    assert!(
        !cleared
            .shared
            .get("ru")
            .is_some_and(|row| row.contains_key("site"))
    );
    engine
        .import_blueprint(tenant_id, &security, &blueprint)
        .await?;
    let after = ChannelHomepages::from_channel_settings(
        &channel_service
            .get_channel_for_tenant(tenant_id, channel_id)
            .await?
            .settings,
    )?;
    assert_eq!(cleared, after);

    Ok(())
}

#[tokio::test]
async fn starter_never_adopts_unrelated_unpublished_homepage() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let (db, channel_id) = setup_db(tenant_id, true).await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let author_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO users (id, tenant_id) VALUES (?, ?)",
        [author_id.into(), tenant_id.into()],
    ))
    .await?;
    let mut security = SecurityContext::system();
    security.user_id = Some(author_id);
    let pages = PageService::new(db.clone(), event_bus.clone()).with_module_settings(
        rustok_modules::DatabaseStaticModuleSettingsReader::new(db.clone()),
    );
    let draft = pages
        .create(
            tenant_id,
            security.clone(),
            CreatePageInput {
                template: Some("default".into()),
                publish: false,
                translations: vec![PageTranslationInput {
                    locale: "ru".into(),
                    title: "Operator's draft".into(),
                    slug: Some("home".into()),
                    meta_title: None,
                    meta_description: None,
                }],
                body: None,
                channel_slugs: None,
            },
        )
        .await?;
    let builder_host = rustok_core::ModuleRegistry::new()
        .register(rustok_page_builder::PageBuilderModule::new())
        .build_runtime_extensions()?
        .apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
    let engine = StarterEngine::new(db.clone(), event_bus).with_page_builder_host(&builder_host);
    let enabled = ["pages", "page_builder"].map(str::to_owned);
    let error = engine
        .import_enabled_defaults(tenant_id, &security, &enabled)
        .await
        .expect_err("a same-slug draft is not a starter publication receipt");
    assert!(
        error
            .to_string()
            .contains("without a current starter publication receipt")
    );
    let unchanged = pages
        .get_with_locale_fallback(tenant_id, security, draft.id, "ru", None)
        .await?;
    assert_eq!(unchanged.status, PageStatus::Draft);
    assert_eq!(unchanged.version, draft.version);
    let channel = ChannelService::new(db)
        .get_channel_for_tenant(tenant_id, channel_id)
        .await?;
    let homepages = ChannelHomepages::from_channel_settings(&channel.settings)?;
    assert!(
        !homepages
            .shared
            .get("ru")
            .is_some_and(|row| row.contains_key("site"))
    );
    Ok(())
}

#[tokio::test]
async fn starter_preserves_translation_inventory_without_enabling_channel_languages()
-> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let (db, channel_id) = setup_db(tenant_id, false).await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let author_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO users (id, tenant_id) VALUES (?, ?)",
        [author_id.into(), tenant_id.into()],
    ))
    .await?;
    let mut security = SecurityContext::system();
    security.user_id = Some(author_id);
    let builder_host = rustok_core::ModuleRegistry::new()
        .register(rustok_page_builder::PageBuilderModule::new())
        .build_runtime_extensions()?
        .apply_to_host_runtime(HostRuntimeContext::new(db.clone()));
    let engine =
        StarterEngine::new(db.clone(), event_bus.clone()).with_page_builder_host(&builder_host);
    let channels = ChannelService::new(db.clone());
    let before = rustok_channel_ports::ChannelLocaleConfiguration::from_settings(
        &channels
            .get_channel_for_tenant(tenant_id, channel_id)
            .await?
            .settings,
    )?;
    assert_eq!(
        before.policy.locales,
        vec![rustok_api::RuntimeLocale::new("en")?]
    );
    let enabled = ["pages", "page_builder"].map(str::to_owned);
    let (_, report) = engine
        .import_enabled_defaults(tenant_id, &security, &enabled)
        .await?;
    assert_eq!(report.pages_created, 1);
    let channel = channels
        .get_channel_for_tenant(tenant_id, channel_id)
        .await?;
    let profile = ChannelHomepages::from_channel_settings(&channel.settings)?;
    let page_id = profile
        .explicit(None, "en", "site")
        .expect("English homepage");
    assert_eq!(profile.explicit(None, "ru", "site"), None);
    assert_eq!(
        before,
        rustok_channel_ports::ChannelLocaleConfiguration::from_settings(&channel.settings)?
    );
    let pages = PageService::new(db.clone(), event_bus);
    let page = pages
        .get_with_locale_fallback(tenant_id, security.clone(), page_id, "ru", None)
        .await?;
    assert_eq!(page.status, PageStatus::Published);
    assert_eq!(page.effective_locale.as_deref(), Some("ru"));
    assert!(page.available_locales.contains(&"en".to_owned()));
    assert!(page.available_locales.contains(&"ru".to_owned()));
    let russian = pages
        .get_by_slug_with_locale_fallback(tenant_id, security.clone(), "ru", "home", None)
        .await?;
    assert_eq!(russian.expect("authored Russian translation").id, page_id);
    let (_, retry) = engine
        .import_enabled_defaults(tenant_id, &security, &enabled)
        .await?;
    assert_eq!(retry.pages_created, 0);
    assert_eq!(
        profile,
        ChannelHomepages::from_channel_settings(
            &channels
                .get_channel_for_tenant(tenant_id, channel_id)
                .await?
                .settings
        )?
    );
    Ok(())
}
