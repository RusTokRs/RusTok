use rustok_core::{ModuleEventListenerContext, ModuleRegistry, RusToKModule};
use rustok_events::{DomainEvent, ValidateEvent};
use rustok_search::{SearchModule, search_projection_source_registry_from_extensions};
use sea_orm::{DbBackend, MockDatabase};
use third_party_classifieds::{Classifieds, SLUG};

fn registration_smoke() {
    let registry = ModuleRegistry::new()
        .register(Classifieds)
        .register(SearchModule);
    let mut extensions = registry.build_runtime_extensions().unwrap();
    assert!(
        Classifieds
            .register_runtime_extensions(&mut extensions)
            .is_err()
    );
    let sources = search_projection_source_registry_from_extensions(&extensions).unwrap();
    assert_eq!(sources.source_modules(), vec![SLUG]);
    let db = MockDatabase::new(DbBackend::Postgres).into_connection();
    let source = sources
        .build_with_extensions(SLUG, db.clone(), &extensions)
        .unwrap();
    assert_eq!(source.reindex_entity_type(), Some("classified_ad"));
    let ctx = ModuleEventListenerContext {
        db,
        extensions: &extensions,
    };
    let handlers = registry.build_event_listeners(&ctx);
    let event = |slug: &str| DomainEvent::ReindexRequested {
        target_type: format!("source:{slug}"),
        target_id: None,
    };
    assert!(event(SLUG).validate().is_ok());
    assert!(event(&"a".repeat(48)).validate().is_ok());
    assert!(handlers.iter().any(|handler| handler.handles(&event(SLUG))));
    assert!(
        !handlers
            .iter()
            .any(|handler| handler.handles(&event("unregistered")))
    );
    println!(
        "Independent native source registered, recognized by Search's real listener, duplicate and unknown source rejected"
    );
}

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

use async_trait::async_trait;
use rustok_api::{
    PortContext, PortError, RequestContext, SharedStaticModuleSettingsReader,
    StaticModuleSettingsReader, StaticModuleSettingsSnapshot,
};
use rustok_channel_ports::{ActiveChannelSelection, ActiveChannelSelectionPort, ChannelSelection};
use rustok_core::{MigrationSource, events::EventHandler};
use rustok_events::EventEnvelope;
use rustok_search::{
    PgSearchEngine, SearchAudienceRegistry, SearchEngine, SearchQuery, SearchRankingProfile,
    SearchResult, StorefrontSearchAudienceContext, StorefrontSearchTransport,
    canonical_search_result_url, execute_audience_eligible_search,
    resolve_trusted_storefront_channel,
};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, Statement};
use sea_orm_migration::SchemaManager;
use std::sync::Arc;
use third_party_classifieds::{ENTITY, create_fixture_table, write_fixture_ad};
use uuid::Uuid;

#[tokio::main]
async fn main() -> TestResult<()> {
    registration_smoke();
    if std::env::args().any(|arg| arg == "--postgres") {
        let url = std::env::var("RUSTOK_SEARCH_TEST_DATABASE_URL")?;
        if !url.starts_with("postgres://") && !url.starts_with("postgresql://") {
            return Err(std::io::Error::other("isolated PostgreSQL URL required").into());
        }
        postgres_smoke(&url).await?;
    }
    Ok(())
}

struct Settings;

#[async_trait]
impl StaticModuleSettingsReader for Settings {
    async fn settings(
        &self,
        _: Uuid,
        slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        Ok((slug == SLUG).then(|| StaticModuleSettingsSnapshot {
            enabled: Some(true),
            settings: serde_json::json!({}),
        }))
    }
}

struct ChannelAdmission([(Uuid, Uuid); 2]);

