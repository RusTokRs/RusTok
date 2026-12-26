use std::env;
use std::error::Error;

use rustok_page_builder::static_landing::PageBuilderStaticLandingEngine;
use rustok_page_builder_ports::PageBuilderReviewedPublishRuntime;
use rustok_page_builder_ports::static_landing::PageBuilderStaticLandingPort;
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DbBackend, Statement};
use serde_json::{Value, json};

const DATABASE_ENV: &str = "RUSTOK_PAGES_TEST_DATABASE_URL";
type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[tokio::test]
async fn sanitized_project_hash_survives_postgres_jsonb_roundtrip() -> TestResult<()> {
    let Ok(database_url) = env::var(DATABASE_ENV) else {
        tracing::info!("{DATABASE_ENV} is not set; skipping PostgreSQL JSONB roundtrip regression");
        return Ok(());
    };
    if !database_url.starts_with("postgres://") && !database_url.starts_with("postgresql://") {
        tracing::info!(
            "{DATABASE_ENV} is not a PostgreSQL URL; skipping JSONB roundtrip regression"
        );
        return Ok(());
    }

    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;

    db.execute_unprepared(
        "CREATE TEMP TABLE pages_sanitized_jsonb_roundtrip (payload JSONB NOT NULL)",
    )
    .await?;

    let source = json!({
        "pages": [{
            "id": "home-en",
            "flyPageMeta": {
                "title": "Rollback activated A EN",
                "description": "Rollback-activated artifact-loss recovery",
                "slug": "home"
            },
            "component": {
                "id": "root",
                "type": "wrapper",
                "components": [{
                    "id": "heading",
                    "type": "heading",
                    "tagName": "h1",
                    "content": "Rollback activated A EN"
                }]
            }
        }]
    });

    let before = PageBuilderStaticLandingEngine.sanitize_static_landing_project(&source)?;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO pages_sanitized_jsonb_roundtrip (payload) VALUES ($1)",
        vec![before.project_data().clone().into()],
    ))
    .await?;

    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT payload FROM pages_sanitized_jsonb_roundtrip".to_string(),
        ))
        .await?
        .ok_or_else(|| std::io::Error::other("JSONB roundtrip regression row is missing"))?;
    let roundtripped: Value = row.try_get("", "payload")?;
    let after = PageBuilderStaticLandingEngine.sanitize_static_landing_project(&roundtripped)?;

    assert_eq!(
        before.project_data(),
        &roundtripped,
        "PostgreSQL JSONB changed the retained sanitized project"
    );
    assert_eq!(
        before.sanitized_hash(),
        after.sanitized_hash(),
        "PostgreSQL JSONB roundtrip changed the policy-bound sanitized hash"
    );

    let reviewed = PageBuilderReviewedPublishRuntime::new(
        "sanitized-jsonb-roundtrip-postgres",
        json!({ "surface": "storefront", "channel": "web" }),
    )?;
    let before_materialized = PageBuilderStaticLandingEngine
        .compile_materialized_static_landing(before.project_data(), reviewed.preview_runtime()?)?;
    let after_materialized = PageBuilderStaticLandingEngine
        .compile_materialized_static_landing(after.project_data(), reviewed.preview_runtime()?)?;

    assert_eq!(
        before_materialized.artifact.identity.source_hash,
        after_materialized.artifact.identity.source_hash,
        "PostgreSQL JSONB roundtrip changed Fly source_hash"
    );
    assert_eq!(
        before_materialized.artifact.artifact_hash, after_materialized.artifact.artifact_hash,
        "PostgreSQL JSONB roundtrip changed Fly artifact_hash"
    );
    assert_eq!(
        before_materialized.identity.materialization_hash,
        after_materialized.identity.materialization_hash,
        "PostgreSQL JSONB roundtrip changed Page Builder materialization_hash"
    );
    Ok(())
}
