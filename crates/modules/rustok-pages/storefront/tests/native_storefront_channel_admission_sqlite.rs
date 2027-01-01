#![cfg(feature = "ssr")]

use std::collections::HashMap;
use std::error::Error;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::post;
use leptos::prelude::provide_context;
use leptos_axum::handle_server_fns_with_context;
use rustok_api::{
    ChannelContext, ChannelContextExtension, ChannelResolutionSource, HostRuntimeContext,
    TenantContext, TenantContextExtension,
};
use rustok_channel::{ChannelModule, ChannelResponse, ChannelService, CreateChannelInput};
use rustok_core::{MigrationSource, SecurityContext};
use rustok_outbox::{OutboxTransport, SysEventsMigration, TransactionalEventBus};
use rustok_pages::dto::{
    CreatePageInput, PageResponse, PageTranslationInput, PatchPageMetadataInput,
};
use rustok_pages::services::PageService;
use rustok_pages::{
    PageCacheError, PageCacheGenerationSnapshot, PagesCacheReadPort, PagesCacheReadRuntime,
    PagesModule,
};
use rustok_pages_storefront as _;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use tower::ServiceExt;
use uuid::Uuid;

#[allow(dead_code)]
mod support;

const RESPONSE_BODY_LIMIT: usize = 1024 * 1024;
const SERVER_FN_PATH: &str = "/api/fn/pages/storefront-data";
const SERVER_FN_FORM: &str = "page_slug=home&locale=en";

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Default)]
struct CacheState {
    generations: PageCacheGenerationSnapshot,
    values: HashMap<String, Vec<u8>>,
    generation_reads: usize,
    get_keys: Vec<String>,
    put_keys: Vec<String>,
    put_ttls: Vec<Duration>,
}

struct RecordingCachePort {
    state: Mutex<CacheState>,
}

impl RecordingCachePort {
    fn new(generations: PageCacheGenerationSnapshot) -> Self {
        Self {
            state: Mutex::new(CacheState {
                generations,
                ..CacheState::default()
            }),
        }
    }

    fn snapshot(&self) -> CacheSnapshot {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        CacheSnapshot {
            keys: state.values.keys().cloned().collect(),
            generation_reads: state.generation_reads,
            get_keys: state.get_keys.clone(),
            put_keys: state.put_keys.clone(),
            put_ttls: state.put_ttls.clone(),
        }
    }
}

struct CacheSnapshot {
    keys: Vec<String>,
    generation_reads: usize,
    get_keys: Vec<String>,
    put_keys: Vec<String>,
    put_ttls: Vec<Duration>,
}

#[async_trait]
impl PagesCacheReadPort for RecordingCachePort {
    async fn generation_snapshot(
        &self,
        _tenant_id: Uuid,
    ) -> Result<PageCacheGenerationSnapshot, PageCacheError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.generation_reads += 1;
        Ok(state.generations)
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, PageCacheError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.get_keys.push(key.to_string());
        Ok(state.values.get(key).cloned())
    }

    async fn put(&self, key: String, value: Vec<u8>, ttl: Duration) -> Result<(), PageCacheError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.put_keys.push(key.clone());
        state.put_ttls.push(ttl);
        state.values.insert(key, value);
        Ok(())
    }
}

