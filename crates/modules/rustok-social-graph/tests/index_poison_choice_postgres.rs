#![cfg(feature = "index-consumer")]

use std::{error::Error, sync::Arc, time::Duration};

use rustok_core::MigrationSource;
use rustok_iggy_connector::migrations::{
    ConsumerPoisonIdentity, ConsumerPoisonPublishClaim, ConsumerPoisonReceiptError,
    ConsumerPoisonReceiptStore,
};
use rustok_social_graph::SocialGraphModule;
use rustok_social_graph::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
use rustok_social_graph::index_dlq_receipt::{
    SocialGraphIndexDlqIdentity, SocialGraphIndexDlqPublishClaim, SocialGraphIndexDlqReceiptError,
    SocialGraphIndexDlqReceiptStore,
};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;
const DATABASE_ENV: &str = "RUSTOK_SOCIAL_GRAPH_INDEX_POISON_TEST_DATABASE_URL";
const LEASE: Duration = Duration::from_secs(30);

async fn connect(url: &str, schema: Option<&str>) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(url.to_owned());
    options.max_connections(1).min_connections(1).sqlx_logging(false);
    let db = Database::connect(options).await?;
    if let Some(schema) = schema {
        db.execute_unprepared(&format!(r#"SET search_path TO "{schema}", public"#)).await?;
    }
    Ok(db)
}

fn identities(tenant: Uuid, offset: u64) -> TestResult<(SocialGraphIndexDlqIdentity, ConsumerPoisonIdentity)> {
    let bytes = vec![0xff, 0x01];
    Ok((
        SocialGraphIndexDlqIdentity::new(
            tenant, Uuid::new_v4(), SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
            "rustok", "domain", 1, offset, bytes.clone(),
        )?,
        ConsumerPoisonIdentity::new(
            Uuid::new_v4(), SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
            "rustok", "domain", 1, offset, bytes,
        )?,
    ))
}

#[tokio::test]
async fn owner_and_neutral_poison_choices_are_mutually_exclusive() -> TestResult<()> {
    let url = match std::env::var(DATABASE_ENV).or_else(|_| std::env::var("DATABASE_URL")) {
        Ok(url) if url.starts_with("postgres://") || url.starts_with("postgresql://") => url,
        _ => {
            tracing::warn!("{DATABASE_ENV} is not configured; skipping PostgreSQL poison-choice fixture");
            return Ok(());
        }
    };
    let control = connect(&url, None).await?;
    let schema = format!("rustok_sg_choice_{}", Uuid::new_v4().simple());
    control.execute_unprepared(&format!(r#"CREATE SCHEMA "{schema}""#)).await?;
    let result: TestResult<()> = async {
        let owner_db = connect(&url, Some(&schema)).await?;
        let neutral_db = connect(&url, Some(&schema)).await?;
        owner_db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY)").await?;
        let manager = SchemaManager::new(&owner_db);
        for migration in rustok_iggy_connector::migrations::migrations() {
            migration.up(&manager).await?;
        }
        let migration = SocialGraphModule::new().migrations().into_iter()
            .find(|migration| migration.name() == "m20260727_000004_create_index_dlq_receipts")
            .ok_or("missing Social Graph owner receipt migration")?;
        migration.up(&manager).await?;
        let tenant = Uuid::new_v4();
        owner_db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres, "INSERT INTO tenants (id) VALUES ($1)", vec![tenant.into()],
        )).await?;
        let owner = SocialGraphIndexDlqReceiptStore::new(owner_db);
        let neutral = ConsumerPoisonReceiptStore::new(neutral_db)
            .with_claim_guard(Arc::new(owner.clone()));

        let (owner_id, neutral_id) = identities(tenant, 10)?;
        assert_eq!(owner.reserve_and_claim(&owner_id, "fixture.owner", 1, Uuid::new_v4(), LEASE).await?,
            SocialGraphIndexDlqPublishClaim::Claimed);
        assert!(matches!(neutral.reserve_and_claim(&neutral_id, "fixture.neutral", 1, Uuid::new_v4(), LEASE).await,
            Err(ConsumerPoisonReceiptError::IdentityConflict)));
        assert!(neutral.find(&neutral_id).await?.is_none());

        let (owner_id, neutral_id) = identities(tenant, 11)?;
        assert_eq!(neutral.reserve_and_claim(&neutral_id, "fixture.neutral", 1, Uuid::new_v4(), LEASE).await?,
            ConsumerPoisonPublishClaim::Claimed);
        assert!(matches!(owner.reserve_and_claim(&owner_id, "fixture.owner", 1, Uuid::new_v4(), LEASE).await,
            Err(SocialGraphIndexDlqReceiptError::IdentityConflict)));
        assert!(owner.find(&owner_id).await?.is_none());

        // Two independent connections: whichever transaction commits its
        // choice first makes the competing claim fail without inserting a row.
        for offset in 12..20 {
            let (owner_id, neutral_id) = identities(tenant, offset)?;
            let (owner_claim, neutral_claim) = tokio::time::timeout(Duration::from_secs(10), async {
                tokio::join!(
                    owner.reserve_and_claim(&owner_id, "fixture.owner", 1, Uuid::new_v4(), LEASE),
                    neutral.reserve_and_claim(&neutral_id, "fixture.neutral", 1, Uuid::new_v4(), LEASE),
                )
            }).await?;
            assert!(matches!((&owner_claim, &neutral_claim),
                (Ok(SocialGraphIndexDlqPublishClaim::Claimed), Err(ConsumerPoisonReceiptError::IdentityConflict))
                | (Err(SocialGraphIndexDlqReceiptError::IdentityConflict), Ok(ConsumerPoisonPublishClaim::Claimed))
            ), "unexpected concurrent outcomes: {owner_claim:?}, {neutral_claim:?}");
            assert_ne!(owner.find(&owner_id).await?.is_some(), neutral.find(&neutral_id).await?.is_some());
        }
        Ok(())
    }.await;
    control.execute_unprepared(&format!(r#"DROP SCHEMA "{schema}" CASCADE"#)).await?;
    result
}
