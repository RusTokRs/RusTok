#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;

use std::sync::Arc;

use rustok_api::{AuthContext, Permission};
use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput, ForumContentTarget,
    ForumError, ForumModule, ForumQuoteContentReadService, ForumTopicReadOperation,
    ForumTopicReadTransport, ModerationService, ReplyService, RevisionService, TopicService,
    UpdateReplyInput, UpdateTopicInput, topic_read_audience_port_context,
};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, Statement,
    TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

async fn setup() -> TestResult<(DatabaseConnection, TransactionalEventBus)> {
    let mut options = ConnectOptions::new(format!(
        "sqlite:file:forum_publication_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    ));
    options
        .max_connections(5)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;
    let manager = SchemaManager::new(&db);
    for migration in OutboxModule.migrations() {
        migration.up(&manager).await?;
    }
    for migration in TaxonomyModule.migrations() {
        migration.up(&manager).await?;
    }
    db.execute_unprepared(
        "CREATE TABLE IF NOT EXISTS users (id TEXT NOT NULL PRIMARY KEY, tenant_id TEXT NOT NULL)",
    )
    .await?;
    flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
    for migration in ForumModule.migrations() {
        migration.up(&manager).await?;
    }
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    Ok((db, events))
}

fn security(role: UserRole, user: Uuid) -> SecurityContext {
    SecurityContext::new(role, Some(user))
}

async fn category(
    db: &DatabaseConnection,
    tenant: Uuid,
    actor: SecurityContext,
    moderated: bool,
) -> TestResult<Uuid> {
    Ok(CategoryService::new(db.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            actor,
            CreateCategoryInput {
                locale: "en".to_owned(),
                name: "Lifecycle category".to_owned(),
                slug: "lifecycle-category".to_owned(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated,
            },
        )
        .await?
        .id)
}

async fn topic(
    db: &DatabaseConnection,
    events: &TransactionalEventBus,
    tenant: Uuid,
    author: SecurityContext,
    category_id: Uuid,
    held: bool,
) -> TestResult<Uuid> {
    let settings = posting_cooldown::zero_cooldown_providers_with(
        serde_json::json!({ "pre_moderation_enabled": held }),
    );
    Ok(TopicService::new(db.clone(), events.clone())
        .with_settings_providers(settings)
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            author,
            CreateTopicInput {
                locale: "en".to_owned(),
                category_id,
                title: "Publication lifecycle".to_owned(),
                slug: Some("publication-lifecycle".to_owned()),
                body: rustok_api::RichTextDocument::single_paragraph("Body"),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        )
        .await?
        .id)
}

async fn scalar(db: &DatabaseConnection, sql: String) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_string(DatabaseBackend::Sqlite, sql))
        .await?
        .ok_or_else(|| std::io::Error::other("missing scalar"))?;
    Ok(row.try_get("", "value")?)
}

async fn created_events(db: &DatabaseConnection) -> TestResult<i64> {
    scalar(
        db,
        "SELECT COUNT(*) AS value FROM sys_events WHERE event_type = 'forum.topic.created'"
            .to_owned(),
    )
    .await
}

async fn replied_events(db: &DatabaseConnection) -> TestResult<i64> {
    scalar(
        db,
        "SELECT COUNT(*) AS value FROM sys_events WHERE event_type = 'forum.topic.replied'"
            .to_owned(),
    )
    .await
}

async fn category_count(
    db: &DatabaseConnection,
    tenant: Uuid,
    category_id: Uuid,
    field: &str,
) -> TestResult<i64> {
    assert!(matches!(field, "topic_count" | "reply_count"));
    scalar(
        db,
        format!(
            "SELECT {field} AS value FROM forum_categories WHERE tenant_id = X'{}' AND id = X'{}'",
            hex::encode(tenant.as_bytes()),
            hex::encode(category_id.as_bytes())
        ),
    )
    .await
}

async fn user_stat(
    db: &DatabaseConnection,
    tenant: Uuid,
    user: Uuid,
    field: &str,
) -> TestResult<i64> {
    assert!(matches!(
        field,
        "topic_count" | "reply_count" | "solution_count"
    ));
    scalar(
        db,
        format!(
            "SELECT {field} AS value FROM forum_user_stats WHERE tenant_id = X'{}' AND user_id = X'{}'",
            hex::encode(tenant.as_bytes()),
            hex::encode(user.as_bytes())
        ),
    )
    .await
}
#[tokio::test]
async fn pending_approval_emits_creation_only_at_first_publication() -> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    let author = security(UserRole::Admin, author_id);
    let category_id = category(&db, tenant, author.clone(), false).await?;
    let id = topic(&db, &events, tenant, author.clone(), category_id, true).await?;
    let moderation = ModerationService::new(db.clone(), events);

    assert_eq!(created_events(&db).await?, 0);
    assert_eq!(
        category_count(&db, tenant, category_id, "topic_count").await?,
        1
    );

    moderation
        .reopen_topic(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            id,
            author.clone(),
        )
        .await?;
    assert_eq!(created_events(&db).await?, 1);

    moderation
        .archive_topic(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            id,
            author.clone(),
        )
        .await?;
    assert_eq!(
        scalar(
            &db,
            format!(
                "SELECT is_locked AS value FROM forum_topics WHERE id = X'{}'",
                hex::encode(id.as_bytes())
            )
        )
        .await?,
        1
    );
    assert_eq!(
        category_count(&db, tenant, category_id, "topic_count").await?,
        0
    );

    moderation
        .reopen_topic(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            id,
            author,
        )
        .await?;
    assert_eq!(
        category_count(&db, tenant, category_id, "topic_count").await?,
        1
    );
    assert_eq!(created_events(&db).await?, 1);
    Ok(())
}

