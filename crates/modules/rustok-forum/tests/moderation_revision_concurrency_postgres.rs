mod support;

use std::{sync::Arc, time::Duration};

use rustok_api::{
    HostRuntimeContext, PortActor, PortContext, PortError, PortErrorKind, RichTextDocument,
    TenantLocale,
};
use rustok_forum::{
    ApplyExactForumReplyTranslationInput, ForumError, ForumModerationSubjectAdapterFactory,
    ForumUgcTranslationApplyError, ReplyService,
};
use rustok_moderation_embedded::ModerationSubjectAdapterFactory;
use rustok_moderation_ports::{
    ApplyModerationDecisionCommand, ModerationDecisionApplication, ModerationDecisionEffect,
    ModerationDecisionEffectAction, ModerationDecisionKind, ModerationReasonCode,
    ModerationSubjectCommandPort, ModerationSubjectKind, ModerationSubjectRef,
    ModerationVisibilityState,
};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, Statement,
    TransactionTrait,
};
use tokio::time::sleep;
use uuid::Uuid;

use support::postgres::{
    OwnedPostgresForumTestDb, assert_application_waits_while_edit_owns_revision, at_postgres_stage,
    execute, postgres_backend_pid, with_owned_postgres_forum_db,
};
use support::{TestResult, test_error};

const REVISION_CONFLICT: &str = "forum.moderation_subject_revision_conflict";
const DATABASE_UNAVAILABLE: &str = "forum.moderation_database_unavailable";
const MODERATION_ACTOR: &str = "rustok-moderation";
const APPLY_OPERATION: &str = "apply_moderation_decision";

#[derive(Clone, Copy)]
struct RaceSeed {
    tenant_id: Uuid,
    category_id: Uuid,
    topic_id: Uuid,
    topic_translation_id: Uuid,
    reply_id: Uuid,
    reply_body_id: Uuid,
}

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin URL"]
async fn postgres_concurrent_content_edits_fence_topic_lock_and_reply_hide() -> TestResult<()> {
    with_owned_postgres_forum_db("moderation_revision_concurrency", |database| async move {
        at_postgres_stage(
            "topic edit vs lock",
            topic_translation_edit_fences_permanent_lock(&database),
        )
        .await?;
        at_postgres_stage(
            "reply edit vs hide",
            reply_body_edit_fences_hide_application(&database),
        )
        .await?;
        at_postgres_stage(
            "exact reply translation fences",
            reply_translation_respects_category_and_parent_fences(&database),
        )
        .await?;
        Ok(())
    })
    .await
}

async fn topic_translation_edit_fences_permanent_lock(
    database: &OwnedPostgresForumTestDb,
) -> TestResult<()> {
    let seed = seed_public_subjects(&database.db).await?;
    let reviewed_revision = topic_revision(&database.db, seed).await?;

    let edit_db = database.peer().await?;
    let edit = edit_db.begin().await?;
    edit.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE forum_topic_translations SET title = $1 WHERE tenant_id = $2 AND id = $3",
        vec![
            "Concurrent topic edit".to_string().into(),
            seed.tenant_id.into(),
            seed.topic_translation_id.into(),
        ],
    ))
    .await?;
    assert_eq!(topic_revision_in(&edit, seed).await?, reviewed_revision + 1);

    let application_db = database.peer().await?;
    let application_pid = postgres_backend_pid(&application_db).await?;
    let adapter = topic_adapter(application_db)?;
    let command = topic_lock_command(seed, reviewed_revision, Uuid::new_v4())?;
    let decision_id = command.decision_id;
    let edit_pid = postgres_backend_pid(&edit).await?;
    let mut application = Box::pin(application_call(adapter.clone(), seed.tenant_id, command));

    assert_application_waits_while_edit_owns_revision(
        application.as_mut(),
        wait_for_processing_receipt(&database.db, seed.tenant_id, decision_id),
        &database.db,
        application_pid,
        edit_pid,
        "topic",
    )
    .await?;
    edit.commit().await?;

    let first_error = application.await.expect_err(
        "overlapping topic edit must prevent lock application against the old revision",
    );
    assert_overlap_error_is_fail_closed(&first_error)?;

    assert_eq!(
        topic_revision(&database.db, seed).await?,
        reviewed_revision + 1
    );
    assert!(!topic_locked(&database.db, seed).await?);
    assert_eq!(
        topic_title(&database.db, seed).await?,
        "Concurrent topic edit"
    );

    // A new delivery against the same stale reviewed revision must deterministically resolve to
    // the semantic revision conflict once the concurrent edit has committed. A fresh decision UUID
    // avoids confusing the subject fence with the first call's owner-receipt state after a possible
    // PostgreSQL serialization retry.
    let stale = topic_lock_command(seed, reviewed_revision, Uuid::new_v4())?;
    let stale_error = adapter
        .apply_moderation_decision(
            application_context(seed.tenant_id, stale.decision_id, "topic-stale-retry"),
            stale,
        )
        .await
        .expect_err("stale topic decision must not lock edited content");
    assert_revision_conflict(&stale_error)?;
    assert!(!topic_locked(&database.db, seed).await?);
    assert_eq!(
        topic_revision(&database.db, seed).await?,
        reviewed_revision + 1
    );
    Ok(())
}