#[tokio::test]
async fn native_storefront_channel_admission_precedes_cache_lookup() -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let db = setup_db(tenant_id).await?;
    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    let pages = PageService::new(db.clone(), event_bus.clone());
    let published = create_published_page(&pages, tenant_id).await?;

    let channel_service = ChannelService::new(db.clone());
    let channel = channel_service
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: "web".to_string(),
            name: "Web".to_string(),
            settings: None,
        })
        .await?;
    channel_service
        .set_channel_active(tenant_id, channel.id, false)
        .await?;

    let cache = Arc::new(RecordingCachePort::new(PageCacheGenerationSnapshot::new(
        3, 5, 7,
    )));
    let cache_port: Arc<dyn PagesCacheReadPort> = cache.clone();
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(support::pages_enabled_policy(tenant_id))
        .with_shared_value(event_bus)
        .with_shared_value(PagesCacheReadRuntime::new(cache_port));
    let without_provider = native_server_fn_router(host.clone());
    let app = native_server_fn_router(host.with_shared_value(
        rustok_channel::ports::in_process_active_selection_port(db.clone()),
    ));
    let tenant = tenant_context(tenant_id);
    let web_context = channel_context(&channel);

    let disabled = call_storefront(&app, &tenant, &web_context).await?;
    assert_ne!(disabled.status, StatusCode::OK);
    assert!(disabled.body.contains("Pages"));
    assert!(disabled.body.contains("unavailable"));
    assert!(disabled.body.contains("web"));
    let disabled_cache = cache.snapshot();
    assert_eq!(disabled_cache.generation_reads, 0);
    assert!(disabled_cache.get_keys.is_empty());
    assert!(disabled_cache.put_keys.is_empty());
    assert!(disabled_cache.keys.is_empty());

    channel_service
        .set_channel_active(tenant_id, channel.id, true)
        .await?;
    let unavailable = call_storefront(&without_provider, &tenant, &web_context).await?;
    assert_ne!(unavailable.status, StatusCode::OK);
    assert!(
        unavailable
            .body
            .contains("Pages channel availability is temporarily unavailable")
    );
    assert_eq!(cache.snapshot().generation_reads, 0);

    let enabled = call_storefront(&app, &tenant, &web_context).await?;
    assert_eq!(enabled.status, StatusCode::OK);
    // The page is admitted. It was published without a reviewed landing, so it has
    // no content to render.
    let enabled_response: serde_json::Value = serde_json::from_str(&enabled.body)?;
    let enabled_page = &enabled_response["selected_page"];
    assert_eq!(
        enabled_page["translation"]["title"],
        serde_json::json!("Channel admission")
    );
    assert_eq!(enabled_page["landing"], serde_json::Value::Null);
    let enabled_cache = cache.snapshot();
    assert_eq!(enabled_response["pages"]["total"], serde_json::json!(1));
    assert_eq!(enabled_cache.generation_reads, 0);
    assert!(enabled_cache.get_keys.is_empty());
    assert!(enabled_cache.put_keys.is_empty());
    assert!(enabled_cache.put_ttls.is_empty());
    assert!(enabled_cache.keys.is_empty());

    let mobile = channel_service
        .create_channel(CreateChannelInput {
            tenant_id,
            slug: "mobile".to_string(),
            name: "Mobile".to_string(),
            settings: None,
        })
        .await?;
    channel_service
        .set_channel_active(tenant_id, mobile.id, true)
        .await?;
    let mobile_context = channel_context(&mobile);
    let moved = pages
        .patch_metadata(
            tenant_id,
            SecurityContext::system(),
            published.id,
            PatchPageMetadataInput {
                expected_version: published.version,
                translations: None,
                template: None,
                channel_slugs: Some(vec![mobile.slug.clone()]),
            },
        )
        .await?;

    let old_channel = call_storefront(&app, &tenant, &web_context).await?;
    assert_eq!(old_channel.status, StatusCode::OK);
    let old_channel: serde_json::Value = serde_json::from_str(&old_channel.body)?;
    assert!(old_channel["selected_page"].is_null());
    assert_eq!(old_channel["pages"]["total"], 0);
    assert_eq!(old_channel["pages"]["items"], serde_json::json!([]));
    let new_channel = call_storefront(&app, &tenant, &mobile_context).await?;
    assert_eq!(new_channel.status, StatusCode::OK);
    let new_channel: serde_json::Value = serde_json::from_str(&new_channel.body)?;
    assert_eq!(
        new_channel["selected_page"]["translation"]["title"],
        "Channel admission"
    );
    assert_eq!(new_channel["pages"]["total"], 1);
    assert_eq!(
        new_channel["pages"]["items"][0]["id"],
        serde_json::json!(moved.id)
    );

    pages
        .unpublish_if_current(
            tenant_id,
            SecurityContext::system(),
            moved.id,
            Some(moved.version),
        )
        .await?;
    let unpublished = call_storefront(&app, &tenant, &mobile_context).await?;
    assert_eq!(unpublished.status, StatusCode::OK);
    let unpublished: serde_json::Value = serde_json::from_str(&unpublished.body)?;
    assert!(unpublished["selected_page"].is_null());
    assert_eq!(unpublished["pages"]["total"], 0);
    assert_eq!(unpublished["pages"]["items"], serde_json::json!([]));
    let changed_cache = cache.snapshot();
    assert_eq!(changed_cache.generation_reads, 0);
    assert!(changed_cache.get_keys.is_empty());
    assert!(changed_cache.put_keys.is_empty());
    assert!(changed_cache.keys.is_empty());

    channel_service
        .set_channel_active(tenant_id, channel.id, false)
        .await?;
    let before_second_denial = cache.snapshot();
    let disabled_again = call_storefront(&app, &tenant, &web_context).await?;
    assert_ne!(disabled_again.status, StatusCode::OK);
    assert!(disabled_again.body.contains("unavailable"));
    let after_second_denial = cache.snapshot();
    assert_eq!(
        after_second_denial.generation_reads,
        before_second_denial.generation_reads
    );
    assert_eq!(after_second_denial.get_keys, before_second_denial.get_keys);
    assert_eq!(after_second_denial.put_keys, before_second_denial.put_keys);
    assert_eq!(after_second_denial.keys, before_second_denial.keys);
    Ok(())
}