#[async_trait]
impl ActiveChannelSelectionPort for ChannelAdmission {
    async fn resolve_active_selection(
        &self,
        context: PortContext,
        selector: ChannelSelection,
    ) -> Result<ActiveChannelSelection, PortError> {
        let tenant_id: Uuid = context
            .tenant_id
            .parse()
            .map_err(|_| PortError::validation("fixture.tenant", "expected a tenant UUID"))?;
        let channel = self
            .0
            .iter()
            .find_map(|(tenant, channel)| {
                (*tenant == tenant_id
                    && selector
                        == (ChannelSelection::IdAndSlug {
                            id: *channel,
                            slug: "fixture-web".into(),
                        }))
                .then_some(*channel)
            })
            .ok_or_else(|| PortError::not_found("fixture.channel", "Channel not found"))?;
        Ok(ActiveChannelSelection {
            tenant_id,
            id: channel,
            slug: "fixture-web".into(),
        })
    }
}

struct Policy;
#[async_trait]
impl rustok_api::module_policy::ModuleEffectivePolicyReader for Policy {
    async fn resolve(
        &self,
        _: Uuid,
    ) -> Result<
        rustok_api::ModuleEffectivePolicyView,
        rustok_api::module_policy::ModuleEffectivePolicyReaderError,
    > {
        Ok(rustok_api::ModuleEffectivePolicyView {
            policy_revision: "fixture".into(),
            decisions: vec![rustok_api::ModuleEffectivePolicyDecisionView {
                module_slug: SLUG.into(),
                enabled: true,
                selection_source: rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault,
                denial_reasons: vec![],
                policy_revision: "fixture".into(),
            }],
        })
    }
}

fn query(tenant_id: Uuid) -> SearchQuery {
    SearchQuery {
        tenant_id: Some(tenant_id),
        locale: Some("en".into()),
        channel_id: None,
        original_query: "quasar".into(),
        query: "quasar".into(),
        ranking_profile: SearchRankingProfile::Balanced,
        preset_key: None,
        limit: 10,
        offset: 0,
        published_only: true,
        entity_types: vec![ENTITY.into()],
        source_modules: vec![SLUG.into()],
        statuses: Vec::new(),
        category_ids: Vec::new(),
        tag: None,
        attribute_filters: Vec::new(),
        sort_attribute_code: None,
        sort_desc: false,
    }
}

async fn storefront(
    db: &DatabaseConnection,
    engine: &PgSearchEngine,
    audience: &SearchAudienceRegistry,
    tenant: Uuid,
    channel_id: Uuid,
) -> TestResult<SearchResult> {
    let request_context = RequestContext {
        tenant_id: tenant,
        user_id: None,
        channel_id: Some(channel_id),
        channel_slug: Some("fixture-web".into()),
        channel_resolution_source: None,
        locale: "en".into(),
        correlation_id: Uuid::new_v4().to_string(),
    };
    let channel = resolve_trusted_storefront_channel(&request_context, tenant, None)?;
    Ok(execute_audience_eligible_search(
        db,
        engine,
        query(tenant),
        &channel,
        StorefrontSearchAudienceContext {
            registry: audience,
            category_scope: None,
            auth: None,
            request_context: Some(request_context),
            transport: StorefrontSearchTransport::NativeServer,
        },
    )
    .await?)
}

fn reindex(tenant: Uuid, id: Uuid) -> EventEnvelope {
    EventEnvelope::new(
        tenant,
        None,
        DomainEvent::ReindexRequested {
            target_type: format!("source:{SLUG}"),
            target_id: Some(id),
        },
    )
}

async fn deliver(handlers: &[Arc<dyn EventHandler>], event: &EventEnvelope) -> TestResult<()> {
    event.validate_registered_schema()?;
    let selected: Vec<_> = handlers
        .iter()
        .filter(|handler| handler.handles(&event.event))
        .collect();
    assert_eq!(selected.len(), 1);
    selected[0].handle(event).await?;
    Ok(())
}

fn expect_only(result: SearchResult, id: Uuid, title: &str) {
    assert_eq!(result.total, 1, "unexpected Search total");
    assert_eq!(result.items.len(), 1);
    let item = &result.items[0];
    assert_eq!(item.id, id);
    assert_eq!(item.title, title);
    assert_eq!(
        canonical_search_result_url(item),
        Some(format!("/en/modules/third-party-classifieds?id={id}"))
    );
}

fn expect_empty(result: SearchResult) {
    assert_eq!(result.total, 0);
    assert!(result.items.is_empty());
}

