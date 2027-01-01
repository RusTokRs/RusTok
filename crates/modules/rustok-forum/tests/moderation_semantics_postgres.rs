#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;
#[path = "support/taxonomy_reads.rs"]
mod taxonomy_reads;

use rustok_forum as forum_under_test;

mod support;

use std::sync::Arc;

use rustok_core::{SecurityContext, UserRole, events::EventTransport};
use rustok_forum::{CreateReplyInput, ForumError, ModerationService, ReplyService};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

use support::postgres::{execute, with_owned_postgres_forum_db};
use support::{TestResult, test_error};
use taxonomy_reads::TestTaxonomy;

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn postgres_locked_topic_rejects_reply_without_side_effects() -> TestResult<()> {
    with_owned_postgres_forum_db("reply_locked", |context| async move {
        let locked = seed_forum(&context.db, false, true).await?;
        let taxonomy = taxonomy_fixture(&locked);
        let locked_result = ReplyService::new(context.db.clone(), event_bus(context.db.clone()))
            .with_settings_providers(posting_cooldown::zero_cooldown_providers())
            .with_taxonomy_port(taxonomy.clone())
            .create(
                rustok_api::StorageScope::try_from(locked.tenant_id).expect("fixture storage"),
                customer_security(locked.author_id),
                locked.topic_id,
                reply_input("must be rejected"),
            )
            .await;
        assert!(
            matches!(&locked_result, Err(ForumError::TopicLocked)),
            "expected TopicLocked, got {locked_result:?}"
        );
        assert_eq!(reply_count(&context.db, &locked).await?, 0);
        assert_public_state(&context.db, &locked, 0, 0).await?;
        assert_eq!(
            scalar_i64(
                &context.db,
                "SELECT COUNT(*)::bigint AS value FROM forum_reply_bodies"
            )
            .await?,
            0
        );
        assert_eq!(
            scalar_i64(
                &context.db,
                "SELECT COUNT(*)::bigint AS value FROM sys_events"
            )
            .await?,
            0
        );
        assert!(taxonomy.calls.lock().unwrap().contains(&"parents"));
        Ok(())
    })
    .await
}

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin database"]
async fn postgres_pending_reply_publication_and_reappearance_account_once() -> TestResult<()> {
    with_owned_postgres_forum_db("reply_publication", |context| async move {
        let moderated = seed_forum(&context.db, true, false).await?;
        let taxonomy = taxonomy_fixture(&moderated);
        let bus = event_bus(context.db.clone());
        let reply = ReplyService::new(context.db.clone(), bus.clone())
            .with_settings_providers(posting_cooldown::zero_cooldown_providers())
            .with_taxonomy_port(taxonomy.clone())
            .create(
                rustok_api::StorageScope::try_from(moderated.tenant_id).expect("fixture storage"),
                customer_security(moderated.author_id),
                moderated.topic_id,
                reply_input("pending reply"),
            )
            .await?;
        if reply.status != "pending" {
            return Err(test_error(format!(
                "moderated category produced unexpected reply status `{}`",
                reply.status
            )));
        }

        assert_reply_status(&context.db, moderated.tenant_id, reply.id, "pending").await?;
        assert_public_state(&context.db, &moderated, 0, 0).await?;

        assert_eq!(reply_count(&context.db, &moderated).await?, 1);
        let moderation =
            ModerationService::new(context.db.clone(), bus).with_taxonomy_port(taxonomy.clone());
        moderation
            .approve_reply(
                rustok_api::StorageScope::try_from(moderated.tenant_id).expect("fixture storage"),
                reply.id,
                moderated.topic_id,
                admin_security(moderated.admin_id),
            )
            .await?;
        assert_reply_status(&context.db, moderated.tenant_id, reply.id, "approved").await?;
        assert_public_state(&context.db, &moderated, 1, 1).await?;

        moderation
            .hide_reply(
                rustok_api::StorageScope::try_from(moderated.tenant_id).expect("fixture storage"),
                reply.id,
                moderated.topic_id,
                admin_security(moderated.admin_id),
            )
            .await?;
        assert_reply_status(&context.db, moderated.tenant_id, reply.id, "hidden").await?;
        assert_public_state(&context.db, &moderated, 0, 1).await?;
        // Reappearances repair counters without re-emitting the notification event.
        moderation
            .approve_reply(
                rustok_api::StorageScope::try_from(moderated.tenant_id).expect("fixture storage"),
                reply.id,
                moderated.topic_id,
                admin_security(moderated.admin_id),
            )
            .await?;
        assert_reply_status(&context.db, moderated.tenant_id, reply.id, "approved").await?;
        assert_public_state(&context.db, &moderated, 1, 1).await?;
        moderation
            .reject_reply(
                rustok_api::StorageScope::try_from(moderated.tenant_id).expect("fixture storage"),
                reply.id,
                moderated.topic_id,
                admin_security(moderated.admin_id),
            )
            .await?;
        assert_reply_status(&context.db, moderated.tenant_id, reply.id, "rejected").await?;
        assert_public_state(&context.db, &moderated, 0, 1).await?;
        moderation
            .approve_reply(
                rustok_api::StorageScope::try_from(moderated.tenant_id).expect("fixture storage"),
                reply.id,
                moderated.topic_id,
                admin_security(moderated.admin_id),
            )
            .await?;
        assert_reply_status(&context.db, moderated.tenant_id, reply.id, "approved").await?;
        assert_public_state(&context.db, &moderated, 1, 1).await?;

        assert_eq!(reply_count(&context.db, &moderated).await?, 1);
        assert!(taxonomy.calls.lock().unwrap().contains(&"parents"));
        Ok(())
    })
    .await
}

