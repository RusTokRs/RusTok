#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;

mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use rustok_core::{SecurityContext, UserRole};
use rustok_forum::{
    CreateReplyCommandInput, CreateTopicCommandInput, CreateTopicInput, ForumQuoteCommandService,
    ForumQuoteReferenceInput, ForumQuoteTargetKindInput, ReplyService, SetForumQuotesInput,
    TopicService, UpdateReplyInput, UpdateTopicCommandInput,
};
use rustok_outbox::{OutboxTransport, SysEvents, TransactionalEventBus, entity as outbox_entity};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait, QueryFilter,
    Statement, TransactionTrait,
};
use tokio::time::sleep;
use uuid::Uuid;

use support::postgres::{PostgresForumTestDb, execute};
use support::{TestResult, test_error};

const LOCALE: &str = "en";
const ORIGINAL_REPLY_BODY: &str = "Original quoted reply";

struct QuoteFixture {
    tenant_id: Uuid,
    reply_id: Uuid,
    author_id: Uuid,
    topic_id: Uuid,
    quoted_topic_revision_id: i64,
}

#[tokio::test]
async fn d1_replacement_wins_before_stale_d2_preserve_on_postgres() -> TestResult<()> {
    let Some(context) = PostgresForumTestDb::setup("mention_quote_cas").await? else {
        return Ok(());
    };

    let outcome = async {
        let fixture = create_quote_fixture(&context).await?;
        let revision_count_before = relation_revision_count(
            &context.db,
            fixture.tenant_id,
            "reply",
            fixture.reply_id,
        )
        .await?;

        let persisted_body_before = scalar_string(
            &context.db,
            format!(
                "SELECT body AS value FROM forum_reply_bodies \
                 WHERE tenant_id = '{}' AND reply_id = '{}' AND locale = '{}'",
                fixture.tenant_id, fixture.reply_id, LOCALE
            ),
        )
        .await?;

        let blocker_db = context.peer().await?;
        let blocker = blocker_db.begin().await?;
        blocker
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                format!(
                    "SELECT id FROM forum_replies \
                     WHERE tenant_id = '{}' AND id = '{}' FOR UPDATE",
                    fixture.tenant_id, fixture.reply_id
                ),
            ))
            .await?
            .ok_or_else(|| test_error("reply lock source was not found"))?;

        let d1_name = unique_application_name("forum_d1_clear");
        let d1_db = context.peer().await?;
        set_application_name(&d1_db, &d1_name).await?;
        let d1_security = admin_security(fixture.author_id);
        let tenant_id = fixture.tenant_id;
        let reply_id = fixture.reply_id;
        let d1 = tokio::spawn(async move {
            ForumQuoteCommandService::new(d1_db.clone())
                .with_event_bus(event_bus(d1_db))
                .with_settings_providers(posting_cooldown::zero_cooldown_providers())
                .set_reply_quotes(
                    tenant_id,
                    reply_id,
                    d1_security,
                    SetForumQuotesInput {
                        locale: LOCALE.to_string(),
                        quotes: Vec::new(),
                    },
                )
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        });
        wait_until_lock_wait(&context.db, &d1_name).await?;

        let d2_name = unique_application_name("forum_d2_preserve");
        let d2_db = context.peer().await?;
        set_application_name(&d2_db, &d2_name).await?;
        let d2_security = admin_security(fixture.author_id);
        let tenant_id = fixture.tenant_id;
        let reply_id = fixture.reply_id;
        let d2 = tokio::spawn(async move {
            let service = ReplyService::new(d2_db.clone(), event_bus(d2_db))
                .with_settings_providers(posting_cooldown::zero_cooldown_providers());
            match service
                .update(
                    rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                    reply_id,
                    d2_security,
                    UpdateReplyInput {
                        locale: LOCALE.to_string(),
                        content: Some(rustok_api::RichTextDocument::single_paragraph(
                            "Stale D2 body must roll back",
                        )),
                    },
                )
                .await
            {
                Ok(_) => Err("stale D2 preserve unexpectedly committed".to_string()),
                Err(error) => Ok((error.stable_code().to_string(), error.is_retryable())),
            }
        });
        wait_until_lock_wait(&context.db, &d2_name).await?;

        // Another standalone replacement prepared from the same source revision
        // must not resurrect the quote after D1 removes it.
        let d3_name = unique_application_name("forum_d1_stale_replace");
        let d3_db = context.peer().await?;
        set_application_name(&d3_db, &d3_name).await?;
        let d3_security = admin_security(fixture.author_id);
        let tenant_id = fixture.tenant_id;
        let reply_id = fixture.reply_id;
        let topic_id = fixture.topic_id;
        let quoted_topic_revision_id = fixture.quoted_topic_revision_id;
        let d3 = tokio::spawn(async move {
            let service = ForumQuoteCommandService::new(d3_db.clone())
                .with_event_bus(event_bus(d3_db))
                .with_settings_providers(posting_cooldown::zero_cooldown_providers());
            match service
                .set_reply_quotes(
                    tenant_id,
                    reply_id,
                    d3_security,
                    SetForumQuotesInput {
                        locale: LOCALE.to_string(),
                        quotes: vec![ForumQuoteReferenceInput {
                            target_kind: ForumQuoteTargetKindInput::Topic,
                            target_id: topic_id,
                            revision_id: quoted_topic_revision_id,
                        }],
                    },
                )
                .await
            {
                Ok(_) => Err("stale D1 replacement unexpectedly committed".to_string()),
                Err(error) => Ok((error.stable_code().to_string(), error.is_retryable())),
            }
        });
        wait_until_lock_wait(&context.db, &d3_name).await?;

        blocker.commit().await?;

        d1.await
            .map_err(|error| test_error(format!("D1 task failed to join: {error}")))?
            .map_err(test_error)?;
        let (code, retryable) = d2
            .await
            .map_err(|error| test_error(format!("D2 task failed to join: {error}")))?
            .map_err(test_error)?;
        if code != "FORUM_RELATION_REVISION_CONFLICT" || !retryable {
            return Err(test_error(format!(
                "unexpected D2 conflict: code={code}, retryable={retryable}"
            )));
        }

        let (code, retryable) = d3
            .await
            .map_err(|error| test_error(format!("stale D1 task failed to join: {error}")))?
            .map_err(test_error)?;
        if code != "FORUM_RELATION_REVISION_CONFLICT" || !retryable {
            return Err(test_error(format!(
                "unexpected stale D1 conflict: code={code}, retryable={retryable}"
            )));
        }

        let persisted_body = scalar_string(
            &context.db,
            format!(
                "SELECT body AS value FROM forum_reply_bodies \
                 WHERE tenant_id = '{}' AND reply_id = '{}' AND locale = '{}'",
                fixture.tenant_id, fixture.reply_id, LOCALE
            ),
        )
        .await?;
        if persisted_body != persisted_body_before {
            return Err(test_error(format!(
                "stale D2 body escaped rollback: {persisted_body}"
            )));
        }

        let revision_count_after = relation_revision_count(
            &context.db,
            fixture.tenant_id,
            "reply",
            fixture.reply_id,
        )
        .await?;
        if revision_count_after != revision_count_before + 1 {
            return Err(test_error(format!(
                "expected only D1 to append one revision: before={revision_count_before}, after={revision_count_after}"
            )));
        }
        if latest_quote_count(
            &context.db,
            fixture.tenant_id,
            "reply",
            fixture.reply_id,
        )
        .await?
            != 0
        {
            return Err(test_error(
                "D1 explicit clear was replaced by the stale preserved quote set",
            ));
        }

        Ok(())
    }
    .await;

    context.cleanup().await?;
    outcome
}

