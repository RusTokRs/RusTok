#![cfg(all(feature = "mod-forum", feature = "mod-moderation"))]

use std::{env, error::Error, future::Future, sync::Arc, time::Duration};

use rustok_api::{HostRuntimeContext, PortActor, PortContext, RichTextDocument};
use rustok_core::{MigrationSource, SecurityContext, UserRole, events::EventTransport};
use rustok_distribution::in_process_forum_taxonomy_port;
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput,
    ForumModerationSubjectAdapterFactory, ForumModule, MoveCategoryInput,
    ReorderCategorySiblingsInput, ReplyService, TopicService,
};
use rustok_moderation::{
    APPLICATION_ADAPTER_DEADLINE_SECONDS, ApplyModerationDecisionCommand,
    AssignModerationCaseCommand, DecideModerationCaseCommand, ModerationApplicationOperationStatus,
    ModerationCasePriority, ModerationCaseRecord, ModerationCaseStatus, ModerationDecisionEffect,
    ModerationDecisionEffectAction, ModerationDecisionKind, ModerationDecisionRecord,
    ModerationReasonCode, ModerationReporterKind, ModerationScopeRef, ModerationService,
    ModerationSubjectAdapterFactory, ModerationSubjectAdapterRegistry, ModerationSubjectKind,
    ModerationSubjectRef, ModerationVisibilityState, OpenModerationCaseCommand,
    SubmitModerationReportCommand,
};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use rustok_test_utils::{
    postgres_fixture::{PostgresDatabase, with_postgres_databases_from_template0},
    unique_postgres_database_name,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use sea_orm_migration::SchemaManager;
use serde_json::json;
use uuid::Uuid;

const FORUM_DATABASE_ENV: &str = "RUSTOK_FORUM_TEST_DATABASE_URL";
const MODERATION_DATABASE_ENV: &str = "RUSTOK_MODERATION_TEST_DATABASE_URL";
const DISPATCH_ACTOR: &str = "rustok-moderation";
const APPLY_OPERATION: &str = "apply_moderation_decision";

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct TestDatabase {
    owner: PostgresDatabase,
    db: DatabaseConnection,
}

impl TestDatabase {
    async fn setup(owner: PostgresDatabase) -> TestResult<Self> {
        let db = owner.connect_single_session().await?;
        db.execute_unprepared("SET search_path TO public").await?;
        let manager = SchemaManager::new(&db);

        // Same minimal platform identities as the Forum owner PostgreSQL
        // fixtures; current attachment migrations also reference tenants.
        db.execute_unprepared(
            r#"
            CREATE TABLE tenants (id UUID NOT NULL PRIMARY KEY);
            CREATE TABLE users (
                id UUID NOT NULL PRIMARY KEY,
                tenant_id UUID NOT NULL
            )
            "#,
        )
        .await?;
        for migration in OutboxModule.migrations() {
            migration.up(&manager).await?;
        }
        for migration in TaxonomyModule.migrations() {
            migration.up(&manager).await?;
        }
        flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
        for migration in ForumModule.migrations() {
            migration.up(&manager).await?;
        }
        for migration in rustok_moderation::ModerationModule.migrations() {
            migration.up(&manager).await?;
        }
        Ok(Self { owner, db })
    }

    async fn peer(&self) -> TestResult<DatabaseConnection> {
        let db = self.owner.connect_single_session().await?;
        db.execute_unprepared("SET search_path TO public").await?;
        Ok(db)
    }
}

#[derive(Clone, Copy)]
struct ForumSeed {
    tenant_id: Uuid,
    category_id: Uuid,
    topic_id: Uuid,
    author_id: Uuid,
    reply_id: Uuid,
}

#[test]
fn postgres_admission_requires_explicit_disposable_url() {
    assert!(validate_admin_url(None, None).is_err());
    assert!(validate_admin_url(Some("sqlite::memory:".into()), None).is_err());
    assert!(validate_admin_url(None, Some("sqlite::memory:".into())).is_err());
    let url = "postgres://fixture.invalid/postgres";
    assert_eq!(validate_admin_url(Some(url.into()), None).unwrap(), url);
    assert_eq!(validate_admin_url(None, Some(url.into())).unwrap(), url);
}

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin URL"]
async fn forum_receipt_replays_after_lost_response_before_stale_revision_check() -> TestResult<()> {
    let admin_url = validate_admin_url(
        env::var(FORUM_DATABASE_ENV).ok(),
        env::var(MODERATION_DATABASE_ENV).ok(),
    )?;
    let name = unique_postgres_database_name("rustok_forum_moderation_lost_response");
    with_postgres_databases_from_template0(&admin_url, [&name], |[owner]| async move {
        let database = at_stage("owner migrations", TestDatabase::setup(owner)).await?;
        at_stage("receipt replay", run_lost_response_contract(&database)).await
    })
    .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires an explicitly disposable PostgreSQL admin URL"]
async fn postgres_native_forum_category_binding_uses_taxonomy_placement() -> TestResult<()> {
    let admin_url = validate_admin_url(
        env::var(FORUM_DATABASE_ENV).ok(),
        env::var(MODERATION_DATABASE_ENV).ok(),
    )?;
    let name = unique_postgres_database_name("rustok_forum_native_category");
    with_postgres_databases_from_template0(&admin_url, [&name], |[owner]| async move {
        let database = at_stage(
            "native Category owner migrations",
            TestDatabase::setup(owner),
        )
        .await?;
        at_stage(
            "native Category placement",
            exercise_native_category_binding(&database),
        )
        .await
    })
    .await?;
    Ok(())
}

async fn exercise_native_category_binding(database: &TestDatabase) -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let admin_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let db = &database.db;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO tenants (id) VALUES ($1)",
        [tenant_id.into()],
    ))
    .await?;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO users (id, tenant_id) VALUES ($1, $2)",
        [admin_id.into(), tenant_id.into()],
    ))
    .await?;

    let categories = CategoryService::new(db.clone())
        .with_taxonomy_port(in_process_forum_taxonomy_port(db.clone()))
        .with_event_bus(event_bus(db.clone()));
    let input = |slug: &str, parent_id, position| CreateCategoryInput {
        locale: "en".into(),
        name: slug.into(),
        slug: slug.into(),
        description: None,
        icon: None,
        color: None,
        parent_id,
        position: Some(position),
        moderated: false,
    };
    let root = categories
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            input("root", None, 0),
        )
        .await?;
    let first = categories
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            input("first", Some(root.id), 0),
        )
        .await?;
    let second = categories
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            input("second", Some(root.id), 0),
        )
        .await?;
    // Insertion at zero shifts the first sibling in canonical Taxonomy.
    let initial_first = categories
        .get(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            first.id,
            "en",
        )
        .await?;
    assert_eq!(initial_first.position, 1);
    assert_eq!(second.position, 0);

    let reordered = categories
        .reorder_siblings(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            ReorderCategorySiblingsInput {
                parent_id: Some(root.id),
                ordered_category_ids: vec![first.id, second.id],
            },
        )
        .await?;
    assert_eq!(
        reordered
            .siblings
            .iter()
            .map(|row| (row.id, row.position))
            .collect::<Vec<_>>(),
        vec![(first.id, 0), (second.id, 1)]
    );
    let moved = categories
        .move_category(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            second.id,
            admin.clone(),
            MoveCategoryInput {
                parent_id: None,
                position: 1,
            },
        )
        .await?;
    assert_eq!(moved.moved.id, second.id);
    assert_eq!(moved.moved.parent_id, None);
    assert_eq!(moved.moved.position, 1);

    // Fresh connection and actual native port, rather than command response
    // alone: placement and localized copy are read from the Taxonomy owner.
    let peer = database.peer().await?;
    let read = CategoryService::new(peer.clone())
        .with_taxonomy_port(in_process_forum_taxonomy_port(peer.clone()));
    let second_read = read
        .get_with_locale_fallback(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            second.id,
            "fr-CA",
            Some("en"),
        )
        .await?;
    assert_eq!(second_read.parent_id, None);
    assert_eq!(second_read.position, 1);
    assert_eq!(second_read.effective_locale, "en");
    assert_eq!(second_read.slug, "second");
    let first_read = read
        .get(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            first.id,
            "en",
        )
        .await?;
    assert_eq!(first_read.parent_id, Some(root.id));
    assert_eq!(first_read.position, 0);
    assert_eq!(
        scalar_i64(
            &peer,
            "SELECT COUNT(*)::bigint AS value FROM taxonomy_category_hierarchy WHERE tenant_id = $1 AND term_id = $2 AND parent_term_id IS NULL AND position = 1",
            vec![tenant_id.into(), second.id.into()],
        ).await?,
        1
    );
    assert!(
        read.get(
            rustok_api::StorageScope::try_from(Uuid::new_v4())?,
            admin,
            second.id,
            "en"
        )
        .await
        .is_err()
    );
    Ok(())
}

