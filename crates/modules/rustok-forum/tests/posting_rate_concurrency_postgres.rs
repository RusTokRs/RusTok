//! Both create owners serialize the per-author cooldown on PostgreSQL.
//! A registered session blocker is observed for each contender before release;
//! a typed losing result must leave no owner or publication side effects.

#[path = "support/taxonomy_reads.rs"]
mod taxonomy_reads;
use rustok_forum as forum_under_test;
mod support;

use std::{fmt::Debug, sync::Arc};

use async_trait::async_trait;
use rustok_api::{
    PortError, SharedStaticModuleSettingsReader, SharedStaticModuleSettingsTransactionReader,
    StaticModuleSettingsReader, StaticModuleSettingsSnapshot,
    StaticModuleSettingsTransactionReader,
};
use rustok_core::{SecurityContext, UserRole};
use rustok_forum::{
    CreateReplyInput, CreateTopicInput, ForumError, ForumResult, ForumSettingsProviders,
    ReplyService, TopicService,
};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, Statement,
};
use uuid::Uuid;

use support::postgres::{execute, with_forum_create_contention, with_owned_postgres_forum_db};
use support::{TestResult, test_error};
use taxonomy_reads::TestTaxonomy;

const COOLDOWN_SECONDS: u64 = 60;

struct CooldownSettings;

fn snapshot(module_slug: &str) -> Option<StaticModuleSettingsSnapshot> {
    Some(StaticModuleSettingsSnapshot {
        enabled: Some(module_slug == "forum"),
        settings: serde_json::json!({
            "use_reactions": false,
            "rate_limit_new_topic_seconds": COOLDOWN_SECONDS,
            "rate_limit_new_reply_seconds": COOLDOWN_SECONDS,
        }),
    })
}

#[async_trait]
impl StaticModuleSettingsReader for CooldownSettings {
    async fn settings(
        &self,
        _tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        Ok(snapshot(module_slug))
    }
}

#[async_trait]
impl StaticModuleSettingsTransactionReader for CooldownSettings {
    async fn settings_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        Ok(snapshot(module_slug))
    }
}

fn settings_providers() -> ForumSettingsProviders {
    let reader = Arc::new(CooldownSettings);
    ForumSettingsProviders::default().with_static_readers(
        SharedStaticModuleSettingsReader(reader.clone()),
        SharedStaticModuleSettingsTransactionReader(reader),
    )
}

fn topic_input(category_id: Uuid, slug: &str) -> CreateTopicInput {
    CreateTopicInput {
        locale: "en".into(),
        category_id,
        title: format!("Concurrent {slug}"),
        slug: Some(slug.into()),
        body: rustok_api::RichTextDocument::single_paragraph("Body"),
        metadata: serde_json::json!({}),
        tags: Vec::new(),
        channel_slugs: None,
    }
}

fn reply_input(body: &str) -> CreateReplyInput {
    CreateReplyInput {
        locale: "en".into(),
        content: rustok_api::RichTextDocument::single_paragraph(body),
        parent_reply_id: None,
    }
}

#[derive(Clone, Copy)]
struct Seed {
    tenant: Uuid,
    category: Uuid,
    author: Uuid,
    other_author: Uuid,
}

async fn seed(db: &DatabaseConnection) -> TestResult<Seed> {
    let seed = Seed {
        tenant: Uuid::new_v4(),
        category: Uuid::new_v4(),
        author: Uuid::new_v4(),
        other_author: Uuid::new_v4(),
    };
    execute(
        db,
        format!(
            "INSERT INTO tenants (id) VALUES ('{tenant}');
             INSERT INTO users (id, tenant_id) VALUES ('{author}', '{tenant}'), ('{other}', '{tenant}');
             INSERT INTO forum_categories (id, tenant_id, moderated, topic_count, reply_count)
             VALUES ('{category}', '{tenant}', FALSE, 0, 0);",
            tenant = seed.tenant, author = seed.author, other = seed.other_author, category = seed.category,
        ),
    ).await?;
    Ok(seed)
}

fn taxonomy_fixture(seed: Seed) -> Arc<TestTaxonomy> {
    let mut taxonomy = TestTaxonomy::new();
    taxonomy.tenant = seed.tenant;
    taxonomy.category = seed.category;
    taxonomy.parent_projection = Some([(seed.category, None)].into_iter().collect());
    taxonomy.require_transaction = true;
    Arc::new(taxonomy)
}