#[tokio::test]
async fn soft_deleted_reply_rejects_d1_and_d2_without_mutating_relation_history() -> TestResult<()>
{
    let Some(context) = PostgresForumTestDb::setup("mention_quote_soft_delete").await? else {
        return Ok(());
    };

    let outcome = async {
        let fixture = create_quote_fixture(&context).await?;
        let security = admin_security(fixture.author_id);
        let reply_service = ReplyService::new(context.db.clone(), event_bus(context.db.clone()))
            .with_settings_providers(posting_cooldown::zero_cooldown_providers());
        reply_service
            .delete(
                rustok_api::StorageScope::try_from(fixture.tenant_id).expect("fixture storage"),
                fixture.reply_id,
                security.clone(),
            )
            .await?;

        let revision_count_before = relation_revision_count(
            &context.db,
            fixture.tenant_id,
            "reply",
            fixture.reply_id,
        )
        .await?;
        let quote_count_before = latest_quote_count(
            &context.db,
            fixture.tenant_id,
            "reply",
            fixture.reply_id,
        )
        .await?;

        let d1_error = ForumQuoteCommandService::new(context.db.clone())
            .set_reply_quotes(
                fixture.tenant_id,
                fixture.reply_id,
                security.clone(),
                SetForumQuotesInput {
                    locale: LOCALE.to_string(),
                    quotes: Vec::new(),
                },
            )
            .await
            .expect_err("D1 must reject a soft-deleted reply");
        if d1_error.stable_code() != "FORUM_REPLY_DELETED" {
            return Err(test_error(format!(
                "unexpected D1 soft-delete error: {}",
                d1_error.stable_code()
            )));
        }

        let d2_error = reply_service
            .update(
                rustok_api::StorageScope::try_from(fixture.tenant_id).expect("fixture storage"),
                fixture.reply_id,
                security,
                UpdateReplyInput {
                    locale: LOCALE.to_string(),
                    content: Some(rustok_api::RichTextDocument::single_paragraph(
                        "Deleted reply edit",
                    )),
                },
            )
            .await
            .expect_err("D2 must reject a soft-deleted reply");
        if d2_error.stable_code() != "FORUM_REPLY_DELETED" {
            return Err(test_error(format!(
                "unexpected D2 soft-delete error: {}",
                d2_error.stable_code()
            )));
        }

        let revision_count_after = relation_revision_count(
            &context.db,
            fixture.tenant_id,
            "reply",
            fixture.reply_id,
        )
        .await?;
        let quote_count_after = latest_quote_count(
            &context.db,
            fixture.tenant_id,
            "reply",
            fixture.reply_id,
        )
        .await?;
        if revision_count_after != revision_count_before || quote_count_after != quote_count_before {
            return Err(test_error(format!(
                "soft-delete rejection mutated relation history: revisions {revision_count_before}->{revision_count_after}, quotes {quote_count_before}->{quote_count_after}"
            )));
        }
        if quote_count_after != 1 {
            return Err(test_error(
                "soft deletion must preserve the immutable quoted revision history",
            ));
        }

        Ok(())
    }
    .await;

    context.cleanup().await?;
    outcome
}