async fn run_lost_response_contract(database: &TestDatabase) -> TestResult<()> {
    let seed = at_stage("Forum seed", seed_approved_reply(&database.db)).await?;
    at_stage(
        "initial approved reply state",
        assert_reply_state(&database.db, &seed, 1, "approved"),
    )
    .await?;
    assert_eq!(count_status_events(&database.db).await?, 0);
    let reviewed_revision = reply_revision(&database.db, &seed).await?;
    assert!(reviewed_revision > 0);

    let moderation = ModerationService::new(database.peer().await?);
    let (case, decision) = at_stage(
        "Moderation decision creation",
        seed_hide_decision(
            &moderation,
            seed.tenant_id,
            seed.author_id,
            seed.reply_id,
            reviewed_revision,
        ),
    )
    .await?;
    let command = application_command(&case, &decision)?;

    let factory = ForumModerationSubjectAdapterFactory::reply();
    let adapter = factory.build(
        &HostRuntimeContext::new(database.db.clone())
            .with_shared_value(event_bus(database.db.clone())),
    )?;

    // Model a response loss after the producer owner has committed but before Moderation records
    // the result. Forum applies the real effect and completes the real owner-operation receipt;
    // Moderation intentionally remains pending/decided.
    let first_application = at_stage(
        "first Forum moderation application",
        adapter.apply_moderation_decision(
            application_context(seed.tenant_id, decision.id, "lost-response-first"),
            command,
        ),
    )
    .await?;
    assert!(first_application.applied_revision > reviewed_revision);
    assert_reply_state(&database.db, &seed, 0, "hidden").await?;
    let revision_after_first = reply_revision(&database.db, &seed).await?;
    assert_eq!(revision_after_first, first_application.applied_revision);
    assert_eq!(count_status_events(&database.db).await?, 1);
    assert_completed_receipt(&database.db, seed.tenant_id, decision.id).await?;

    let pending = moderation
        .get_application_operation(seed.tenant_id, decision.id)
        .await?
        .ok_or_else(|| test_error("Moderation operation disappeared after Forum-only commit"))?;
    assert_eq!(
        pending.status,
        ModerationApplicationOperationStatus::Pending
    );
    assert_eq!(pending.attempt_count, 0);
    assert_eq!(
        moderation
            .get_case(seed.tenant_id, case.id)
            .await?
            .ok_or_else(|| test_error("Moderation case disappeared after Forum-only commit"))?
            .status,
        ModerationCaseStatus::Decided
    );

    // The immutable reviewed revision is now stale in Forum. A normal re-execution would hit the
    // revision fence. The dispatcher can succeed only because the completed receipt is admitted
    // and replayed before Forum touches the subject again.
    let mut registry = ModerationSubjectAdapterRegistry::default();
    registry.register_arc(adapter)?;
    let dispatched = at_stage(
        "Moderation dispatcher receipt replay",
        moderation.dispatch_application_operation_once(
            &registry,
            seed.tenant_id,
            decision.id,
            "postgres-forum-lost-response-replay",
        ),
    )
    .await?
    .ok_or_else(|| {
        test_error("pending Moderation operation was not claimable after response loss")
    })?;

    assert_eq!(
        dispatched.status,
        ModerationApplicationOperationStatus::Applied
    );
    assert_eq!(dispatched.attempt_count, 1);
    assert_eq!(
        dispatched.applied_revision,
        Some(first_application.applied_revision)
    );
    assert_eq!(
        moderation
            .get_case(seed.tenant_id, case.id)
            .await?
            .ok_or_else(|| test_error("Moderation case disappeared after receipt replay"))?
            .status,
        ModerationCaseStatus::Closed
    );

    // Replay must not execute the producer mutation twice.
    assert_reply_state(&database.db, &seed, 0, "hidden").await?;
    assert_eq!(
        reply_revision(&database.db, &seed).await?,
        revision_after_first
    );
    assert_eq!(count_status_events(&database.db).await?, 1);
    assert_completed_receipt(&database.db, seed.tenant_id, decision.id).await?;
    Ok(())
}