async fn postgres_smoke(url: &str) -> TestResult<()> {
    let control = Database::connect(url).await?;
    control
        .execute_unprepared("CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public")
        .await?;
    let schema = format!("rustok_search_external_{}", Uuid::new_v4().simple());
    control
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await?;
    let sep = if url.contains('?') { '&' } else { '?' };
    let outcome = async {
        let db = Database::connect(&format!(
            "{url}{sep}options=-c%20search_path%3D{schema}%2Cpublic"
        ))
        .await?;
        let current = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT current_schema() AS schema",
            ))
            .await?
            .ok_or_else(|| std::io::Error::other("failed to resolve test schema"))?;
        if current.try_get::<String>("", "schema")? != schema {
            return Err(std::io::Error::other("unexpected PostgreSQL search_path").into());
        }
        let manager = SchemaManager::new(&db);
        for migration in SearchModule.migrations() {
            migration.up(&manager).await?;
        }
        verify_lifecycle(&db).await
    }
    .await;
    let cleanup = control
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await;
    outcome?;
    cleanup?;
    println!(
        "Live PostgreSQL: draft hidden; publish and replay produce one result; tenant and channel scoped; unpublish hides stale result immediately and removes the projection on reindex"
    );
    Ok(())
}

async fn verify_lifecycle(db: &DatabaseConnection) -> TestResult<()> {
    create_fixture_table(db).await?;
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let ad = Uuid::new_v4();
    let peer = Uuid::new_v4();
    let channel_a = Uuid::new_v4();
    let channel_b = Uuid::new_v4();
    let registry = ModuleRegistry::new()
        .register(Classifieds)
        .register(SearchModule);
    let mut extensions = registry.build_runtime_extensions()?;
    extensions.insert(SharedStaticModuleSettingsReader(Arc::new(Settings)));
    extensions
        .insert(rustok_api::module_policy::SharedModuleEffectivePolicyReader(Arc::new(Policy)));
    extensions.insert::<Arc<dyn ActiveChannelSelectionPort>>(Arc::new(ChannelAdmission([
        (a, channel_a),
        (b, channel_b),
    ])));
    let handlers = registry.build_event_listeners(&ModuleEventListenerContext {
        db: db.clone(),
        extensions: &extensions,
    });
    let mut audience = SearchAudienceRegistry::new();
    audience.register_publication_sources(db, &extensions)?;
    let engine = PgSearchEngine::new(db.clone());

    write_fixture_ad(db, a, ad, "Quasar telescope", false).await?;
    let draft_event = reindex(a, ad);
    deliver(&handlers, &draft_event).await?;
    expect_empty(engine.search(query(a)).await?);
    expect_empty(storefront(db, &engine, &audience, a, channel_a).await?);

    write_fixture_ad(db, a, ad, "Quasar telescope", true).await?;
    write_fixture_ad(db, b, peer, "Quasar observatory", true).await?;
    let published_event = reindex(a, ad);
    deliver(&handlers, &published_event).await?;
    deliver(&handlers, &published_event).await?;
    deliver(&handlers, &reindex(b, peer)).await?;
    expect_only(
        storefront(db, &engine, &audience, a, channel_a).await?,
        ad,
        "Quasar telescope",
    );
    expect_only(
        storefront(db, &engine, &audience, b, channel_b).await?,
        peer,
        "Quasar observatory",
    );
    expect_empty(storefront(db, &engine, &audience, a, channel_b).await?);

    write_fixture_ad(db, a, ad, "Quasar telescope", false).await?;
    // Live owner policy hides the result while the Search projection is still stale.
    expect_only(engine.search(query(a)).await?, ad, "Quasar telescope");
    expect_empty(storefront(db, &engine, &audience, a, channel_a).await?);
    let unpublished_event = reindex(a, ad);
    deliver(&handlers, &unpublished_event).await?;
    deliver(&handlers, &unpublished_event).await?;
    expect_empty(engine.search(query(a)).await?);
    expect_empty(storefront(db, &engine, &audience, a, channel_a).await?);
    expect_only(
        storefront(db, &engine, &audience, b, channel_b).await?,
        peer,
        "Quasar observatory",
    );
    Ok(())
}