#[tokio::test]
async fn pending_topic_restores_without_publication_and_blocks_lossy_rollback() -> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant).expect("fixture storage");
    let admin = security(UserRole::Admin, Uuid::new_v4());
    let author = security(UserRole::Customer, Uuid::new_v4());
    let category_id = category(&db, tenant, admin.clone(), false).await?;
    let topic_id = topic(&db, &events, tenant, author.clone(), category_id, true).await?;
    let service = TopicService::new(db.clone(), events).with_settings_providers(
        posting_cooldown::zero_cooldown_providers_with(
            serde_json::json!({ "allow_user_content_deletion": true }),
        ),
    );

    service.delete(storage, topic_id, author).await?;
    let snapshot = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "SELECT previous_status, reason FROM forum_topic_delete_snapshots WHERE tenant_id = ? AND topic_id = ?",
            [tenant.into(), topic_id.into()],
        ))
        .await?
        .ok_or("pending topic delete must retain a snapshot")?;
    assert_eq!(
        snapshot.try_get::<String>("", "previous_status")?,
        "pending"
    );
    assert_eq!(snapshot.try_get::<String>("", "reason")?, "user_request");

    let migration = ForumModule
        .migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261109_000044_allow_pending_topic_snapshots")
        .ok_or("pending snapshot migration must be registered")?;
    let txn = db.begin().await?;
    let error = migration
        .down(&SchemaManager::new(&txn))
        .await
        .expect_err("rollback must preserve pending snapshots");
    assert!(error.to_string().contains("pending Forum topic snapshots"));
    txn.rollback().await?;

    service.restore(storage, topic_id, admin).await?;
    assert_eq!(created_events(&db).await?, 0);
    assert_eq!(
        category_count(&db, tenant, category_id, "topic_count").await?,
        1
    );
    assert_eq!(
        scalar(&db, format!("SELECT count(*) AS value FROM forum_topics WHERE id = X'{}' AND status = 'pending' AND deleted_at IS NULL", hex::encode(topic_id.as_bytes()))).await?,
        1
    );

    let txn = db.begin().await?;
    migration.down(&SchemaManager::new(&txn)).await?;
    migration.up(&SchemaManager::new(&txn)).await?;
    txn.commit().await?;
    Ok(())
}
#[tokio::test]
async fn archived_thread_releases_and_restores_category_and_author_counters() -> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    let reply_author_id = Uuid::new_v4();
    let author = security(UserRole::Admin, author_id);
    let reply_author = security(UserRole::Customer, reply_author_id);
    let category_id = category(&db, tenant, author.clone(), false).await?;
    let topic_id = topic(&db, &events, tenant, author.clone(), category_id, false).await?;
    let reply = ReplyService::new(db.clone(), events.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply_author,
            topic_id,
            CreateReplyInput {
                locale: "en".to_owned(),
                content: rustok_api::RichTextDocument::single_paragraph("An answer"),
                parent_reply_id: None,
            },
        )
        .await?;
    let moderation = ModerationService::new(db.clone(), events);
    moderation
        .mark_solution(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            topic_id,
            reply.id,
            author.clone(),
        )
        .await?;

    assert_eq!(created_events(&db).await?, 1);
    assert_eq!(
        category_count(&db, tenant, category_id, "reply_count").await?,
        1
    );
    assert_eq!(
        user_stat(&db, tenant, reply_author_id, "reply_count").await?,
        1
    );
    assert_eq!(
        user_stat(&db, tenant, reply_author_id, "solution_count").await?,
        1
    );

    moderation
        .archive_topic(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            topic_id,
            author.clone(),
        )
        .await?;
    // Solution writes are forbidden on archived topics and cannot move
    // statistics while the topic is hidden.
    assert!(
        moderation
            .mark_solution(
                rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
                topic_id,
                reply.id,
                author.clone()
            )
            .await
            .is_err()
    );
    assert!(
        moderation
            .clear_solution(
                rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
                topic_id,
                author.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(
        category_count(&db, tenant, category_id, "topic_count").await?,
        0
    );
    assert_eq!(
        category_count(&db, tenant, category_id, "reply_count").await?,
        0
    );
    assert_eq!(user_stat(&db, tenant, author_id, "topic_count").await?, 0);
    assert_eq!(
        user_stat(&db, tenant, reply_author_id, "reply_count").await?,
        0
    );
    assert_eq!(
        user_stat(&db, tenant, reply_author_id, "solution_count").await?,
        0
    );

    moderation
        .reopen_topic(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            topic_id,
            author,
        )
        .await?;
    assert_eq!(created_events(&db).await?, 1);
    assert_eq!(
        category_count(&db, tenant, category_id, "topic_count").await?,
        1
    );
    assert_eq!(
        category_count(&db, tenant, category_id, "reply_count").await?,
        1
    );
    assert_eq!(user_stat(&db, tenant, author_id, "topic_count").await?, 1);
    assert_eq!(
        user_stat(&db, tenant, reply_author_id, "reply_count").await?,
        1
    );
    assert_eq!(
        user_stat(&db, tenant, reply_author_id, "solution_count").await?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn rejected_pending_topic_publishes_once_after_first_archive_restore() -> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let admin = security(UserRole::Admin, Uuid::new_v4());
    let category_id = category(&db, tenant, admin.clone(), false).await?;
    let topic_id = topic(&db, &events, tenant, admin.clone(), category_id, true).await?;
    let moderation = ModerationService::new(db.clone(), events);

    moderation
        .archive_topic(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            topic_id,
            admin.clone(),
        )
        .await?;
    assert_eq!(created_events(&db).await?, 0);
    moderation
        .reopen_topic(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            topic_id,
            admin.clone(),
        )
        .await?;
    assert_eq!(created_events(&db).await?, 1);
    moderation
        .archive_topic(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            topic_id,
            admin.clone(),
        )
        .await?;
    moderation
        .reopen_topic(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            topic_id,
            admin,
        )
        .await?;
    assert_eq!(created_events(&db).await?, 1);
    Ok(())
}
#[tokio::test]
async fn reply_approval_waits_for_repending_parent_without_consuming_first_publication()
-> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant).expect("fixture storage");
    let admin = security(UserRole::Admin, Uuid::new_v4());
    let replier_id = Uuid::new_v4();
    let replier = security(UserRole::Customer, replier_id);
    let category_id = category(&db, tenant, admin.clone(), true).await?;
    let topic_id = topic(&db, &events, tenant, admin.clone(), category_id, false).await?;
    let replies = ReplyService::new(db.clone(), events.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let reply = replies
        .create(
            storage,
            replier,
            topic_id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Moderated answer"),
                parent_reply_id: None,
            },
        )
        .await?;
    assert_eq!(reply.status, "pending");
    let target = ForumContentTarget::reply(reply.id);
    let revision = RevisionService::new(db.clone())
        .current_quote_revision(tenant, target, "en")
        .await?
        .ok_or("missing quote revision")?;
    let topics = TopicService::new(db.clone(), events.clone()).with_settings_providers(
        posting_cooldown::zero_cooldown_providers_with(
            serde_json::json!({ "pre_moderation_enabled": true }),
        ),
    );
    let updated = topics
        .update(
            storage,
            topic_id,
            admin.clone(),
            UpdateTopicInput {
                locale: "en".into(),
                body: Some(rustok_api::RichTextDocument::single_paragraph(
                    "Requires new approval",
                )),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(updated.status, "pending");
    let moderation = ModerationService::new(db.clone(), events);
    let id = hex::encode(reply.id.as_bytes());
    let tenant_hex = hex::encode(tenant.as_bytes());
    let approvals = format!(
        "SELECT COUNT(*) AS value FROM forum_domain_events
         WHERE tenant_id = X'{tenant_hex}' AND aggregate_id = X'{id}'
           AND aggregate_type = 'reply'
           AND event_type = 'forum.reply.status_changed'
           AND json_extract(payload, '$.new_status') = 'approved'"
    );
    let proof = format!(
        "SELECT COUNT(*) AS value FROM forum_quote_revision_content mapping
         JOIN forum_quote_content_publications publication
           ON publication.tenant_id = mapping.tenant_id AND publication.snapshot_id = mapping.snapshot_id
         WHERE mapping.tenant_id = X'{tenant_hex}' AND mapping.relation_revision_id = {revision}"
    );
    for hide_first in [false, true] {
        if hide_first {
            moderation
                .hide_reply(
                    rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
                    reply.id,
                    topic_id,
                    admin.clone(),
                )
                .await?;
        }
        let expected = if hide_first { "hidden" } else { "pending" };
        let error = moderation
            .approve_reply(
                rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
                reply.id,
                topic_id,
                admin.clone(),
            )
            .await
            .expect_err("reply approval must wait for the pending parent");
        assert!(matches!(error, ForumError::TopicAwaitingModeration));
        assert_eq!(
            scalar(
                &db,
                format!(
                    "SELECT COUNT(*) AS value FROM forum_replies WHERE tenant_id = X'{tenant_hex}'
             AND id = X'{id}' AND status = '{expected}'"
                )
            )
            .await?,
            1
        );
        assert_eq!(replied_events(&db).await?, 0);
        assert_eq!(scalar(&db, approvals.clone()).await?, 0);
        assert_eq!(scalar(&db, proof.clone()).await?, 0);
        assert_eq!(
            category_count(&db, tenant, category_id, "reply_count").await?,
            0
        );
    }
    moderation
        .reopen_topic(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            topic_id,
            admin.clone(),
        )
        .await?;
    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    assert_eq!(replied_events(&db).await?, 1);
    assert_eq!(scalar(&db, approvals).await?, 1);
    assert_eq!(scalar(&db, proof).await?, 1);
    assert_eq!(
        category_count(&db, tenant, category_id, "reply_count").await?,
        1
    );
    assert_eq!(user_stat(&db, tenant, replier_id, "reply_count").await?, 1);
    moderation
        .hide_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin,
        )
        .await?;
    assert_eq!(replied_events(&db).await?, 1);
    Ok(())
}

#[tokio::test]
async fn reapproved_reply_does_not_emit_another_first_publication() -> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let admin = security(UserRole::Admin, Uuid::new_v4());
    let replier = security(UserRole::Customer, Uuid::new_v4());
    let category_id = category(&db, tenant, admin.clone(), true).await?;
    let topic_id = topic(&db, &events, tenant, admin.clone(), category_id, false).await?;
    let reply = ReplyService::new(db.clone(), events.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            replier,
            topic_id,
            CreateReplyInput {
                locale: "en".to_owned(),
                content: rustok_api::RichTextDocument::single_paragraph("Moderated answer"),
                parent_reply_id: None,
            },
        )
        .await?;
    assert_eq!(reply.status, "pending");

    let moderation = ModerationService::new(db.clone(), events);
    assert_eq!(replied_events(&db).await?, 0);
    moderation
        .reject_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    assert_eq!(replied_events(&db).await?, 1);
    moderation
        .reject_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    assert_eq!(replied_events(&db).await?, 1);
    moderation
        .hide_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin,
        )
        .await?;
    assert_eq!(replied_events(&db).await?, 1);
    assert_eq!(
        category_count(&db, tenant, category_id, "reply_count").await?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn hidden_before_first_approval_notifies_once() -> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let admin = security(UserRole::Admin, Uuid::new_v4());
    let replier = security(UserRole::Customer, Uuid::new_v4());
    let category_id = category(&db, tenant, admin.clone(), true).await?;
    let topic_id = topic(&db, &events, tenant, admin.clone(), category_id, false).await?;
    let reply = ReplyService::new(db.clone(), events.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            replier,
            topic_id,
            CreateReplyInput {
                locale: "en".to_owned(),
                content: rustok_api::RichTextDocument::single_paragraph("Held then hidden"),
                parent_reply_id: None,
            },
        )
        .await?;
    assert_eq!(reply.status, "pending");

    let moderation = ModerationService::new(db.clone(), events);
    moderation
        .hide_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    assert_eq!(replied_events(&db).await?, 0);
    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    assert_eq!(replied_events(&db).await?, 1);
    moderation
        .hide_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin,
        )
        .await?;
    assert_eq!(replied_events(&db).await?, 1);
    Ok(())
}