async fn seed_approved_reply(db: &DatabaseConnection) -> TestResult<ForumSeed> {
    let tenant_id = Uuid::new_v4();
    let admin_id = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(admin_id));

    // Only platform identity prerequisites are seeded directly. Forum category
    // placement is now Taxonomy-owned; use the real native binding rather than
    // writing retired category columns or bypassing the topic's owner setup.
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO tenants (id) VALUES ($1)",
        [tenant_id.into()],
    ))
    .await?;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO users (id, tenant_id) VALUES ($1, $2), ($3, $2)",
        [admin_id.into(), tenant_id.into(), author_id.into()],
    ))
    .await?;

    let taxonomy = in_process_forum_taxonomy_port(db.clone());
    let bus = event_bus(db.clone());
    let category_service = CategoryService::new(db.clone())
        .with_taxonomy_port(taxonomy.clone())
        .with_event_bus(bus.clone());
    let category = at_stage(
        "Forum category creation",
        category_service.create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".into(),
                name: "Lost response replay".into(),
                slug: "lost-response-replay".into(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        ),
    )
    .await?;
    let topic_service =
        TopicService::new(db.clone(), bus.clone()).with_taxonomy_port(taxonomy.clone());
    let topic = at_stage(
        "Forum topic creation",
        topic_service.create(
            tenant_id,
            admin,
            CreateTopicInput {
                locale: "en".into(),
                category_id: category.id,
                title: "Lost response replay".into(),
                slug: Some("lost-response-replay".into()),
                body: RichTextDocument::single_paragraph("Parent topic for replay"),
                metadata: json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        ),
    )
    .await?;
    let reply_service = ReplyService::new(db.clone(), bus).with_taxonomy_port(taxonomy);
    let reply = at_stage(
        "Forum reply creation",
        reply_service.create(
            tenant_id,
            SecurityContext::new(UserRole::Customer, Some(author_id)),
            topic.id,
            CreateReplyInput {
                locale: "en".to_string(),
                content: RichTextDocument::single_paragraph("lost response replay fixture"),
                parent_reply_id: None,
            },
        ),
    )
    .await?;
    assert_eq!(reply.status, "approved");
    Ok(ForumSeed {
        tenant_id,
        category_id: category.id,
        topic_id: topic.id,
        author_id,
        reply_id: reply.id,
    })
}