#[derive(Clone, Copy)]
struct ForumSeed {
    tenant_id: Uuid,
    category_id: Uuid,
    topic_id: Uuid,
    author_id: Uuid,
    admin_id: Uuid,
}

async fn seed_forum(
    db: &DatabaseConnection,
    moderated: bool,
    locked: bool,
) -> TestResult<ForumSeed> {
    let seed = ForumSeed {
        tenant_id: Uuid::new_v4(),
        category_id: Uuid::new_v4(),
        topic_id: Uuid::new_v4(),
        author_id: Uuid::new_v4(),
        admin_id: Uuid::new_v4(),
    };
    execute(
        db,
        format!(
            "INSERT INTO tenants (id) VALUES ('{}');
             INSERT INTO users (id, tenant_id) VALUES ('{}', '{}'), ('{}', '{}');
             INSERT INTO forum_categories
                (id, tenant_id, moderated, topic_count, reply_count)
             VALUES
                ('{}', '{}', {}, 1, 0);
             INSERT INTO forum_topics
                (id, tenant_id, category_id, status, metadata, is_pinned, is_locked, reply_count)
             VALUES
                ('{}', '{}', '{}', 'open', '{{}}', FALSE, {}, 0);",
            seed.tenant_id,
            seed.author_id,
            seed.tenant_id,
            seed.admin_id,
            seed.tenant_id,
            seed.category_id,
            seed.tenant_id,
            if moderated { "TRUE" } else { "FALSE" },
            seed.topic_id,
            seed.tenant_id,
            seed.category_id,
            if locked { "TRUE" } else { "FALSE" },
        ),
    )
    .await?;
    Ok(seed)
}

// Owner-local contract: assert real Forum commands, PostgreSQL and Outbox.
// Use the existing strict read-only Taxonomy test provider, not a fallback
// or production adapter. Native composition is verified separately.
fn taxonomy_fixture(seed: &ForumSeed) -> Arc<TestTaxonomy> {
    let mut taxonomy = TestTaxonomy::new();
    taxonomy.tenant = seed.tenant_id;
    taxonomy.category = seed.category_id;
    taxonomy.parent_projection = Some([(seed.category_id, None)].into_iter().collect());
    taxonomy.require_transaction = true;
    Arc::new(taxonomy)
}

async fn reply_count(db: &DatabaseConnection, seed: &ForumSeed) -> TestResult<i64> {
    scalar_i64(db, format!(
        "SELECT COUNT(*)::bigint AS value FROM forum_replies WHERE tenant_id = '{}' AND topic_id = '{}'",
        seed.tenant_id, seed.topic_id,
    )).await
}

async fn assert_reply_status(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    reply_id: Uuid,
    status: &str,
) -> TestResult<()> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT status::text AS status FROM forum_replies WHERE tenant_id = $1 AND id = $2",
            [tenant_id.into(), reply_id.into()],
        ))
        .await?
        .ok_or_else(|| test_error("moderation reply disappeared"))?;
    assert_eq!(row.try_get::<String>("", "status")?, status);
    Ok(())
}

async fn assert_public_state(
    db: &sea_orm::DatabaseConnection,
    seed: &ForumSeed,
    expected_count: i64,
    expected_replied_events: i64,
) -> TestResult<()> {
    let topic_count = scalar_i64(
        db,
        format!(
            "SELECT reply_count::bigint AS value
             FROM forum_topics
             WHERE tenant_id = '{}' AND id = '{}'",
            seed.tenant_id, seed.topic_id
        ),
    )
    .await?;
    let category_count = scalar_i64(
        db,
        format!(
            "SELECT reply_count::bigint AS value
             FROM forum_categories
             WHERE tenant_id = '{}' AND id = '{}'",
            seed.tenant_id, seed.category_id
        ),
    )
    .await?;
    let user_count = scalar_i64(
        db,
        format!(
            "SELECT COALESCE((SELECT reply_count FROM forum_user_stats
             WHERE tenant_id = '{}' AND user_id = '{}'), 0)::bigint AS value",
            seed.tenant_id, seed.author_id
        ),
    )
    .await?;
    let replied_events = scalar_i64(
        db,
        format!(
            "SELECT COUNT(*)::bigint AS value FROM sys_events
             WHERE event_type = 'forum.topic.replied' AND tenant_id = '{}'",
            seed.tenant_id,
        ),
    )
    .await?;

    if topic_count != expected_count
        || category_count != expected_count
        || user_count != expected_count
        || replied_events != expected_replied_events
    {
        return Err(test_error(format!(
            "unexpected public reply state: topic={topic_count}, category={category_count}, \
             user={user_count}, events={replied_events}; expected count={expected_count}, \
             events={expected_replied_events}"
        )));
    }
    Ok(())
}

fn event_bus(db: sea_orm::DatabaseConnection) -> TransactionalEventBus {
    let transport = OutboxTransport::new(db);
    assert!(transport.supports_transactional_writes());
    TransactionalEventBus::new(Arc::new(transport))
}

fn customer_security(user_id: Uuid) -> SecurityContext {
    SecurityContext::new(UserRole::Customer, Some(user_id))
}

fn admin_security(user_id: Uuid) -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(user_id))
}

fn reply_input(content: &str) -> CreateReplyInput {
    CreateReplyInput {
        locale: "en".to_string(),
        content: rustok_api::RichTextDocument::single_paragraph(content),
        parent_reply_id: None,
    }
}

async fn scalar_i64(db: &sea_orm::DatabaseConnection, sql: impl Into<String>) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            sql.into(),
        ))
        .await?
        .ok_or_else(|| test_error("scalar query returned no row"))?;
    Ok(row.try_get("", "value")?)
}