#[tokio::test]
async fn mention_owner_event_commits_with_notifications_not_composed() -> TestResult<()> {
    let Some(context) = PostgresForumTestDb::setup("mention_notifications_off").await? else {
        return Ok(());
    };

    let outcome = async {
        let tenant_id = Uuid::new_v4();
        let category_id = Uuid::new_v4();
        let author_id = Uuid::new_v4();
        seed_category(&context.db, tenant_id, category_id).await?;
        let security = admin_security(author_id);

        let topic = TopicService::new(context.db.clone(), event_bus(context.db.clone()))
            .with_settings_providers(posting_cooldown::zero_cooldown_providers())
            .create(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                security.clone(),
                CreateTopicInput {
                    locale: LOCALE.to_string(),
                    category_id,
                    title: "Notifications-off mention proof".to_string(),
                    slug: Some("notifications-off-mention-proof".to_string()),
                    body: rustok_api::RichTextDocument::single_paragraph("Owner topic"),
                    metadata: serde_json::json!({}),
                    tags: Vec::new(),
                    channel_slugs: None,
                },
            )
            .await?;
        let reply = ReplyService::new(context.db.clone(), event_bus(context.db.clone()))
            .with_settings_providers(posting_cooldown::zero_cooldown_providers())
            .create_command(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                security,
                topic.id,
                CreateReplyCommandInput {
                    locale: LOCALE.to_string(),
                    content: rustok_api::RichTextDocument::single_paragraph(
                        "@moderators please review",
                    ),
                    parent_reply_id: None,
                    quotes: Vec::new(),
                },
            )
            .await?;

        let journal_row = context
            .db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                format!(
                    "SELECT event_id FROM forum_domain_events \
                     WHERE tenant_id = '{tenant_id}' \
                       AND aggregate_type = 'reply' \
                       AND aggregate_id = '{}' \
                       AND event_type = 'forum.mention.audience_added' \
                     ORDER BY sequence_no DESC LIMIT 1",
                    reply.id
                ),
            ))
            .await?
            .ok_or_else(|| {
                test_error("Forum mention event was not written to the owner journal")
            })?;
        let event_id: Uuid = journal_row.try_get("", "event_id")?;
        let outbox_event = SysEvents::find_by_id(event_id)
            .filter(outbox_entity::Column::EventType.eq("forum.mention.audience_added"))
            .one(&context.db)
            .await?
            .ok_or_else(|| test_error("Forum mention event was not written to the outbox"))?;
        if outbox_event.schema_version != 1 {
            return Err(test_error(format!(
                "unexpected mention event schema version: {}",
                outbox_event.schema_version
            )));
        }

        let audience_count = scalar_i64(
            &context.db,
            format!(
                "SELECT COUNT(*)::bigint AS value FROM forum_audience_mentions \
                 WHERE tenant_id = '{tenant_id}' \
                   AND source_kind = 'reply' \
                   AND source_id = '{}' \
                   AND audience = 'moderators'",
                reply.id
            ),
        )
        .await?;
        if audience_count != 1 {
            return Err(test_error(format!(
                "expected one persisted moderators audience, got {audience_count}"
            )));
        }

        Ok(())
    }
    .await;

    context.cleanup().await?;
    outcome
}