// The shared supervisor intentionally redacts primary failure details. Report
// only static owner-stage names here, preserving the original error and safely
// distinguishing domain failures from fixture cleanup failures.
async fn at_stage<T, E>(
    stage: &'static str,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    let result = work.await;
    if result.is_err() {
        #[allow(clippy::print_stderr)]
        {
            eprintln!("Forum/Moderation contract failed during {stage}");
        }
    }
    result
}

async fn seed_hide_decision(
    service: &ModerationService,
    tenant_id: Uuid,
    actor_id: Uuid,
    reply_id: Uuid,
    subject_revision: i64,
) -> TestResult<(ModerationCaseRecord, ModerationDecisionRecord)> {
    let subject = ModerationSubjectRef {
        module: "forum".to_string(),
        kind: ModerationSubjectKind::ForumPost,
        id: reply_id,
        revision: subject_revision,
    };
    let report = service
        .submit_report_replay_safe(
            write_context(tenant_id, actor_id, "lost-response-report"),
            SubmitModerationReportCommand {
                scope: ModerationScopeRef::platform(),
                subject: subject.clone(),
                reporter_kind: ModerationReporterKind::User,
                reporter_id: Some(actor_id),
                reason_code: ModerationReasonCode::Spam,
                description_reference: None,
                metadata: json!({"source": "forum-moderation-lost-response-postgres"}),
            },
        )
        .await?;
    let case = service
        .open_case_replay_safe(
            write_context(tenant_id, actor_id, "lost-response-case"),
            OpenModerationCaseCommand {
                scope: ModerationScopeRef::platform(),
                subject,
                queue_key: "content".to_string(),
                priority: ModerationCasePriority::Normal,
                policy_id: None,
                policy_version: 1,
                report_ids: vec![report.id],
                metadata: json!({"source": "forum-moderation-lost-response-postgres"}),
            },
        )
        .await?;
    let assigned = service
        .assign_case_replay_safe(
            write_context(tenant_id, actor_id, "lost-response-assign"),
            AssignModerationCaseCommand {
                case_id: case.id,
                expected_revision: case.revision,
                moderator_id: actor_id,
            },
        )
        .await?;
    let decision = service
        .decide_case_replay_safe(
            write_context(tenant_id, actor_id, "lost-response-decide"),
            DecideModerationCaseCommand {
                case_id: assigned.id,
                expected_revision: assigned.revision,
                decision_kind: ModerationDecisionKind::Hide,
                reason_code: ModerationReasonCode::Spam,
                effect: ModerationDecisionEffect::v1(
                    ModerationDecisionEffectAction::SetVisibility {
                        state: ModerationVisibilityState::Hidden,
                    },
                )?,
                policy_snapshot: json!({"policy": "forum-lost-response", "version": 1}),
            },
        )
        .await?;
    let decided = service
        .get_case(tenant_id, case.id)
        .await?
        .ok_or_else(|| test_error("decided lost-response case is missing"))?;
    assert_eq!(decided.status, ModerationCaseStatus::Decided);
    Ok((decided, decision))
}