async fn reply_body_edit_fences_hide_application(
    database: &OwnedPostgresForumTestDb,
) -> TestResult<()> {
    let seed = seed_public_subjects(&database.db).await?;
    let reviewed_revision = reply_revision(&database.db, seed).await?;

    let edit_db = database.peer().await?;
    let edit = edit_db.begin().await?;
    edit.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE forum_reply_bodies SET body = $1 WHERE tenant_id = $2 AND id = $3",
        vec![
            "Concurrent reply edit".to_string().into(),
            seed.tenant_id.into(),
            seed.reply_body_id.into(),
        ],
    ))
    .await?;
    assert_eq!(reply_revision_in(&edit, seed).await?, reviewed_revision + 1);

    let application_db = database.peer().await?;
    let application_pid = postgres_backend_pid(&application_db).await?;
    let adapter = reply_adapter(application_db)?;
    let command = reply_hide_command(seed, reviewed_revision, Uuid::new_v4())?;
    let decision_id = command.decision_id;
    let edit_pid = postgres_backend_pid(&edit).await?;
    let mut application = Box::pin(application_call(adapter.clone(), seed.tenant_id, command));

    assert_application_waits_while_edit_owns_revision(
        application.as_mut(),
        wait_for_processing_receipt(&database.db, seed.tenant_id, decision_id),
        &database.db,
        application_pid,
        edit_pid,
        "reply",
    )
    .await?;
    edit.commit().await?;

    let first_error = application.await.expect_err(
        "overlapping reply edit must prevent hide application against the old revision",
    );
    assert_overlap_error_is_fail_closed(&first_error)?;

    assert_eq!(
        reply_revision(&database.db, seed).await?,
        reviewed_revision + 1
    );
    assert_eq!(reply_status(&database.db, seed).await?, "approved");
    assert_eq!(
        reply_body(&database.db, seed).await?,
        "Concurrent reply edit"
    );
    assert_public_reply_accounting(&database.db, seed).await?;
    assert_eq!(count_reply_status_events(&database.db, seed).await?, 0);

    let stale = reply_hide_command(seed, reviewed_revision, Uuid::new_v4())?;
    let stale_error = adapter
        .apply_moderation_decision(
            application_context(seed.tenant_id, stale.decision_id, "reply-stale-retry"),
            stale,
        )
        .await
        .expect_err("stale reply decision must not hide edited content");
    assert_revision_conflict(&stale_error)?;
    assert_eq!(reply_status(&database.db, seed).await?, "approved");
    assert_eq!(
        reply_revision(&database.db, seed).await?,
        reviewed_revision + 1
    );
    assert_public_reply_accounting(&database.db, seed).await?;
    assert_eq!(count_reply_status_events(&database.db, seed).await?, 0);
    Ok(())
}