async fn create_quote_fixture(context: &PostgresForumTestDb) -> TestResult<QuoteFixture> {
    let tenant_id = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let category_id = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    seed_category(&context.db, tenant_id, category_id).await?;
    let security = admin_security(author_id);

    let topic = TopicService::new(context.db.clone(), event_bus(context.db.clone()))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            storage,
            security.clone(),
            CreateTopicInput {
                locale: LOCALE.to_string(),
                category_id,
                title: "Quoted source".to_string(),
                slug: Some("quoted-source".to_string()),
                body: rustok_api::RichTextDocument::single_paragraph("Quoted source body"),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        )
        .await?;
    let quoted_topic_revision_id =
        latest_relation_revision_id(&context.db, tenant_id, "topic", topic.id).await?;

    let reply = ReplyService::new(context.db.clone(), event_bus(context.db.clone()))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create_command(
            storage,
            security,
            topic.id,
            CreateReplyCommandInput {
                locale: LOCALE.to_string(),
                content: rustok_api::RichTextDocument::single_paragraph(ORIGINAL_REPLY_BODY),
                parent_reply_id: None,
                quotes: vec![ForumQuoteReferenceInput {
                    target_kind: ForumQuoteTargetKindInput::Topic,
                    target_id: topic.id,
                    revision_id: quoted_topic_revision_id,
                }],
            },
        )
        .await?;

    if latest_quote_count(&context.db, tenant_id, "reply", reply.id).await? != 1 {
        return Err(test_error(
            "fixture reply did not persist its initial quote",
        ));
    }

    Ok(QuoteFixture {
        tenant_id,
        reply_id: reply.id,
        author_id,
        topic_id: topic.id,
        quoted_topic_revision_id,
    })
}

async fn seed_category(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    category_id: Uuid,
) -> TestResult<()> {
    execute(
        db,
        format!(
            "INSERT INTO forum_categories \
                 (id, tenant_id, moderated, topic_count, reply_count) \
             VALUES ('{category_id}', '{tenant_id}', FALSE, 0, 0)"
        ),
    )
    .await
}

fn admin_security(author_id: Uuid) -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(author_id))
}

fn event_bus(db: DatabaseConnection) -> TransactionalEventBus {
    TransactionalEventBus::new(Arc::new(OutboxTransport::new(db)))
}

fn unique_application_name(prefix: &str) -> String {
    format!("{prefix}_{}", Uuid::new_v4().simple())
}

async fn set_application_name(db: &DatabaseConnection, name: &str) -> TestResult<()> {
    execute(db, format!("SET application_name TO '{name}'")).await
}