fn application_command(
    case: &ModerationCaseRecord,
    decision: &ModerationDecisionRecord,
) -> TestResult<ApplyModerationDecisionCommand> {
    Ok(ApplyModerationDecisionCommand {
        decision_id: decision.id,
        subject: case.subject.clone(),
        decision_kind: decision.decision_kind,
        reason_code: decision.reason_code,
        effect: decision
            .effect
            .clone()
            .ok_or_else(|| test_error("typed Moderation decision effect is missing"))?,
        decision_hash: decision.decision_hash.clone(),
    })
}

fn application_context(tenant_id: Uuid, decision_id: Uuid, correlation: &str) -> PortContext {
    let id = decision_id.to_string();
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service(DISPATCH_ACTOR),
        "und",
        correlation,
    )
    .with_causation_id(id.clone())
    .with_idempotency_key(id)
    .with_deadline(Duration::from_secs(APPLICATION_ADAPTER_DEADLINE_SECONDS))
}

fn write_context(tenant_id: Uuid, actor_id: Uuid, key: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        format!("forum-moderation-lost-response-{key}"),
    )
    .with_idempotency_key(key)
    .with_deadline(Duration::from_secs(5))
}

fn event_bus(db: DatabaseConnection) -> TransactionalEventBus {
    let transport = OutboxTransport::new(db);
    // Other Distribution targets use mock fallback. This exact test must
    // admit a real transactional writer instead of entering that branch.
    assert!(transport.supports_transactional_writes());
    TransactionalEventBus::new(Arc::new(transport))
}