async fn reply_translation_respects_category_and_parent_fences(
    database: &OwnedPostgresForumTestDb,
) -> TestResult<()> {
    let seed = seed_public_subjects(&database.db).await?;
    let revision = reply_revision(&database.db, seed).await?;
    let peer = database.peer().await?;
    let service = ReplyService::new(
        peer.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(peer.clone()))),
    );
    let input = ApplyExactForumReplyTranslationInput {
        source_locale: TenantLocale::new("en").expect("source locale"),
        target_locale: TenantLocale::new("nl").expect("target locale"),
        body: RichTextDocument::single_paragraph("Translated reply"),
        expected_resource_revision: revision,
        expected_source_revision: revision,
        expected_target_revision: None,
    };

    // An earlier-ranked scope must block translation before it can acquire
    // the reply revision. Exercise both category and parent-row admission.
    for category_scope in [true, false] {
        let holder_db = database.peer().await?;
        let holder = holder_db.begin().await?;
        if category_scope {
            holder
                .execute_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
                    vec![seed.tenant_id.to_string().into()],
                ))
                .await?;
        } else {
            holder
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT id FROM forum_topics WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
                    vec![seed.tenant_id.into(), seed.topic_id.into()],
                ))
                .await?
                .expect("parent topic exists");
        }
        let txn = peer.begin().await?;
        txn.execute_unprepared("SET LOCAL lock_timeout = '250ms'")
            .await?;
        let result = service
            .apply_exact_translation_in_tx(&txn, seed.tenant_id, seed.reply_id, input.clone())
            .await;
        txn.rollback().await?;
        holder.rollback().await?;
        let error = result.expect_err("an earlier Forum lock must fence translation");
        match error {
            ForumUgcTranslationApplyError::Forum(ForumError::Database(error)) => {
                let detail = format!("{error:?}");
                assert!(
                    detail.contains("55P03") || detail.contains("lock timeout"),
                    "expected the held scope to cause a lock timeout, got {detail}"
                );
            }
            other => {
                return Err(test_error(format!(
                    "unexpected translation error: {other:?}"
                )));
            }
        }
        assert_eq!(reply_revision(&database.db, seed).await?, revision);
    }

    // Once both scopes are released, the same exact proposal is admissible.
    let txn = peer.begin().await?;
    let applied = service
        .apply_exact_translation_in_tx(&txn, seed.tenant_id, seed.reply_id, input)
        .await?;
    txn.commit().await?;
    assert!(applied.resource_revision > revision);
    assert_eq!(
        reply_revision(&database.db, seed).await?,
        applied.resource_revision
    );
    Ok(())
}

async fn application_call(
    adapter: Arc<dyn ModerationSubjectCommandPort>,
    tenant_id: Uuid,
    command: ApplyModerationDecisionCommand,
) -> Result<ModerationDecisionApplication, PortError> {
    adapter
        .apply_moderation_decision(
            application_context(tenant_id, command.decision_id, "overlapping-application"),
            command,
        )
        .await
}

async fn wait_for_processing_receipt(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    decision_id: Uuid,
) -> TestResult<()> {
    for _ in 0..100 {
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT status FROM owner_operation_receipts WHERE tenant_id = $1 AND owner_slug = 'forum' AND idempotency_key = $2 AND operation = $3",
                vec![
                    tenant_id.into(),
                    decision_id.to_string().into(),
                    APPLY_OPERATION.to_string().into(),
                ],
            ))
            .await?;
        if let Some(row) = row {
            let status: String = row.try_get("", "status")?;
            if status == "processing" {
                return Ok(());
            }
            return Err(test_error(format!(
                "Forum moderation receipt reached unexpected `{status}` state before concurrent edit commit"
            )));
        }
        sleep(Duration::from_millis(10)).await;
    }
    Err(test_error(
        "Forum moderation application did not reach the owner receipt boundary while edit transaction was open",
    ))
}

fn assert_overlap_error_is_fail_closed(error: &PortError) -> TestResult<()> {
    match error.code.as_str() {
        REVISION_CONFLICT => assert_revision_conflict(error),
        DATABASE_UNAVAILABLE => {
            if error.kind != PortErrorKind::Unavailable || !error.retryable {
                return Err(test_error(format!(
                    "serialization/storage overlap must remain retryable unavailable, got {error}"
                )));
            }
            Ok(())
        }
        other => Err(test_error(format!(
            "concurrent Forum moderation application returned unexpected error code `{other}`: {error}"
        ))),
    }
}

fn assert_revision_conflict(error: &PortError) -> TestResult<()> {
    if error.kind != PortErrorKind::Conflict || error.retryable || error.code != REVISION_CONFLICT {
        return Err(test_error(format!(
            "expected non-retryable Forum moderation revision conflict, got {error}"
        )));
    }
    Ok(())
}

fn topic_adapter(db: DatabaseConnection) -> TestResult<Arc<dyn ModerationSubjectCommandPort>> {
    Ok(ForumModerationSubjectAdapterFactory::topic().build(
        &HostRuntimeContext::new(db.clone()).with_shared_value(
            rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
                rustok_outbox::OutboxTransport::new(db),
            )),
        ),
    )?)
}

fn reply_adapter(db: DatabaseConnection) -> TestResult<Arc<dyn ModerationSubjectCommandPort>> {
    Ok(ForumModerationSubjectAdapterFactory::reply().build(
        &HostRuntimeContext::new(db.clone()).with_shared_value(
            rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
                rustok_outbox::OutboxTransport::new(db),
            )),
        ),
    )?)
}