#[tokio::test]
async fn moderated_reply_edit_records_pending_before_localized_body_change() -> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant).expect("fixture storage");
    let admin = security(UserRole::Admin, Uuid::new_v4());
    let author_id = Uuid::new_v4();
    let author = security(UserRole::Customer, author_id);
    let category_id = category(&db, tenant, admin.clone(), true).await?;
    let topic_id = topic(&db, &events, tenant, admin.clone(), category_id, false).await?;
    let replies = ReplyService::new(db.clone(), events.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let reply = replies
        .create(
            storage,
            author.clone(),
            topic_id,
            CreateReplyInput {
                locale: "en".to_owned(),
                content: rustok_api::RichTextDocument::single_paragraph("Reviewed body"),
                parent_reply_id: None,
            },
        )
        .await?;
    let moderation = ModerationService::new(db.clone(), events);
    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;

    // Capture the status observed by the same SQL statement that changes the
    // body, not merely the final status after the transaction commits.
    db.execute_unprepared(
        "CREATE TRIGGER test_reply_edit_requires_pending
         BEFORE UPDATE OF body ON forum_reply_bodies
         FOR EACH ROW
         WHEN OLD.body IS NOT NEW.body AND NOT EXISTS (
             SELECT 1 FROM forum_replies r
             WHERE r.tenant_id = NEW.tenant_id AND r.id = NEW.reply_id
               AND r.status = 'pending'
         )
         BEGIN SELECT RAISE(ABORT, 'edited body was not pending'); END",
    )
    .await?;
    let edited = replies
        .update(
            storage,
            reply.id,
            author,
            UpdateReplyInput {
                locale: "en".to_owned(),
                content: Some(rustok_api::RichTextDocument::single_paragraph(
                    "Unreviewed edit",
                )),
            },
        )
        .await?;
    assert_eq!(edited.status, "pending");
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "SELECT
                 MAX(CASE WHEN event_type = 'forum.reply.status_changed'
                     AND json_extract(payload, '$.new_status') = 'pending'
                     THEN sequence_no END) AS pending_sequence,
                 MAX(CASE WHEN event_type = 'forum.reply.updated'
                     AND json_extract(payload, '$.change_scope') = 'body'
                     THEN sequence_no END) AS body_sequence
             FROM forum_domain_events
             WHERE tenant_id = ? AND aggregate_type = 'reply' AND aggregate_id = ?",
            [tenant.into(), reply.id.into()],
        ))
        .await?
        .ok_or("reply journal is unavailable")?;
    let pending_sequence: i64 = row.try_get("", "pending_sequence")?;
    let body_sequence: i64 = row.try_get("", "body_sequence")?;
    assert!(pending_sequence < body_sequence);

    let latest_snapshot = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "SELECT snapshot_id, content_event_sequence_no
             FROM forum_quote_content_snapshots
             WHERE tenant_id = ? AND target_kind = 'reply'
               AND target_id = ? AND locale = 'en'
             ORDER BY snapshot_id DESC LIMIT 1",
            [tenant.into(), reply.id.into()],
        ))
        .await?
        .ok_or("edited reply snapshot is unavailable")?;
    let snapshot_id: i64 = latest_snapshot.try_get("", "snapshot_id")?;
    let capture_sequence: i64 = latest_snapshot.try_get("", "content_event_sequence_no")?;
    assert_eq!(capture_sequence, body_sequence);

    // Neither the pending capture itself nor an approval of the old body
    // may serve as evidence of publication of the edited body.
    for (kind, evidence) in [
        ("content_capture", capture_sequence),
        ("status_transition", pending_sequence),
    ] {
        let forged = db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO forum_quote_content_publications
                (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
             VALUES (?, ?, ?, ?, 'approved')",
                [
                    tenant.into(),
                    snapshot_id.into(),
                    kind.into(),
                    evidence.into(),
                ],
            ))
            .await;
        assert!(forged.is_err(), "pending snapshot accepted {kind} evidence");
    }
    let old_approval = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "SELECT MAX(sequence_no) AS value FROM forum_domain_events
         WHERE tenant_id = ? AND aggregate_type = 'reply' AND aggregate_id = ?
           AND event_type = 'forum.reply.status_changed'
           AND json_extract(payload, '$.new_status') = 'approved'",
            [tenant.into(), reply.id.into()],
        ))
        .await?
        .ok_or("old approval is unavailable")?;
    let old_approval: i64 = old_approval.try_get("", "value")?;
    assert!(old_approval < capture_sequence);
    assert!(
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO forum_quote_content_publications
            (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
         VALUES (?, ?, 'status_transition', ?, 'approved')",
            [tenant.into(), snapshot_id.into(), old_approval.into()],
        ))
        .await
        .is_err()
    );
    let pending_admission = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "SELECT snapshot_id FROM forum_quote_content_publications
         WHERE tenant_id = ? AND snapshot_id = ?",
            [tenant.into(), snapshot_id.into()],
        ))
        .await?;
    assert!(pending_admission.is_none());

    // Even an unused later status event cannot admit a still-pending owner.
    // Roll back the injected journal row before exercising genuine approval.
    let txn = db.begin().await?;
    txn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO forum_domain_events
            (event_id, tenant_id, aggregate_type, aggregate_id, event_type, payload)
         VALUES (randomblob(16), ?, 'reply', ?, 'forum.reply.status_changed',
                 json_object('old_status', 'pending', 'new_status', 'approved'))",
        [tenant.into(), reply.id.into()],
    ))
    .await?;
    let error = txn
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO forum_quote_content_publications
            (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
         SELECT ?, ?, 'status_transition', MAX(sequence_no), 'approved'
         FROM forum_domain_events",
            [tenant.into(), snapshot_id.into()],
        ))
        .await
        .expect_err("an event cannot admit a still-pending owner");
    assert!(
        error
            .to_string()
            .contains("forum quote content publication evidence mismatch"),
        "{error}"
    );
    txn.rollback().await?;

    assert_eq!(
        category_count(&db, tenant, category_id, "reply_count").await?,
        0
    );
    assert_eq!(user_stat(&db, tenant, author_id, "reply_count").await?, 0);
    assert_eq!(replied_events(&db).await?, 1);

    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin,
        )
        .await?;
    let admission = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "SELECT evidence_kind, evidence_event_sequence_no
         FROM forum_quote_content_publications
         WHERE tenant_id = ? AND snapshot_id = ?",
            [tenant.into(), snapshot_id.into()],
        ))
        .await?
        .ok_or("approved snapshot has no publication evidence")?;
    assert_eq!(
        admission.try_get::<String>("", "evidence_kind")?,
        "status_transition"
    );
    assert!(admission.try_get::<i64>("", "evidence_event_sequence_no")? > capture_sequence);
    assert_eq!(
        category_count(&db, tenant, category_id, "reply_count").await?,
        1
    );
    assert_eq!(replied_events(&db).await?, 1);
    Ok(())
}