async fn assert_reply_state(
    db: &DatabaseConnection,
    seed: &ForumSeed,
    expected_count: i64,
    expected_status: &str,
) -> TestResult<()> {
    let topic_count = scalar_i64(
        db,
        "SELECT reply_count::bigint AS value FROM forum_topics WHERE tenant_id = $1 AND id = $2",
        vec![seed.tenant_id.into(), seed.topic_id.into()],
    )
    .await?;
    let category_count = scalar_i64(
        db,
        "SELECT reply_count::bigint AS value FROM forum_categories WHERE tenant_id = $1 AND id = $2",
        vec![seed.tenant_id.into(), seed.category_id.into()],
    )
    .await?;
    let user_count = scalar_i64(
        db,
        "SELECT reply_count::bigint AS value FROM forum_user_stats WHERE tenant_id = $1 AND user_id = $2",
        vec![seed.tenant_id.into(), seed.author_id.into()],
    )
    .await?;
    let status = scalar_string(
        db,
        "SELECT status AS value FROM forum_replies WHERE tenant_id = $1 AND id = $2",
        vec![seed.tenant_id.into(), seed.reply_id.into()],
    )
    .await?;
    if topic_count != expected_count
        || category_count != expected_count
        || user_count != expected_count
        || status != expected_status
    {
        return Err(test_error(format!(
            "unexpected Forum reply state: topic={topic_count}, category={category_count}, user={user_count}, status={status}; expected count={expected_count}, status={expected_status}"
        )));
    }
    Ok(())
}

async fn reply_revision(db: &DatabaseConnection, seed: &ForumSeed) -> TestResult<i64> {
    scalar_i64(
        db,
        "SELECT revision::bigint AS value FROM forum_reply_moderation_subject_revisions WHERE tenant_id = $1 AND reply_id = $2",
        vec![seed.tenant_id.into(), seed.reply_id.into()],
    )
    .await
}

async fn count_status_events(db: &DatabaseConnection) -> TestResult<i64> {
    scalar_i64(
        db,
        "SELECT COUNT(*)::bigint AS value FROM sys_events WHERE event_type = 'forum.reply.status_changed'",
        Vec::new(),
    )
    .await
}

async fn assert_completed_receipt(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    decision_id: Uuid,
) -> TestResult<()> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT status, response_json IS NOT NULL AS has_response, completed_at IS NOT NULL AS has_completed_at FROM owner_operation_receipts WHERE tenant_id = $1 AND owner_slug = 'forum' AND idempotency_key = $2 AND operation = $3",
            vec![
                tenant_id.into(),
                decision_id.to_string().into(),
                APPLY_OPERATION.to_string().into(),
            ],
        ))
        .await?
        .ok_or_else(|| test_error("completed Forum moderation application receipt is missing"))?;
    assert_eq!(row.try_get::<String>("", "status")?, "completed");
    assert!(row.try_get::<bool>("", "has_response")?);
    assert!(row.try_get::<bool>("", "has_completed_at")?);
    assert_eq!(
        scalar_i64(
            db,
            "SELECT COUNT(*)::bigint AS value FROM owner_operation_receipts WHERE tenant_id = $1 AND owner_slug = 'forum' AND idempotency_key = $2",
            vec![tenant_id.into(), decision_id.to_string().into()],
        )
        .await?,
        1
    );
    Ok(())
}

async fn scalar_i64(
    db: &DatabaseConnection,
    sql: &str,
    values: Vec<sea_orm::Value>,
) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            sql,
            values,
        ))
        .await?
        .ok_or_else(|| test_error("scalar PostgreSQL query returned no row"))?;
    Ok(row.try_get("", "value")?)
}

async fn scalar_string(
    db: &DatabaseConnection,
    sql: &str,
    values: Vec<sea_orm::Value>,
) -> TestResult<String> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            sql,
            values,
        ))
        .await?
        .ok_or_else(|| test_error("scalar PostgreSQL query returned no row"))?;
    Ok(row.try_get("", "value")?)
}

fn validate_admin_url(forum: Option<String>, moderation: Option<String>) -> TestResult<String> {
    forum
        .or(moderation)
        .filter(|url| url.starts_with("postgres://") || url.starts_with("postgresql://"))
        .ok_or_else(|| {
            test_error(format!(
                "{FORUM_DATABASE_ENV} or {MODERATION_DATABASE_ENV} must name an explicitly disposable PostgreSQL admin database"
            ))
        })
}

fn test_error(message: impl Into<String>) -> Box<dyn Error + Send + Sync> {
    std::io::Error::other(message.into()).into()
}