fn customer(id: Uuid) -> SecurityContext {
    SecurityContext::new(UserRole::Customer, Some(id))
}

fn bus(db: &DatabaseConnection) -> TransactionalEventBus {
    TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())))
}

fn topic_service(db: DatabaseConnection, taxonomy: Arc<TestTaxonomy>) -> TopicService {
    TopicService::new(db.clone(), bus(&db))
        .with_settings_providers(settings_providers())
        .with_taxonomy_port(taxonomy)
}

fn reply_service(db: DatabaseConnection, taxonomy: Arc<TestTaxonomy>) -> ReplyService {
    ReplyService::new(db.clone(), bus(&db))
        .with_settings_providers(settings_providers())
        .with_taxonomy_port(taxonomy)
}

fn assert_one_winner<T: Debug>(outcomes: &[ForumResult<T>; 2]) {
    assert_eq!(
        outcomes.iter().filter(|result| result.is_ok()).count(),
        1,
        "exactly one concurrent create must commit: {outcomes:?}"
    );
    assert_eq!(outcomes.iter().filter(|result| matches!(result,
        Err(ForumError::RateLimited { retry_after_seconds }) if (1..=COOLDOWN_SECONDS).contains(retry_after_seconds)
    )).count(), 1, "the loser must have a bounded typed cooldown: {outcomes:?}");
}

async fn scalar(db: &DatabaseConnection, sql: String) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_string(DatabaseBackend::Postgres, sql))
        .await?
        .ok_or_else(|| test_error("missing cooldown evidence row"))?;
    Ok(row.try_get("", "value")?)
}

// Count the committed rows, translations, publication events and owner counters
// together; the losing command must leave no partial state.
async fn assert_topic_state(db: &DatabaseConnection, seed: Seed, count: i64) -> TestResult<()> {
    let t = seed.tenant;
    let c = seed.category;
    for sql in [
        format!("SELECT COUNT(*)::bigint AS value FROM forum_topics WHERE tenant_id = '{t}'"),
        format!(
            "SELECT COUNT(*)::bigint AS value FROM forum_topics WHERE tenant_id = '{t}' AND category_id = '{c}' AND status = 'open'"
        ),
        format!(
            "SELECT COUNT(*)::bigint AS value FROM forum_topic_translations WHERE tenant_id = '{t}'"
        ),
        format!(
            "SELECT COUNT(*)::bigint AS value FROM sys_events WHERE tenant_id = '{t}' AND event_type = 'forum.topic.created'"
        ),
        format!(
            "SELECT topic_count::bigint AS value FROM forum_categories WHERE tenant_id = '{t}' AND id = '{c}'"
        ),
        format!(
            "SELECT COALESCE(SUM(topic_count), 0)::bigint AS value FROM forum_user_stats WHERE tenant_id = '{t}'"
        ),
    ] {
        assert_eq!(scalar(db, sql.clone()).await?, count, "{sql}");
    }
    assert_eq!(scalar(db, format!("SELECT topic_count::bigint AS value FROM forum_user_stats WHERE tenant_id = '{t}' AND user_id = '{}'", seed.author)).await?, 1);
    Ok(())
}