#[tokio::test]
async fn historical_quote_read_pins_published_body_and_rechecks_current_access() -> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant).expect("fixture storage");
    let admin_user = Uuid::new_v4();
    let admin = security(UserRole::Admin, admin_user);
    let author = security(UserRole::Customer, Uuid::new_v4());
    let category_id = category(&db, tenant, admin.clone(), true).await?;
    let topic_id = topic(&db, &events, tenant, admin.clone(), category_id, false).await?;
    let replies = ReplyService::new(db.clone(), events.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let reply = replies
        .create(
            storage,
            author.clone(),
            topic_id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Pinned original"),
                parent_reply_id: None,
            },
        )
        .await?;
    let target = ForumContentTarget::reply(reply.id);
    let revision = RevisionService::new(db.clone());
    let original = revision
        .current_quote_revision(tenant, target, "en")
        .await?
        .ok_or("missing first quote revision")?;
    let reader = ForumQuoteContentReadService::new(db.clone(), None)
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    assert!(
        reader
            .resolve_public_storefront_visible(tenant, target, original, "en", None)
            .await?
            .is_none()
    );
    let moderation = ModerationService::new(db.clone(), events.clone());
    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    let first = reader
        .resolve_public_storefront_visible(tenant, target, original, "en", None)
        .await?
        .ok_or("published quote is unavailable")?;
    assert_eq!(first.locale, "en");
    assert_eq!(first.content_plain_text, "Pinned original");
    replies
        .update(
            storage,
            reply.id,
            author,
            UpdateReplyInput {
                locale: "en".into(),
                content: Some(rustok_api::RichTextDocument::single_paragraph(
                    "New version",
                )),
            },
        )
        .await?;
    let edited = revision
        .current_quote_revision(tenant, target, "en")
        .await?
        .ok_or("missing edited quote revision")?;
    assert_ne!(original, edited);
    assert!(
        reader
            .resolve_public_storefront_visible(tenant, target, edited, "en", None)
            .await?
            .is_none()
    );
    moderation
        .approve_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    assert_eq!(
        reader
            .resolve_public_storefront_visible(tenant, target, original, "en", None)
            .await?
            .ok_or("historical quote is unavailable")?
            .content,
        first.content
    );
    assert_eq!(
        reader
            .resolve_public_storefront_visible(tenant, target, edited, "en", None)
            .await?
            .ok_or("edited quote is unavailable")?
            .content_plain_text,
        "New version"
    );
    assert!(
        reader
            .resolve_public_storefront_visible(tenant, target, original, "ru", None)
            .await?
            .is_none()
    );
    assert!(
        reader
            .resolve_public_storefront_visible(Uuid::new_v4(), target, original, "en", None)
            .await?
            .is_none()
    );

    // Both authenticated paths must reject a foreign tenant in the facts context.
    let auth = AuthContext {
        user_id: admin_user,
        session_id: Uuid::new_v4(),
        tenant_id: tenant,
        permissions: vec![
            Permission::FORUM_TOPICS_READ,
            Permission::FORUM_REPLIES_READ,
        ],
        client_id: None,
        scopes: Vec::new(),
        grant_type: "direct".into(),
    };
    let mut context = topic_read_audience_port_context(
        ForumTopicReadTransport::NativeServer,
        ForumTopicReadOperation::QuoteTarget,
        tenant,
        &auth,
        None,
        "en",
    )?;
    context.tenant_id = Uuid::new_v4().to_string();
    let actor = SecurityContext::from_permission_snapshot(Some(admin_user), &auth.permissions);
    assert!(
        reader
            .resolve_authenticated_storefront_visible(
                tenant,
                actor.clone(),
                context.clone(),
                target,
                original,
                "en",
            )
            .await?
            .is_none()
    );
    assert!(
        reader
            .resolve_authenticated_owner_visible(tenant, actor, context, target, original, "en",)
            .await?
            .is_none()
    );

    // Current route-channel policy is independent of historical publication.
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO forum_topic_channel_access (tenant_id, topic_id, channel_slug) VALUES (?, ?, 'support')",
        [tenant.into(), topic_id.into()],
    )).await?;
    assert!(
        reader
            .resolve_public_storefront_visible(tenant, target, original, "en", None)
            .await?
            .is_none()
    );
    assert!(
        reader
            .resolve_public_storefront_visible(tenant, target, original, "en", Some("other"))
            .await?
            .is_none()
    );
    assert!(
        reader
            .resolve_public_storefront_visible(tenant, target, original, "en", Some("support"))
            .await?
            .is_some()
    );
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "DELETE FROM forum_topic_channel_access WHERE tenant_id = ? AND topic_id = ?",
        [tenant.into(), topic_id.into()],
    ))
    .await?;

    // A reply grant cannot substitute for the parent topic grant (and vice versa).
    for permissions in [
        vec![Permission::FORUM_REPLIES_READ],
        vec![Permission::FORUM_TOPICS_READ],
        vec![
            Permission::FORUM_TOPICS_READ,
            Permission::FORUM_REPLIES_READ,
        ],
    ] {
        let auth = AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id: tenant,
            permissions,
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".into(),
        };
        let admitted = auth.permissions.len() == 2;
        let context = topic_read_audience_port_context(
            ForumTopicReadTransport::NativeServer,
            ForumTopicReadOperation::QuoteTarget,
            tenant,
            &auth,
            None,
            "en",
        )?;
        let security =
            SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
        assert_eq!(
            reader
                .resolve_authenticated_storefront_visible(
                    tenant,
                    security.clone(),
                    context.clone(),
                    target,
                    original,
                    "en",
                )
                .await?
                .is_some(),
            admitted
        );
        assert_eq!(
            reader
                .resolve_authenticated_owner_visible(
                    tenant, security, context, target, original, "en",
                )
                .await?
                .is_some(),
            admitted
        );
    }
    moderation
        .hide_reply(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            reply.id,
            topic_id,
            admin.clone(),
        )
        .await?;
    assert!(
        reader
            .resolve_public_storefront_visible(tenant, target, original, "en", None)
            .await?
            .is_none()
    );

    // The owner audience policy admits an archived topic only to its author/moderators.
    let archived_topic_target = ForumContentTarget::topic(topic_id);
    let archived_topic_revision = revision
        .current_quote_revision(tenant, archived_topic_target, "en")
        .await?
        .ok_or("missing topic quote revision")?;
    moderation
        .archive_topic(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            topic_id,
            admin.clone(),
        )
        .await?;
    let owner_auth = AuthContext {
        user_id: admin_user,
        session_id: Uuid::new_v4(),
        tenant_id: tenant,
        permissions: vec![
            Permission::FORUM_TOPICS_READ,
            Permission::FORUM_TOPICS_MODERATE,
        ],
        client_id: None,
        scopes: Vec::new(),
        grant_type: "direct".into(),
    };
    let owner_context = topic_read_audience_port_context(
        ForumTopicReadTransport::NativeServer,
        ForumTopicReadOperation::QuoteTarget,
        tenant,
        &owner_auth,
        None,
        "en",
    )?;
    let owner = reader
        .resolve_authenticated_owner_visible(
            tenant,
            SecurityContext::from_permission_snapshot(Some(admin_user), &owner_auth.permissions),
            owner_context.clone(),
            archived_topic_target,
            archived_topic_revision,
            "en",
        )
        .await?;
    assert!(
        owner.is_some(),
        "authorized moderator can read a quote from an archived topic"
    );

    let other_auth = AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id: tenant,
        permissions: vec![Permission::FORUM_TOPICS_READ],
        client_id: None,
        scopes: Vec::new(),
        grant_type: "direct".into(),
    };
    let other_context = topic_read_audience_port_context(
        ForumTopicReadTransport::NativeServer,
        ForumTopicReadOperation::QuoteTarget,
        tenant,
        &other_auth,
        None,
        "en",
    )?;
    let denied = reader
        .resolve_authenticated_owner_visible(
            tenant,
            SecurityContext::from_permission_snapshot(
                Some(other_auth.user_id),
                &other_auth.permissions,
            ),
            other_context,
            archived_topic_target,
            archived_topic_revision,
            "en",
        )
        .await?;
    assert!(
        denied.is_none(),
        "ordinary reader cannot see an archived topic"
    );

    let topics = TopicService::new(db.clone(), events);
    topics.delete(storage, topic_id, admin.clone()).await?;
    let owner_security =
        SecurityContext::from_permission_snapshot(Some(admin_user), &owner_auth.permissions);
    assert!(
        reader
            .resolve_authenticated_owner_visible(
                tenant,
                owner_security.clone(),
                owner_context.clone(),
                archived_topic_target,
                archived_topic_revision,
                "en",
            )
            .await?
            .is_none(),
        "even a moderator cannot resolve a deleted topic quote"
    );
    topics.restore(storage, topic_id, admin).await?;
    assert!(
        reader
            .resolve_authenticated_owner_visible(
                tenant,
                owner_security,
                owner_context,
                archived_topic_target,
                archived_topic_revision,
                "en",
            )
            .await?
            .is_some(),
        "restoration retains the same published quote snapshot"
    );
    Ok(())
}

