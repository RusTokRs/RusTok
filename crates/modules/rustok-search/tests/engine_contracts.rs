use std::time::Duration;

use rustok_api::{PortActor, PortContext, PortError, PortErrorKind};
use rustok_search::{
    PgSearchEngine, SearchConnectorDescriptor, SearchEngineKind, SearchFilterPresetService,
    SearchQuery, SearchQueryPort, SearchRankingProfile, SearchSettingsRecord,
    SearchSettingsService, SearchSuggestionPort, SearchSuggestionQuery,
};
use uuid::Uuid;

#[test]
fn postgres_is_default_connector() {
    let descriptor = SearchConnectorDescriptor::postgres_default();
    assert_eq!(descriptor.kind, SearchEngineKind::Postgres);
    assert!(descriptor.enabled);
    assert!(descriptor.default_engine);
}

#[test]
fn default_settings_fallback_to_postgres() {
    let tenant_id = Uuid::new_v4();
    let settings = SearchSettingsRecord::default_for_tenant(Some(tenant_id));

    assert_eq!(settings.tenant_id, Some(tenant_id));
    assert_eq!(settings.active_engine, SearchEngineKind::Postgres);
    assert_eq!(settings.fallback_engine, SearchEngineKind::Postgres);
}

#[test]
fn ranking_profile_validation_accepts_documented_surfaces() {
    SearchRankingProfile::validate_config(&serde_json::json!({
        "ranking_profiles": {
            "default": "balanced",
            "search_preview": "exact",
            "storefront_search": "catalog",
            "admin_global_search": "exact"
        }
    }))
    .expect("documented ranking profile surfaces should stay valid");
}

#[test]
fn filter_preset_validation_accepts_documented_ascii_contract() {
    SearchFilterPresetService::validate_config(&serde_json::json!({
        "filter_presets": {
            "default": [
                {
                    "key": "products",
                    "label": "Products",
                    "entity_types": ["product"],
                    "source_modules": ["commerce"],
                    "statuses": ["active"],
                    "ranking_profile": "catalog"
                }
            ],
            "admin_global_search": [
                {
                    "key": "content",
                    "label": "Content",
                    "entity_types": ["node"],
                    "source_modules": ["blog", "pages"],
                    "statuses": ["published"],
                    "ranking_profile": "content"
                }
            ]
        }
    }))
    .expect("documented preset contract should stay valid");
}

#[tokio::test]
async fn search_settings_save_rejects_invalid_ranking_profile_config() {
    let db = sea_orm::Database::connect("sqlite::memory:")
        .await
        .expect("in-memory db");

    let error = SearchSettingsService::save(
        &db,
        None,
        SearchEngineKind::Postgres,
        SearchEngineKind::Postgres,
        serde_json::json!({
            "ranking_profiles": {
                "storefront_search": "bogus"
            }
        }),
    )
    .await
    .expect_err("invalid ranking profile config should fail before persistence");

    let message = error.to_string();
    assert!(message.contains("ranking_profiles.storefront_search"));
    assert!(message.contains("unsupported profile"));
}

fn queries(tenant: Uuid, text: &str) -> (SearchQuery, SearchSuggestionQuery) {
    (
        SearchQuery {
            tenant_id: Some(tenant),
            locale: None,
            channel_id: None,
            original_query: text.into(),
            query: text.into(),
            ranking_profile: SearchRankingProfile::Balanced,
            preset_key: None,
            limit: 5,
            offset: 0,
            published_only: true,
            entity_types: vec![],
            source_modules: vec![],
            statuses: vec![],
            category_ids: vec![],
            tag: None,
            attribute_filters: vec![],
            sort_attribute_code: None,
            sort_desc: false,
        },
        SearchSuggestionQuery {
            tenant_id: tenant,
            query: text.into(),
            locale: None,
            limit: 5,
            published_only: true,
        },
    )
}

fn port_context(tenant: Uuid) -> PortContext {
    PortContext::new(
        tenant.to_string(),
        PortActor::service("search-test"),
        "en",
        "search-read",
    )
}

fn assert_timeout(error: PortError, code: &str) {
    assert_eq!(error.kind, PortErrorKind::Timeout);
    assert_eq!(error.code, code);
    assert!(error.retryable);
}

#[tokio::test]
async fn raw_search_reads_require_a_deadline_before_storage() {
    let engine = PgSearchEngine::new(sea_orm::DatabaseConnection::default());
    let tenant = Uuid::new_v4();
    let (query, suggestions) = queries(tenant, "catalog");
    assert_timeout(
        engine
            .execute_search(port_context(tenant), query)
            .await
            .unwrap_err(),
        "port.deadline_required",
    );
    assert_timeout(
        engine
            .suggest(port_context(tenant), suggestions)
            .await
            .unwrap_err(),
        "port.deadline_required",
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL RUSTOK_SEARCH_TEST_DATABASE_URL (no schema required)"]
async fn raw_search_reads_honor_deadlines_while_waiting_for_postgres() {
    use sea_orm::{ConnectOptions, Database, DbBackend, TransactionTrait};

    let url = std::env::var("RUSTOK_SEARCH_TEST_DATABASE_URL").expect("disposable PostgreSQL URL");
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5));
    let db = Database::connect(options)
        .await
        .expect("connect to PostgreSQL");
    assert_eq!(db.get_database_backend(), DbBackend::Postgres);
    let held = db.begin().await.expect("occupy the only pool connection");
    let engine = PgSearchEngine::new(db.clone());
    let tenant = Uuid::new_v4();
    let (query, suggestions) = queries(tenant, "catalog");
    let context = || port_context(tenant).with_deadline(Duration::from_millis(25));
    let guard = Duration::from_secs(2);

    assert_timeout(
        tokio::time::timeout(guard, engine.execute_search(context(), query))
            .await
            .expect("search should not wait for the pool's five-second timeout")
            .unwrap_err(),
        "port.deadline_exceeded",
    );
    assert_timeout(
        tokio::time::timeout(guard, engine.suggest(context(), suggestions))
            .await
            .expect("suggest should not wait for the pool's five-second timeout")
            .unwrap_err(),
        "port.deadline_exceeded",
    );

    held.rollback().await.expect("release the pool connection");
    db.begin()
        .await
        .expect("pool remains available")
        .rollback()
        .await
        .unwrap();
    let (query, suggestions) = queries(tenant, "");
    let context = || port_context(tenant).with_deadline(Duration::from_secs(1));
    assert_eq!(
        engine.execute_search(context(), query).await.unwrap().total,
        0
    );
    assert!(
        engine
            .suggest(context(), suggestions)
            .await
            .unwrap()
            .is_empty()
    );
}