fn topic_lock_command(
    seed: RaceSeed,
    reviewed_revision: i64,
    decision_id: Uuid,
) -> TestResult<ApplyModerationDecisionCommand> {
    Ok(ApplyModerationDecisionCommand {
        decision_id,
        subject: ModerationSubjectRef {
            module: "forum".to_string(),
            kind: ModerationSubjectKind::ForumTopic,
            id: seed.topic_id,
            revision: reviewed_revision,
        },
        decision_kind: ModerationDecisionKind::Lock,
        reason_code: ModerationReasonCode::Other,
        effect: ModerationDecisionEffect::v1(ModerationDecisionEffectAction::Lock {
            effective_until: None,
        })?,
        decision_hash: "a".repeat(64),
    })
}

fn reply_hide_command(
    seed: RaceSeed,
    reviewed_revision: i64,
    decision_id: Uuid,
) -> TestResult<ApplyModerationDecisionCommand> {
    Ok(ApplyModerationDecisionCommand {
        decision_id,
        subject: ModerationSubjectRef {
            module: "forum".to_string(),
            kind: ModerationSubjectKind::ForumPost,
            id: seed.reply_id,
            revision: reviewed_revision,
        },
        decision_kind: ModerationDecisionKind::Hide,
        reason_code: ModerationReasonCode::Other,
        effect: ModerationDecisionEffect::v1(ModerationDecisionEffectAction::SetVisibility {
            state: ModerationVisibilityState::Hidden,
        })?,
        decision_hash: "b".repeat(64),
    })
}

fn application_context(tenant_id: Uuid, decision_id: Uuid, correlation: &str) -> PortContext {
    let decision = decision_id.to_string();
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service(MODERATION_ACTOR),
        "und",
        correlation,
    )
    .with_causation_id(decision.clone())
    .with_idempotency_key(decision)
    .with_deadline(Duration::from_secs(5))
}

async fn seed_public_subjects(db: &DatabaseConnection) -> TestResult<RaceSeed> {
    let seed = RaceSeed {
        tenant_id: Uuid::new_v4(),
        category_id: Uuid::new_v4(),
        topic_id: Uuid::new_v4(),
        topic_translation_id: Uuid::new_v4(),
        reply_id: Uuid::new_v4(),
        reply_body_id: Uuid::new_v4(),
    };
    execute(
        db,
        format!(
            r#"
            INSERT INTO tenants (id) VALUES ('{}');
            INSERT INTO forum_categories
                (id, tenant_id, moderated, topic_count, reply_count)
            VALUES
                ('{}', '{}', FALSE, 1, 1);
            INSERT INTO forum_topics
                (id, tenant_id, category_id, status, metadata, is_pinned, is_locked, reply_count)
            VALUES
                ('{}', '{}', '{}', 'open', '{{}}', FALSE, FALSE, 1);
            INSERT INTO forum_topic_translations
                (id, tenant_id, topic_id, locale, title, slug, body)
            VALUES
                ('{}', '{}', '{}', 'en', 'Reviewed topic', 'reviewed-topic', 'Reviewed topic body');
            INSERT INTO forum_replies
                (id, tenant_id, topic_id, status, position)
            VALUES
                ('{}', '{}', '{}', 'approved', 1);
            INSERT INTO forum_reply_bodies
                (id, tenant_id, reply_id, locale, body)
            VALUES
                ('{}', '{}', '{}', 'en', 'Reviewed reply body');
            "#,
            seed.tenant_id,
            seed.category_id,
            seed.tenant_id,
            seed.topic_id,
            seed.tenant_id,
            seed.category_id,
            seed.topic_translation_id,
            seed.tenant_id,
            seed.topic_id,
            seed.reply_id,
            seed.tenant_id,
            seed.topic_id,
            seed.reply_body_id,
            seed.tenant_id,
            seed.reply_id,
        ),
    )
    .await?;
    // Recalculate the trigger-maintained counts once the approved reply exists.
    execute(
        db,
        format!(
            "UPDATE forum_topics SET reply_count = 1 WHERE id = '{}';
             UPDATE forum_categories SET reply_count = 1 WHERE id = '{}';",
            seed.topic_id, seed.category_id,
        ),
    )
    .await?;
    Ok(seed)
}

async fn topic_revision(db: &DatabaseConnection, seed: RaceSeed) -> TestResult<i64> {
    scalar_i64(
        db,
        format!(
            "SELECT revision::bigint AS value FROM forum_topic_moderation_subject_revisions WHERE tenant_id = '{}' AND topic_id = '{}'",
            seed.tenant_id, seed.topic_id
        ),
    )
    .await
}

async fn topic_revision_in(db: &DatabaseTransaction, seed: RaceSeed) -> TestResult<i64> {
    scalar_i64_on(
        db,
        format!(
            "SELECT revision::bigint AS value FROM forum_topic_moderation_subject_revisions WHERE tenant_id = '{}' AND topic_id = '{}'",
            seed.tenant_id, seed.topic_id
        ),
    )
    .await
}