async fn wait_until_lock_wait(db: &DatabaseConnection, application_name: &str) -> TestResult<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let row = db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                format!(
                    "SELECT EXISTS (\
                         SELECT 1 FROM pg_stat_activity \
                         WHERE application_name = '{application_name}' \
                           AND wait_event_type = 'Lock'\
                     ) AS blocked"
                ),
            ))
            .await?
            .ok_or_else(|| test_error("pg_stat_activity wait query returned no row"))?;
        let blocked: bool = row.try_get("", "blocked")?;
        if blocked {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(test_error(format!(
                "session {application_name} did not enter a PostgreSQL lock wait"
            )));
        }
        sleep(Duration::from_millis(20)).await;
    }
}

async fn latest_relation_revision_id(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    target_kind: &str,
    target_id: Uuid,
) -> TestResult<i64> {
    scalar_i64(
        db,
        format!(
            "SELECT revision_id::bigint AS value FROM forum_relation_revisions \
             WHERE tenant_id = '{tenant_id}' \
               AND target_kind = '{target_kind}' \
               AND target_id = '{target_id}' \
               AND locale = '{LOCALE}' \
             ORDER BY revision_id DESC LIMIT 1"
        ),
    )
    .await
}

async fn relation_revision_count(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    target_kind: &str,
    target_id: Uuid,
) -> TestResult<i64> {
    scalar_i64(
        db,
        format!(
            "SELECT COUNT(*)::bigint AS value FROM forum_relation_revisions \
             WHERE tenant_id = '{tenant_id}' \
               AND target_kind = '{target_kind}' \
               AND target_id = '{target_id}' \
               AND locale = '{LOCALE}'"
        ),
    )
    .await
}

async fn latest_quote_count(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    target_kind: &str,
    target_id: Uuid,
) -> TestResult<i64> {
    scalar_i64(
        db,
        format!(
            "SELECT COUNT(*)::bigint AS value FROM forum_quotes \
             WHERE tenant_id = '{tenant_id}' \
               AND source_kind = '{target_kind}' \
               AND source_id = '{target_id}' \
               AND source_locale = '{LOCALE}' \
               AND source_revision_id = (\
                   SELECT revision_id FROM forum_relation_revisions \
                   WHERE tenant_id = '{tenant_id}' \
                     AND target_kind = '{target_kind}' \
                     AND target_id = '{target_id}' \
                     AND locale = '{LOCALE}' \
                   ORDER BY revision_id DESC LIMIT 1\
               )"
        ),
    )
    .await
}

async fn scalar_i64(db: &DatabaseConnection, sql: impl Into<String>) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            sql.into(),
        ))
        .await?
        .ok_or_else(|| test_error("scalar query returned no row"))?;
    Ok(row.try_get("", "value")?)
}

async fn scalar_string(db: &DatabaseConnection, sql: impl Into<String>) -> TestResult<String> {
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            sql.into(),
        ))
        .await?
        .ok_or_else(|| test_error("string query returned no row"))?;
    Ok(row.try_get("", "value")?)
}