#[tokio::test]
async fn quote_history_rejects_sqlite_replace_without_recursive_triggers() -> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let admin = security(UserRole::Admin, Uuid::new_v4());
    let category_id = category(&db, tenant, admin.clone(), false).await?;
    let topic_id = topic(&db, &events, tenant, admin, category_id, false).await?;
    let target = ForumContentTarget::topic(topic_id);
    let revision = RevisionService::new(db.clone())
        .current_quote_revision(tenant, target, "en")
        .await?
        .ok_or("missing quote revision")?;
    let reader = ForumQuoteContentReadService::new(db.clone(), None)
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let before = reader
        .resolve_public_storefront_visible(tenant, target, revision, "en", None)
        .await?
        .ok_or("missing published quote")?;

    let txn = db.begin().await?;
    txn.execute_unprepared("PRAGMA recursive_triggers = OFF")
        .await?;
    for (table, guard) in [
        (
            "forum_quote_content_snapshots",
            "forum quote content history is immutable",
        ),
        (
            "forum_quote_revision_content",
            "forum quote content history is immutable",
        ),
        (
            "forum_quote_content_publications",
            "forum quote content history is immutable",
        ),
        ("forum_domain_events", "forum domain events are append-only"),
    ] {
        let error = txn
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                format!(
                    "INSERT OR REPLACE INTO {table}
                     SELECT * FROM {table} WHERE tenant_id = ?"
                ),
                [tenant.into()],
            ))
            .await
            .expect_err("replacement of immutable history must fail");
        assert!(error.to_string().contains(guard), "{table}: {error}");
    }
    txn.rollback().await?;

    let after = reader
        .resolve_public_storefront_visible(tenant, target, revision, "en", None)
        .await?
        .ok_or("published quote was lost")?;
    assert_eq!(before.snapshot_id, after.snapshot_id);
    assert_eq!(before.content, after.content);
    Ok(())
}

