#![cfg(all(
    feature = "embed-storefront",
    feature = "mod-pages",
    feature = "mod-blog",
    feature = "mod-forum",
    feature = "mod-navigation"
))]

//! Mount the real Leptos storefront over the canonical starter owners in an
//! isolated SQLite database. This complements, not replaces, the signed
//! PostgreSQL installer pilot and the Next production browser fixture.

use std::error::Error;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use chrono::Utc;
use rustok_api::module_policy::{
    ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
    SharedModuleEffectivePolicyReader,
};
use rustok_api::{
    ChannelContext, ChannelContextExtension, ChannelResolutionSource, HostRuntimeContext,
    ModuleEffectivePolicyDecisionView, ModuleEffectivePolicySelectionSource,
    ModuleEffectivePolicyView, ResolvedRequestLocale, SharedStaticModuleSettingsReader,
    SharedStaticModuleSettingsTransactionReader, SiteLocaleAdmission, TenantContext,
    TenantContextExtension,
};
use rustok_channel::homepage_assignments::in_process_homepage_read_port;
use rustok_channel::{ChannelModule, ChannelService};
use rustok_core::{MigrationSource, SecurityContext};
use rustok_navigation::NavigationModule;
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_pages::PagesModule;
use rustok_starter::StarterEngine;
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::SchemaManager;
use serde_json::json;
use tower::ServiceExt;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const MODULES: &[&str] = &[
    "pages",
    "page_builder",
    "blog",
    "forum",
    "navigation",
    "taxonomy",
];

// Explicitly admitted Content owners, identical for demo-on and demo-off.
// The signed installer pilot independently proves real module admission.
struct ContentPolicy(Uuid);

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for ContentPolicy {
    async fn resolve(
        &self,
        tenant: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        assert_eq!(tenant, self.0);
        Ok(ModuleEffectivePolicyView {
            policy_revision: "mounted-content-fixture".into(),
            decisions: MODULES
                .iter()
                .map(|slug| ModuleEffectivePolicyDecisionView {
                    module_slug: (*slug).into(),
                    enabled: true,
                    policy_revision: "mounted-content-fixture".into(),
                    selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                    denial_reasons: vec![],
                })
                .collect(),
        })
    }
}

async fn setup_db(tenant_id: Uuid) -> TestResult<(DatabaseConnection, Uuid)> {
    let database_url = format!(
        "sqlite:file:content_demo_storefront_mount_{}?mode=memory&cache=shared",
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

    let schemas = rustok_distribution::compiled_module_settings_schemas();
    for &slug in MODULES {
        let schema = schemas
            .get(slug)
            .ok_or_else(|| std::io::Error::other(format!("missing compiled settings: {slug}")))?
            .as_ref()
            .map_err(|error| std::io::Error::other(error.clone()))?;
        let settings = rustok_settings::normalize_module_settings(slug, schema, json!({}))?;
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
            [
                Uuid::new_v4().into(),
                tenant_id.into(),
                slug.into(),
                1i32.into(),
                settings.to_string().into(),
                now.to_rfc3339().into(),
                now.to_rfc3339().into(),
            ],
        ))
        .await?;
    }

    // 2. Run migrations for all affected domain modules
    let manager = SchemaManager::new(&db);
    let tenant_identity = rustok_tenant::TenantModule
        .migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261102_000002_tenant_identity_keys")
        .ok_or_else(|| std::io::Error::other("missing Tenant identity migration"))?;
    tenant_identity.up(&manager).await?;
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

    Ok((db, channel_id))
}

struct MountedFixture {
    app: Router,
    tenant: TenantContext,
    channel: ChannelContext,
}