#[tokio::test]
async fn quote_capture_serializes_with_postgres_owner_status_lock() -> TestResult<()> {
    let Some(context) = PostgresForumTestDb::setup("quote_capture_status_lock").await? else {
        return Ok(());
    };

    let outcome = async {
        let fixture = create_quote_fixture(&context).await?;
        let tenant = fixture.tenant_id;
        let reply = fixture.reply_id;
        let row = context.db.query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("SELECT topic_id FROM forum_replies WHERE tenant_id = '{tenant}' AND id = '{reply}'"),
        )).await?.ok_or_else(|| test_error("reply fixture is missing"))?;
        let topic: Uuid = row.try_get("", "topic_id")?;
        for (kind, target, owner, localized, fk) in [
            ("topic", topic, "forum_topics", "forum_topic_translations", "topic_id"),
            ("reply", reply, "forum_replies", "forum_reply_bodies", "reply_id"),
        ] {
            let before = relation_revision_count(&context.db, tenant, kind, target).await?;
            let rekey = format!(
                "UPDATE {localized} SET locale = 'fr' WHERE tenant_id = '{tenant}' AND {fk} = '{target}' AND locale = '{LOCALE}'"
            );
            let error = context.db.execute_unprepared(&rekey).await
                .expect_err("an existing localized identity must not be rekeyed");
            assert!(error.to_string().contains("forum localized content identity is immutable"), "{error}");
            let no_op = format!(
                "UPDATE {localized} SET locale = locale WHERE tenant_id = '{tenant}' AND {fk} = '{target}' AND locale = '{LOCALE}'"
            );
            context.db.execute_unprepared(&no_op).await?;
            assert_eq!(relation_revision_count(&context.db, tenant, kind, target).await?, before);
            let blocker_db = context.peer().await?;
            let blocker = blocker_db.begin().await?;
            blocker.query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                format!("SELECT id FROM {owner} WHERE tenant_id = '{tenant}' AND id = '{target}' FOR NO KEY UPDATE"),
            )).await?.ok_or_else(|| test_error("content owner is missing"))?;
            let writer_db = context.peer().await?;
            let writer = writer_db.begin().await?;
            writer.execute_unprepared("SET LOCAL lock_timeout = '250ms'").await?;
            let update = format!(
                "UPDATE {localized} SET body = body || ' ' WHERE tenant_id = '{tenant}' AND {fk} = '{target}' AND locale = '{LOCALE}'"
            );
            let blocked = writer.execute_unprepared(&update).await;
            writer.rollback().await?;
            blocker.rollback().await?;
            let error = blocked.expect_err("capture bypassed the owner status lock");
            assert!(error.to_string().contains("lock timeout"), "{error}");
            assert_eq!(relation_revision_count(&context.db, tenant, kind, target).await?, before);

            context.db.execute_unprepared(&update).await?;
            assert_eq!(relation_revision_count(&context.db, tenant, kind, target).await?, before + 1);
        }
        assert_eq!(latest_quote_count(&context.db, tenant, "reply", reply).await?, 1);
        Ok(())
    }.await;
    context.cleanup().await?;
    outcome
}

#[tokio::test]
async fn quote_snapshot_capture_rejects_mismatched_live_content_postgres() -> TestResult<()> {
    let Some(context) = PostgresForumTestDb::setup("quote_capture_evidence").await? else {
        return Ok(());
    };
    let outcome = async {
        let fixture = create_quote_fixture(&context).await?;
        let tenant = fixture.tenant_id;
        let reply = fixture.reply_id;
        let row = context.db.query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!("SELECT topic_id FROM forum_replies WHERE tenant_id = '{tenant}' AND id = '{reply}'"),
        )).await?.ok_or_else(|| test_error("reply fixture is missing"))?;
        let topic: Uuid = row.try_get("", "topic_id")?;
        for (kind, target, status, scope) in [
            ("topic", topic, "open", "translation"),
            ("reply", reply, "approved", "body"),
        ] {
            for (capture_status, body_suffix, capture_scope) in [
                (status, "different body", scope),
                ("pending", "", scope),
                (status, "", "wrong scope"),
            ] {
                let txn = context.db.begin().await?;
                let row = txn.query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "INSERT INTO forum_domain_events
                        (tenant_id, aggregate_type, aggregate_id, event_type, payload)
                     VALUES ($1, $2, $3, $4, jsonb_build_object(
                         'locale', 'en', 'quote_content_snapshot', true,
                         'capture_status', $5::text, 'change_scope', $6::text))
                     RETURNING sequence_no",
                    [tenant.into(), kind.into(), target.into(), format!("forum.{kind}.updated").into(),
                     capture_status.into(), capture_scope.into()],
                )).await?.ok_or_else(|| test_error("capture event fixture missing"))?;
                let sequence: i64 = row.try_get("", "sequence_no")?;
                let result = txn.execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "INSERT INTO forum_quote_content_snapshots
                        (tenant_id, target_kind, target_id, locale, title, body, content_event_sequence_no)
                     SELECT tenant_id, target_kind, target_id, locale, title, body || $1::text, $2
                     FROM forum_quote_content_snapshots
                     WHERE tenant_id = $3 AND target_kind = $4 AND target_id = $5 AND locale = 'en'
                     ORDER BY snapshot_id DESC LIMIT 1",
                    [body_suffix.into(), sequence.into(), tenant.into(), kind.into(), target.into()],
                )).await;
                txn.rollback().await?;
                let error = result.expect_err("capture event does not describe the exact live content");
                assert!(error.to_string().contains("forum quote content snapshot event mismatch"), "{error}");
            }
        }
        Ok(())
    }.await;
    context.cleanup().await?;
    outcome
}