#[tokio::test]
async fn quote_history_rejects_localized_identity_changes_sqlite() -> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let admin = security(UserRole::Admin, Uuid::new_v4());
    let category_id = category(&db, tenant, admin.clone(), false).await?;
    let topic_id = topic(&db, &events, tenant, admin.clone(), category_id, false).await?;
    let reply = ReplyService::new(db.clone(), events)
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            admin,
            topic_id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Pinned reply"),
                parent_reply_id: None,
            },
        )
        .await?;
    let revisions = RevisionService::new(db.clone());
    for (table, owner_column, target_id, target) in [
        (
            "forum_topic_translations",
            "topic_id",
            topic_id,
            ForumContentTarget::topic(topic_id),
        ),
        (
            "forum_reply_bodies",
            "reply_id",
            reply.id,
            ForumContentTarget::reply(reply.id),
        ),
    ] {
        let before = revisions
            .current_quote_revision(tenant, target, "en")
            .await?
            .ok_or("missing initial quote revision")?;
        let error = db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            format!("UPDATE {table} SET locale = 'fr' WHERE tenant_id = ? AND {owner_column} = ? AND locale = 'en'"),
            [tenant.into(), target_id.into()],
        )).await.expect_err("an existing localized identity must not be rekeyed");
        assert!(
            error
                .to_string()
                .contains("forum localized content identity is immutable"),
            "{error}"
        );

        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            format!("UPDATE {table} SET locale = locale WHERE tenant_id = ? AND {owner_column} = ? AND locale = 'en'"),
            [tenant.into(), target_id.into()],
        )).await?;
        assert_eq!(
            revisions
                .current_quote_revision(tenant, target, "en")
                .await?,
            Some(before)
        );
        assert!(
            revisions
                .current_quote_revision(tenant, target, "fr")
                .await?
                .is_none()
        );
    }
    Ok(())
}