fn native_server_fn_router(host: HostRuntimeContext) -> Router {
    Router::new().route(
        "/api/fn/{*fn_name}",
        post(move |request| {
            let host = host.clone();
            async move {
                handle_server_fns_with_context(
                    move || {
                        provide_context(host.clone());
                    },
                    request,
                )
                .await
            }
        }),
    )
}

struct ServerFnResponse {
    status: StatusCode,
    body: String,
}

async fn call_storefront(
    app: &Router,
    tenant: &TenantContext,
    channel: &ChannelContext,
) -> TestResult<ServerFnResponse> {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(SERVER_FN_PATH)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("X-Tenant-ID", tenant.id.to_string())
        .body(Body::from(SERVER_FN_FORM))?;
    request
        .extensions_mut()
        .insert(TenantContextExtension(tenant.clone()));
    request
        .extensions_mut()
        .insert(ChannelContextExtension(channel.clone()));
    request
        .extensions_mut()
        .insert(rustok_channel_ports::ChannelLocaleProjection {
            tenant_id: tenant.id,
            channel_id: channel.id,
            slug: channel.slug.clone(),
            is_active: channel.is_active,
            configuration: rustok_channel_ports::ChannelLocaleConfiguration {
                revision: 1,
                policy: rustok_channel_ports::ChannelLocalePolicy {
                    locales: vec![
                        rustok_api::RuntimeLocale::new("en")?,
                        rustok_api::RuntimeLocale::new("fr")?,
                    ],
                    default_locale: rustok_api::RuntimeLocale::new("en")?,
                    fallbacks: Default::default(),
                },
            },
        });

    let response = app.clone().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), RESPONSE_BODY_LIMIT).await?;
    Ok(ServerFnResponse {
        status,
        body: std::str::from_utf8(&bytes)?.to_string(),
    })
}

async fn setup_db(tenant_id: Uuid) -> TestResult<DatabaseConnection> {
    let database_url = format!(
        "sqlite:file:pages_native_storefront_channel_admission_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;

    db.execute_raw(Statement::from_string(
        DbBackend::Sqlite,
        "CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL, default_locale VARCHAR(32) NOT NULL DEFAULT 'en')".to_string(),
    ))
    .await?;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants (id) VALUES (?)",
        [tenant_id.into()],
    ))
    .await?;

    db.execute_unprepared(
        "CREATE TABLE oauth_apps (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL)",
    )
    .await?;

    let manager = SchemaManager::new(&db);
    SysEventsMigration.up(&manager).await?;
    for migration in ChannelModule.migrations().into_iter() {
        migration.up(&manager).await?;
    }
    for migration in PagesModule.migrations() {
        migration.up(&manager).await?;
    }
    Ok(db)
}

async fn create_published_page(service: &PageService, tenant_id: Uuid) -> TestResult<PageResponse> {
    let draft = service
        .create(
            tenant_id,
            SecurityContext::system(),
            CreatePageInput {
                translations: vec![PageTranslationInput {
                    locale: "en".to_string(),
                    title: "Channel admission".to_string(),
                    slug: Some("home".to_string()),
                    meta_title: Some("Channel admission".to_string()),
                    meta_description: Some("Native storefront admission packet".to_string()),
                }],
                template: Some("default".to_string()),
                // A page without a Page Builder document is the only kind the non-builder
                // publish accepts.
                body: None,
                channel_slugs: None,
                publish: false,
            },
        )
        .await?;
    let published = service
        .publish_non_builder_if_current(
            tenant_id,
            SecurityContext::system(),
            draft.id,
            Some(draft.version),
        )
        .await?;
    Ok(published)
}

fn tenant_context(tenant_id: Uuid) -> TenantContext {
    TenantContext {
        id: tenant_id,
        name: "Channel admission tenant".to_string(),
        slug: "channel-admission-tenant".to_string(),
        domain: None,
        settings: serde_json::json!({}),
        default_locale: "en".to_string(),
        is_active: true,
    }
}

fn channel_context(channel: &ChannelResponse) -> ChannelContext {
    ChannelContext {
        id: channel.id,
        tenant_id: channel.tenant_id,
        slug: channel.slug.clone(),
        name: channel.name.clone(),
        is_active: channel.is_active,
        status: channel.status.as_str().to_string(),
        target_type: None,
        target_value: None,
        settings: channel.settings.clone(),
        resolution_source: ChannelResolutionSource::HeaderSlug,
        resolution_trace: Vec::new(),
    }
}