#[tokio::test]
async fn stale_topic_editor_cannot_replace_newer_localized_body_or_quotes() -> TestResult<()> {
    let Some(context) = PostgresForumTestDb::setup("topic_editor_revision").await? else {
        return Ok(());
    };

    let outcome = async {
        let fixture = create_quote_fixture(&context).await?;
        let service = TopicService::new(context.db.clone(), event_bus(context.db.clone()))
            .with_settings_providers(posting_cooldown::zero_cooldown_providers());
        let security = admin_security(fixture.author_id);
        let tenant_id = fixture.tenant_id;
        let topic_id = fixture.topic_id;
        let original = fixture.quoted_topic_revision_id.to_string();

        let saved = service
            .update_command(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                topic_id,
                security.clone(),
                UpdateTopicCommandInput {
                    locale: LOCALE.to_string(),
                    title: Some("New title".into()),
                    body: Some(rustok_api::RichTextDocument::single_paragraph("Newer body")),
                    expected_source_revision_id: Some(original.clone()),
                    ..Default::default()
                },
            )
            .await?;
        let revision = saved
            .quote_revision_id
            .clone()
            .expect("saved relation revision");
        assert_ne!(revision, original);

        for quotes in [None, Some(Vec::new())] {
            let error = service
                .update_command(
                    rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                    topic_id,
                    security.clone(),
                    UpdateTopicCommandInput {
                        locale: LOCALE.to_string(),
                        body: Some(rustok_api::RichTextDocument::single_paragraph("Stale body")),
                        quotes,
                        expected_source_revision_id: Some(original.clone()),
                        ..Default::default()
                    },
                )
                .await
                .expect_err("an editor opened before the successful write must conflict");
            assert_eq!(error.stable_code(), "FORUM_RELATION_REVISION_CONFLICT");
            assert!(error.is_retryable());
        }
        let current = service
            .get(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                security.clone(),
                topic_id,
                LOCALE,
            )
            .await?;
        assert_eq!(
            current.quote_revision_id.as_deref(),
            Some(revision.as_str())
        );
        assert_eq!(current.body_plain_text, "Newer body");

        // A missing locale is an explicit expectation, not an unrestricted write.
        let new_locale = service
            .update_command(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                topic_id,
                security.clone(),
                UpdateTopicCommandInput {
                    locale: "ru".into(),
                    title: Some("Russian title".into()),
                    body: Some(rustok_api::RichTextDocument::single_paragraph(
                        "Russian body",
                    )),
                    expected_source_revision_id: Some("0".into()),
                    ..Default::default()
                },
            )
            .await?;
        let error = service
            .update_command(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                topic_id,
                security.clone(),
                UpdateTopicCommandInput {
                    locale: "ru".into(),
                    title: Some("Second editor title".into()),
                    body: Some(rustok_api::RichTextDocument::single_paragraph(
                        "Second editor body",
                    )),
                    expected_source_revision_id: Some("0".into()),
                    ..Default::default()
                },
            )
            .await
            .expect_err("a second missing-locale editor must conflict");
        assert_eq!(error.stable_code(), "FORUM_RELATION_REVISION_CONFLICT");
        let current = service
            .get(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                security,
                topic_id,
                "ru",
            )
            .await?;
        assert_eq!(current.quote_revision_id, new_locale.quote_revision_id);
        assert_eq!(current.body_plain_text, "Russian body");
        Ok(())
    }
    .await;
    context.cleanup().await?;
    outcome
}