#[tokio::test]
async fn quote_snapshot_capture_rejects_mismatched_live_content_sqlite() -> TestResult<()> {
    let (db, events) = setup().await?;
    let tenant = Uuid::new_v4();
    let admin = security(UserRole::Admin, Uuid::new_v4());
    let category_id = category(&db, tenant, admin.clone(), false).await?;
    let topic_id = topic(&db, &events, tenant, admin.clone(), category_id, false).await?;
    let reply = ReplyService::new(db.clone(), events)
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            admin,
            topic_id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Actual reply"),
                parent_reply_id: None,
            },
        )
        .await?;

    for (kind, target, status, scope) in [
        ("topic", topic_id, "open", "translation"),
        ("reply", reply.id, "approved", "body"),
    ] {
        let txn = db.begin().await?;
        // Simulate an otherwise correctly identified, unused capture event.
        // Neither a different body nor a different capture status is evidence.
        for (capture_status, body_suffix, capture_scope) in [
            (status, "different body", scope),
            ("pending", "", scope),
            (status, "", "wrong scope"),
        ] {
            txn.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO forum_domain_events
                    (event_id, tenant_id, aggregate_type, aggregate_id, event_type, payload)
                 VALUES (randomblob(16), ?, ?, ?, ?, json_object(
                     'locale', 'en', 'quote_content_snapshot', 1,
                     'capture_status', ?, 'change_scope', ?))",
                [
                    tenant.into(),
                    kind.into(),
                    target.into(),
                    format!("forum.{kind}.updated").into(),
                    capture_status.into(),
                    capture_scope.into(),
                ],
            ))
            .await?;
            let result = txn.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO forum_quote_content_snapshots
                    (tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no)
                 SELECT tenant_id, target_kind, target_id, locale, title, body || ?,
                        (SELECT MAX(sequence_no) FROM forum_domain_events)
                 FROM forum_quote_content_snapshots
                 WHERE tenant_id = ? AND target_kind = ? AND target_id = ? AND locale = 'en'
                 ORDER BY snapshot_id DESC LIMIT 1",
                [body_suffix.into(), tenant.into(), kind.into(), target.into()],
            )).await.expect_err("capture event does not describe the exact live content");
            assert!(
                result
                    .to_string()
                    .contains("forum quote content snapshot event mismatch"),
                "{result}"
            );
        }
        txn.rollback().await?;
    }
    Ok(())
}