impl MountedFixture {
    async fn new(import_demo: bool) -> TestResult<Self> {
        let tenant_id = Uuid::new_v4();
        let (db, channel_id) = setup_db(tenant_id).await?;
        let author_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO users (id, tenant_id) VALUES (?, ?)",
            [author_id.into(), tenant_id.into()],
        ))
        .await?;
        let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
        let blog_taxonomy = rustok_content_orchestration::in_process_blog_taxonomy_port(db.clone());
        let forum_taxonomy = rustok_distribution::in_process_forum_taxonomy_port(db.clone());
        if import_demo {
            let mut security = SecurityContext::system();
            security.user_id = Some(author_id);
            let enabled = MODULES
                .iter()
                .map(|slug| (*slug).to_owned())
                .collect::<Vec<_>>();
            let builder_host = rustok_core::ModuleRegistry::new()
                .register(rustok_page_builder::PageBuilderModule::new())
                .build_runtime_extensions()?
                .apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
            let (_, report) = StarterEngine::new(db.clone(), events.clone())
                .with_page_builder_host(&builder_host)
                .with_blog_taxonomy_port(blog_taxonomy.clone())
                .with_forum_taxonomy_port(forum_taxonomy.clone())
                .import_enabled_defaults(tenant_id, &security, &enabled)
                .await?;
            assert_eq!(report.pages_created, 1);
            assert_eq!(report.blog_posts_created, 5);
            assert_eq!(report.forum_topics_created, 4);
            assert_eq!(report.menus_created, 1);
        }

        let owner_channel = ChannelService::new(db.clone())
            .get_channel_for_tenant(tenant_id, channel_id)
            .await?;
        let settings = Arc::new(rustok_modules::DatabaseStaticModuleSettingsReader::new(
            db.clone(),
        ));
        let static_settings = SharedStaticModuleSettingsReader(settings.clone());
        let forum_settings = static_settings
            .settings(tenant_id, "forum")
            .await?
            .expect("installed Forum settings");
        assert_eq!(forum_settings.enabled, Some(true));
        assert_eq!(
            forum_settings.settings["allow_anonymous_reading"],
            json!(true)
        );
        let host = HostRuntimeContext::new(db.clone())
            .with_shared_value(static_settings)
            .with_shared_value(SharedStaticModuleSettingsTransactionReader(settings))
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(ContentPolicy(
                tenant_id,
            ))))
            .with_shared_value(rustok_channel::ports::in_process_active_selection_port(
                db.clone(),
            ))
            .with_shared_value(in_process_homepage_read_port(db.clone()))
            .with_shared_value(rustok_channel::ports::in_process_locale_prefix_read_port(
                db.clone(),
            ))
            .with_shared_value(rustok_channel::ports::in_process_section_routes_read_port(
                db.clone(),
            ))
            .with_shared_value(rustok_channel::ports::in_process_public_options_read_port(
                db.clone(),
            ))
            .with_shared_value(blog_taxonomy)
            .with_shared_value(forum_taxonomy)
            .with_shared_value(events);
        let channel = ChannelContext {
            id: owner_channel.id,
            tenant_id,
            slug: owner_channel.slug,
            name: owner_channel.name,
            is_active: owner_channel.is_active,
            status: owner_channel.status.as_str().to_string(),
            target_type: None,
            target_value: None,
            settings: owner_channel.settings,
            resolution_source: ChannelResolutionSource::Default,
            resolution_trace: Vec::new(),
        };
        Ok(Self {
            app: rustok_storefront::router(host),
            tenant: TenantContext {
                id: tenant_id,
                slug: "demo".to_string(),
                name: "Demo".to_string(),
                domain: None,
                settings: json!({}),
                default_locale: "en".to_string(),
                is_active: true,
            },
            channel,
        })
    }

    async fn document(&self, uri: &str, locale: &str) -> TestResult<String> {
        // Inject the same trusted request facts as the outer server
        // middleware. No browser-supplied tenant or user selector is honored.
        let mut request = Request::builder()
            .uri(uri)
            .header(header::ACCEPT, "text/html")
            .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
            .body(Body::empty())?;
        request
            .extensions_mut()
            .insert(TenantContextExtension(self.tenant.clone()));
        request
            .extensions_mut()
            .insert(ChannelContextExtension(self.channel.clone()));
        request
            .extensions_mut()
            .insert(rustok_channel_ports::ChannelLocaleProjection {
                tenant_id: self.tenant.id,
                channel_id: self.channel.id,
                slug: self.channel.slug.clone(),
                is_active: self.channel.is_active,
                configuration: rustok_channel_ports::ChannelLocaleConfiguration {
                    revision: 1,
                    policy: rustok_channel_ports::ChannelLocalePolicy {
                        locales: vec![
                            rustok_api::RuntimeLocale::new("en")?,
                            rustok_api::RuntimeLocale::new("ru")?,
                        ],
                        default_locale: rustok_api::RuntimeLocale::new("en")?,
                        fallbacks: Default::default(),
                    },
                },
            });
        request.extensions_mut().insert(SiteLocaleAdmission::new(
            ["en", "ru"],
            self.tenant.default_locale.clone(),
        ));
        request.extensions_mut().insert(ResolvedRequestLocale {
            requested_locale: Some(locale.to_string()),
            effective_locale: locale.to_string(),
        });
        request
            .extensions_mut()
            .insert(rustok_web::CspNonce::generate());

        let response = self.app.clone().oneshot(request).await?;
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024).await?;
        let body = String::from_utf8(bytes.to_vec())?;
        assert_eq!(status, StatusCode::OK, "native document {uri}");
        assert!(body.contains(&format!(r#"<html lang="{locale}">"#)));
        assert!(body.contains("<header"));
        assert!(body.contains("<footer"));
        Ok(body)
    }
}

// The fixture uses actual SSR anchor attributes, not synthetic owner IDs or a
// guessed detail route. Only the generated ASCII routes are selected below.
fn rendered_anchor_href(document: &str, matches: impl Fn(&str) -> bool) -> &str {
    document
        .split("<a ")
        .skip(1)
        .filter_map(|tag| {
            let attributes = tag.split_once('>')?.0;
            let href = attributes.split_once("href=\"")?.1;
            Some(href.split_once('"')?.0)
        })
        .find(|href| matches(href))
        .expect("expected owner link in mounted document")
}

#[tokio::test]
async fn mounted_content_demo_off_and_on_render_real_home_blog_and_forum() -> TestResult<()> {
    let clean = MountedFixture::new(false).await?;
    let demo = MountedFixture::new(true).await?;
    assert_ne!(clean.tenant.id, demo.tenant.id);
    let clean_root = clean.document("/", "en").await?;
    let demo_root = demo.document("/", "en").await?;
    assert!(!clean_root.contains(r#"data-fly-style-id="hero-section""#));
    assert!(demo_root.contains("One platform. Many solutions."));

    for (locale, expected) in [
        ("en", "One platform. Many solutions."),
        ("ru", "Одна платформа. Множество решений."),
    ] {
        let uri = format!("/{locale}");
        let clean_home = clean.document(&uri, locale).await?;
        assert!(!clean_home.contains(r#"data-fly-page-body="true""#));
        let page = demo.document(&uri, locale).await?;
        assert!(
            page.contains(expected),
            "published {locale} landing missing"
        );
        assert!(page.contains(r#"data-fly-style-id="hero-section""#));
        assert_eq!(page.matches(r#"data-fly-page-body="true""#).count(), 1);
        assert!(!page.contains("flyPageMeta"));
        for section in ["blog", "forum"] {
            assert!(page.contains(&format!(r#"href="/{locale}/modules/{section}""#)));
        }
    }

    // Follow the actual authored entry route into owner-backed views, rather
    // than using a mocked GraphQL response or injecting rendered article HTML.
    for (locale, title, body) in [
        (
            "en",
            "Welcome to RusToK: a universal modular platform",
            "RusToK is a universal modular platform built on Rust and Tokio.",
        ),
        (
            "ru",
            "Добро пожаловать в RusToK: универсальная модульная платформа",
            "RusToK — универсальная модульная платформа на Rust и Tokio.",
        ),
    ] {
        let blog_path = format!("/{locale}/modules/blog?view=archive");
        assert!(!clean.document(&blog_path, locale).await?.contains(title));
        let archive = demo.document(&blog_path, locale).await?;
        assert!(archive.contains(title));
        let prefix = format!("/{locale}/");
        let article_href = rendered_anchor_href(&archive, |href| {
            href.starts_with(&prefix) && href.ends_with("?slug=welcome-to-rustok")
        });
        let article = demo.document(article_href, locale).await?;
        assert!(article.contains(title));
        assert!(article.contains(body), "localized article body missing");
    }

    let forum_path = "/ru/modules/forum";
    let topic = "Добро пожаловать на форум RusToK! Правила и навигация";
    assert!(!clean.document(forum_path, "ru").await?.contains(topic));
    let forum = demo.document(forum_path, "ru").await?;
    assert!(
        forum.contains(topic),
        "published Forum demo topic missing from anonymous storefront"
    );

    // Follow the solved badge rendered by the actual Forum feed. Its topic and
    // reply identifiers are allocated by the owners during this import.
    let solution_href = rendered_anchor_href(&forum, |href| {
        href.starts_with("/ru/forum/t/")
            && href.contains("/first-run-faq?")
            && href.contains("reply=")
    })
    .replace("&amp;", "&");
    let solution_uri: axum::http::Uri = solution_href.parse()?;
    let reply = url::form_urlencoded::parse(solution_uri.query().expect("reply query").as_bytes())
        .find(|(key, _)| key == "reply")
        .map(|(_, value)| value.into_owned())
        .expect("accepted reply identifier");
    let reply_id = Uuid::parse_str(&reply)?;
    let thread = demo.document(&solution_href, "ru").await?;
    assert!(thread.contains("Часто задаваемые вопросы (FAQ) по первому запуску сервера"));
    assert!(thread.contains("Стандартный профиль scripts/dev-start.sh использует один сервер"));
    let reply_anchor = format!("forum-reply-{reply_id}");
    assert!(thread.contains(&format!(r#"id="{reply_anchor}""#)));
    assert!(thread.contains(&format!("href=\"#{reply_anchor}\"")));
    Ok(())
}