async fn reply_revision(db: &DatabaseConnection, seed: RaceSeed) -> TestResult<i64> {
    scalar_i64(
        db,
        format!(
            "SELECT revision::bigint AS value FROM forum_reply_moderation_subject_revisions WHERE tenant_id = '{}' AND reply_id = '{}'",
            seed.tenant_id, seed.reply_id
        ),
    )
    .await
}

async fn reply_revision_in(db: &DatabaseTransaction, seed: RaceSeed) -> TestResult<i64> {
    scalar_i64_on(
        db,
        format!(
            "SELECT revision::bigint AS value FROM forum_reply_moderation_subject_revisions WHERE tenant_id = '{}' AND reply_id = '{}'",
            seed.tenant_id, seed.reply_id
        ),
    )
    .await
}

async fn topic_locked(db: &DatabaseConnection, seed: RaceSeed) -> TestResult<bool> {
    scalar_bool(
        db,
        format!(
            "SELECT is_locked AS value FROM forum_topics WHERE tenant_id = '{}' AND id = '{}'",
            seed.tenant_id, seed.topic_id
        ),
    )
    .await
}

async fn topic_title(db: &DatabaseConnection, seed: RaceSeed) -> TestResult<String> {
    scalar_string(
        db,
        format!(
            "SELECT title AS value FROM forum_topic_translations WHERE tenant_id = '{}' AND id = '{}'",
            seed.tenant_id, seed.topic_translation_id
        ),
    )
    .await
}

async fn reply_status(db: &DatabaseConnection, seed: RaceSeed) -> TestResult<String> {
    scalar_string(
        db,
        format!(
            "SELECT status AS value FROM forum_replies WHERE tenant_id = '{}' AND id = '{}'",
            seed.tenant_id, seed.reply_id
        ),
    )
    .await
}

async fn reply_body(db: &DatabaseConnection, seed: RaceSeed) -> TestResult<String> {
    scalar_string(
        db,
        format!(
            "SELECT body AS value FROM forum_reply_bodies WHERE tenant_id = '{}' AND id = '{}'",
            seed.tenant_id, seed.reply_body_id
        ),
    )
    .await
}

async fn assert_public_reply_accounting(db: &DatabaseConnection, seed: RaceSeed) -> TestResult<()> {
    assert_eq!(
        scalar_i64(
            db,
            format!(
                "SELECT reply_count::bigint AS value FROM forum_topics WHERE tenant_id = '{}' AND id = '{}'",
                seed.tenant_id, seed.topic_id
            ),
        )
        .await?,
        1
    );
    assert_eq!(
        scalar_i64(
            db,
            format!(
                "SELECT reply_count::bigint AS value FROM forum_categories WHERE tenant_id = '{}' AND id = '{}'",
                seed.tenant_id, seed.category_id
            ),
        )
        .await?,
        1
    );
    Ok(())
}

async fn count_reply_status_events(db: &DatabaseConnection, seed: RaceSeed) -> TestResult<i64> {
    scalar_i64(
        db,
        format!(
            "SELECT COUNT(*)::bigint AS value FROM sys_events WHERE event_type = 'forum.reply.status_changed' AND tenant_id = '{}'",
            seed.tenant_id
        ),
    )
    .await
}

async fn scalar_i64(db: &DatabaseConnection, sql: String) -> TestResult<i64> {
    scalar_i64_on(db, sql).await
}

async fn scalar_i64_on<C>(db: &C, sql: String) -> TestResult<i64>
where
    C: ConnectionTrait,
{
    let row = db
        .query_one_raw(Statement::from_string(DatabaseBackend::Postgres, sql))
        .await?
        .ok_or_else(|| test_error("scalar PostgreSQL query returned no row"))?;
    Ok(row.try_get("", "value")?)
}

async fn scalar_bool(db: &DatabaseConnection, sql: String) -> TestResult<bool> {
    let row = db
        .query_one_raw(Statement::from_string(DatabaseBackend::Postgres, sql))
        .await?
        .ok_or_else(|| test_error("boolean PostgreSQL query returned no row"))?;
    Ok(row.try_get("", "value")?)
}

async fn scalar_string(db: &DatabaseConnection, sql: String) -> TestResult<String> {
    let row = db
        .query_one_raw(Statement::from_string(DatabaseBackend::Postgres, sql))
        .await?
        .ok_or_else(|| test_error("string PostgreSQL query returned no row"))?;
    Ok(row.try_get("", "value")?)
}