#[tokio::test]
async fn topic_editor_removes_only_selected_saved_quotes_on_postgres() -> TestResult<()> {
    let Some(context) = PostgresForumTestDb::setup("topic_quote_removal").await? else {
        return Ok(());
    };
    let outcome = async {
        let fixture = create_quote_fixture(&context).await?;
        let tenant_id = fixture.tenant_id;
        let security = admin_security(fixture.author_id);
        let service = TopicService::new(context.db.clone(), event_bus(context.db.clone()))
            .with_settings_providers(posting_cooldown::zero_cooldown_providers());
        let target = service
            .get(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                security.clone(),
                fixture.topic_id,
                LOCALE,
            )
            .await?;
        let reply_revision =
            latest_relation_revision_id(&context.db, tenant_id, "reply", fixture.reply_id).await?;
        let first = fixture.quoted_topic_revision_id.to_string();
        let second = reply_revision.to_string();
        let mut create = CreateTopicCommandInput::from(CreateTopicInput {
            locale: LOCALE.into(),
            category_id: target.category_id,
            title: "Topic with two saved quotes".into(),
            slug: Some("two-saved-quotes".into()),
            body: rustok_api::RichTextDocument::single_paragraph("Retain this body"),
            metadata: serde_json::json!({}),
            tags: Vec::new(),
            channel_slugs: None,
        });
        create.quotes = vec![
            ForumQuoteReferenceInput {
                target_kind: ForumQuoteTargetKindInput::Topic,
                target_id: fixture.topic_id,
                revision_id: fixture.quoted_topic_revision_id,
            },
            ForumQuoteReferenceInput {
                target_kind: ForumQuoteTargetKindInput::Reply,
                target_id: fixture.reply_id,
                revision_id: reply_revision,
            },
        ];
        let source = service
            .create_command(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                security.clone(),
                create,
            )
            .await?;
        let original = source.quote_revision_id.clone().expect("source revision");
        assert_eq!(source.saved_quotes.len(), 2);

        for (expected, removals, replacement) in [
            (None, vec![first.clone()], None),
            (Some("0".to_string()), vec![first.clone()], None),
            (Some(original.clone()), vec![], None),
            (
                Some(original.clone()),
                vec![first.clone(), first.clone()],
                None,
            ),
            (Some(original.clone()), vec![original.clone()], None),
            (
                Some(original.clone()),
                vec![first.clone()],
                Some(Vec::new()),
            ),
        ] {
            let error = service
                .update_command(
                    rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                    source.id,
                    security.clone(),
                    UpdateTopicCommandInput {
                        locale: LOCALE.into(),
                        expected_source_revision_id: expected,
                        remove_quote_revision_ids: Some(removals),
                        quotes: replacement,
                        ..Default::default()
                    },
                )
                .await
                .expect_err("invalid removal must not commit");
            assert!(
                matches!(error, rustok_forum::error::ForumError::Validation(_)),
                "{error}"
            );
        }

        let saved = service
            .update_command(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                source.id,
                security.clone(),
                UpdateTopicCommandInput {
                    locale: LOCALE.into(),
                    expected_source_revision_id: Some(original.clone()),
                    remove_quote_revision_ids: Some(vec![first.clone()]),
                    ..Default::default()
                },
            )
            .await?;
        assert_eq!(saved.body_plain_text, "Retain this body");
        assert_eq!(saved.saved_quotes.len(), 1);
        assert_eq!(saved.saved_quotes[0].revision_id, second);
        assert_ne!(saved.quote_revision_id, source.quote_revision_id);
        assert_eq!(
            latest_quote_count(&context.db, tenant_id, "topic", source.id).await?,
            1
        );

        let error = service
            .update_command(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                source.id,
                security.clone(),
                UpdateTopicCommandInput {
                    locale: LOCALE.into(),
                    expected_source_revision_id: Some(original),
                    remove_quote_revision_ids: Some(vec![second.clone()]),
                    ..Default::default()
                },
            )
            .await
            .expect_err("stale removal must not clear retained quotes");
        assert_eq!(error.stable_code(), "FORUM_RELATION_REVISION_CONFLICT");

        let cleared = service
            .update_command(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                source.id,
                security,
                UpdateTopicCommandInput {
                    locale: LOCALE.into(),
                    expected_source_revision_id: saved.quote_revision_id,
                    remove_quote_revision_ids: Some(vec![second]),
                    ..Default::default()
                },
            )
            .await?;
        assert!(cleared.saved_quotes.is_empty());
        assert_eq!(cleared.body_plain_text, "Retain this body");
        Ok(())
    }
    .await;
    context.cleanup().await?;
    outcome
}