async fn assert_reply_state(
    db: &DatabaseConnection,
    seed: Seed,
    topic: Uuid,
    count: i64,
) -> TestResult<()> {
    let t = seed.tenant;
    let c = seed.category;
    for sql in [
        format!("SELECT COUNT(*)::bigint AS value FROM forum_replies WHERE tenant_id = '{t}'"),
        format!(
            "SELECT COUNT(*)::bigint AS value FROM forum_replies WHERE tenant_id = '{t}' AND topic_id = '{topic}' AND status = 'approved'"
        ),
        format!("SELECT COUNT(*)::bigint AS value FROM forum_reply_bodies WHERE tenant_id = '{t}'"),
        format!(
            "SELECT COUNT(*)::bigint AS value FROM sys_events WHERE tenant_id = '{t}' AND event_type = 'forum.topic.replied'"
        ),
        format!(
            "SELECT reply_count::bigint AS value FROM forum_categories WHERE tenant_id = '{t}' AND id = '{c}'"
        ),
        format!(
            "SELECT reply_count::bigint AS value FROM forum_topics WHERE tenant_id = '{t}' AND id = '{topic}'"
        ),
        format!(
            "SELECT COALESCE(SUM(reply_count), 0)::bigint AS value FROM forum_user_stats WHERE tenant_id = '{t}'"
        ),
    ] {
        assert_eq!(scalar(db, sql.clone()).await?, count, "{sql}");
    }
    assert_eq!(scalar(db, format!("SELECT COUNT(*)::bigint AS value FROM forum_replies WHERE tenant_id = '{t}' AND topic_id = '{topic}' AND position BETWEEN 1 AND {count}")).await?, count);
    assert_eq!(scalar(db, format!("SELECT next_reply_position AS value FROM forum_topics WHERE tenant_id = '{t}' AND id = '{topic}'")).await?, count + 1);
    assert_eq!(scalar(db, format!("SELECT reply_count::bigint AS value FROM forum_user_stats WHERE tenant_id = '{t}' AND user_id = '{}'", seed.author)).await?, 1);
    Ok(())
}

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn concurrent_topic_creates_by_the_same_author_honor_the_cooldown() -> TestResult<()> {
    with_owned_postgres_forum_db("posting_rate_topic", |database| async move {
        let seed = seed(&database.db).await?;
        let taxonomy = taxonomy_fixture(seed);
        let outcomes = with_forum_create_contention(&database, seed.tenant, |[a, b]| {
            let first = topic_service(a, taxonomy.clone());
            let second = topic_service(b, taxonomy.clone());
            async move {
                let (one, two) = tokio::join!(
                    first.create(
                        rustok_api::StorageScope::try_from(seed.tenant).expect("fixture storage"),
                        customer(seed.author),
                        topic_input(seed.category, "rate-one")
                    ),
                    second.create(
                        rustok_api::StorageScope::try_from(seed.tenant).expect("fixture storage"),
                        customer(seed.author),
                        topic_input(seed.category, "rate-two")
                    ),
                );
                Ok([one, two])
            }
        })
        .await?;
        assert_one_winner(&outcomes);
        assert_topic_state(&database.db, seed, 1).await?;
        topic_service(database.db.clone(), taxonomy)
            .create(
                rustok_api::StorageScope::try_from(seed.tenant).expect("fixture storage"),
                customer(seed.other_author),
                topic_input(seed.category, "rate-other"),
            )
            .await?;
        assert_topic_state(&database.db, seed, 2).await
    })
    .await
}

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn concurrent_reply_creates_by_the_same_author_honor_the_cooldown() -> TestResult<()> {
    with_owned_postgres_forum_db("posting_rate_reply", |database| async move {
        let seed = seed(&database.db).await?;
        let taxonomy = taxonomy_fixture(seed);
        // The successful topic starts only the topic cooldown. Its author can
        // still post the first reply; the concurrent second reply is refused.
        let topic = topic_service(database.db.clone(), taxonomy.clone())
            .create(
                rustok_api::StorageScope::try_from(seed.tenant).expect("fixture storage"),
                customer(seed.author),
                topic_input(seed.category, "reply-rate-topic"),
            )
            .await?
            .id;
        let outcomes = with_forum_create_contention(&database, seed.tenant, |[a, b]| {
            let first = reply_service(a, taxonomy.clone());
            let second = reply_service(b, taxonomy.clone());
            async move {
                let (one, two) = tokio::join!(
                    first.create(
                        rustok_api::StorageScope::try_from(seed.tenant).expect("fixture storage"),
                        customer(seed.author),
                        topic,
                        reply_input("rate-one")
                    ),
                    second.create(
                        rustok_api::StorageScope::try_from(seed.tenant).expect("fixture storage"),
                        customer(seed.author),
                        topic,
                        reply_input("rate-two")
                    ),
                );
                Ok([one, two])
            }
        })
        .await?;
        assert_one_winner(&outcomes);
        assert_reply_state(&database.db, seed, topic, 1).await?;
        reply_service(database.db.clone(), taxonomy)
            .create(
                rustok_api::StorageScope::try_from(seed.tenant).expect("fixture storage"),
                customer(seed.other_author),
                topic,
                reply_input("rate-other"),
            )
            .await?;
        assert_reply_state(&database.db, seed, topic, 2).await
    })
    .await
}
