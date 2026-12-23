use sea_orm::Database;
use sea_orm_migration::SchemaManager;
use std::sync::{Arc, Mutex};

use super::*;
use crate::entities::{WorkflowStatus, workflow};

async fn fixture() -> (DatabaseConnection, Uuid, Uuid) {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    for migration in crate::migrations::migrations() {
        migration.up(&SchemaManager::new(&db)).await.unwrap();
    }
    let now = Utc::now().fixed_offset();
    let tenant = Uuid::new_v4();
    let workflow_id = Uuid::new_v4();
    workflow::ActiveModel {
        id: Set(workflow_id),
        tenant_id: Set(tenant),
        name: Set("Delayed review".into()),
        description: Set(None),
        status: Set(WorkflowStatus::Active),
        trigger_config: Set(json!({"type":"manual"})),
        created_by: Set(None),
        created_at: Set(now),
        updated_at: Set(now),
        failure_count: Set(0),
        auto_disabled_at: Set(None),
        webhook_slug: Set(None),
        webhook_secret: Set(None),
    }
    .insert(&db)
    .await
    .unwrap();
    (db, tenant, workflow_id)
}

fn step(workflow_id: Uuid, step_type: StepType, config: Value) -> WorkflowStep {
    WorkflowStep {
        id: Uuid::new_v4(),
        workflow_id,
        position: 1,
        step_type,
        config,
        on_error: OnError::Stop,
        timeout_ms: None,
    }
}

async fn make_due(db: &DatabaseConnection, id: Uuid) {
    let due = Utc::now().fixed_offset() - Duration::seconds(1);
    assert_eq!(
        cursor::Entity::update_many()
            .col_expr(cursor::Column::DueAt, Expr::value(due))
            .filter(cursor::Column::ExecutionId.eq(id))
            .exec(db)
            .await
            .unwrap()
            .rows_affected,
        1
    );
}

async fn execution(db: &DatabaseConnection, id: Uuid) -> execution::Model {
    execution::Entity::find_by_id(id)
        .one(db)
        .await
        .unwrap()
        .unwrap()
}

#[derive(Clone, Default)]
struct Trace(Arc<Mutex<Vec<(Uuid, String)>>>);

#[async_trait::async_trait]
impl crate::steps::WorkflowStep for Trace {
    fn step_type(&self) -> &'static str {
        "action"
    }

    async fn execute(&self, config: &Value, mut ctx: StepContext) -> WorkflowResult<StepOutput> {
        let mut calls = self.0.lock().unwrap();
        calls.push((ctx.tenant_id.unwrap(), ctx.effect_key.clone().unwrap()));
        if config["fail"] == true {
            return Err(WorkflowError::StepFailed("safe failure".into()));
        }
        ctx.set("last", config["name"].clone());
        Ok(StepOutput::continue_with(ctx, json!(calls.len())))
    }
}

#[tokio::test]
async fn scenario_admission_rechecks_selected_revision_and_status_before_effects() {
    let (db, tenant, workflow_id) = fixture().await;
    let selected = workflow::Entity::find_by_id(workflow_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let calls = Trace::default();
    let mut engine = WorkflowEngine::new(db.clone());
    engine.register_step(calls.clone());
    let action = step(
        workflow_id,
        StepType::Action,
        json!({"name":"must-not-dispatch"}),
    );
    // Model a secret or step edit committed after trigger selection while still active.
    workflow::Entity::update_many()
        .col_expr(
            workflow::Column::UpdatedAt,
            Expr::value(selected.updated_at + Duration::microseconds(1)),
        )
        .filter(workflow::Column::Id.eq(workflow_id))
        .exec(&db)
        .await
        .unwrap();
    for force in [false, true] {
        assert!(matches!(
            engine
                .execute_with_origin(
                    workflow_id,
                    tenant,
                    None,
                    vec![action.clone()],
                    json!({}),
                    WorkflowEventOrigin::default(),
                    ScenarioAdmission::selected(&selected, force),
                )
                .await,
            Err(WorkflowError::NotActive(_))
        ));
    }
    workflow::Entity::update_many()
        .col_expr(
            workflow::Column::UpdatedAt,
            Expr::value(selected.updated_at + Duration::microseconds(2)),
        )
        .col_expr(
            workflow::Column::Status,
            Expr::value(WorkflowStatus::Paused.to_string()),
        )
        .filter(workflow::Column::Id.eq(workflow_id))
        .exec(&db)
        .await
        .unwrap();
    assert!(matches!(
        engine
            .execute(workflow_id, tenant, None, vec![action.clone()], json!({}))
            .await,
        Err(WorkflowError::NotActive(_))
    ));
    assert!(calls.0.lock().unwrap().is_empty());
    assert!(execution::Entity::find().all(&db).await.unwrap().is_empty());
    assert!(cursor::Entity::find().all(&db).await.unwrap().is_empty());

    let paused = workflow::Entity::find_by_id(workflow_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let admitted = engine
        .execute_with_origin(
            workflow_id,
            tenant,
            None,
            vec![action],
            json!({}),
            WorkflowEventOrigin::default(),
            ScenarioAdmission::selected(&paused, true),
        )
        .await
        .unwrap();
    assert_eq!(
        execution(&db, admitted).await.status,
        ExecutionStatus::Completed
    );
    assert_eq!(calls.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn restart_uses_the_admitted_plan_and_one_timer_winner() {
    let (db, tenant, workflow) = fixture().await;
    let event = Uuid::new_v4();
    let calls = Trace::default();
    let mut engine = WorkflowEngine::new(db.clone());
    engine.register_step(calls.clone());
    let before = step(workflow, StepType::Action, json!({"name":"before"}));
    let timer = step(workflow, StepType::Delay, json!({"duration_seconds":86400}));
    let after = step(workflow, StepType::Action, json!({"name":"after"}));
    let run = engine
        .execute(
            workflow,
            tenant,
            Some(event),
            vec![before.clone(), timer, after.clone()],
            json!({}),
        )
        .await
        .unwrap();
    assert_eq!(execution(&db, run).await.context["last"], "before");
    assert_eq!(
        engine
            .execute(workflow, tenant, Some(event), Vec::new(), Value::Null)
            .await
            .unwrap(),
        run
    );
    assert!(
        super::super::unconfirmed_executions_for_tenant(&db, tenant, 20)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(engine.recover_due(tenant, 10).await.unwrap(), 0);
    assert!(
        crate::migrations::migrations()
            .pop()
            .unwrap()
            .down(&SchemaManager::new(&db))
            .await
            .is_err()
    );
    drop(engine);

    make_due(&db, run).await;
    assert_eq!(
        WorkflowEngine::due_tenants(&db, 10).await.unwrap(),
        vec![tenant]
    );
    let mut first = WorkflowEngine::new(db.clone());
    let mut second = WorkflowEngine::new(db.clone());
    first.register_step(calls.clone());
    second.register_step(calls.clone());
    let (left, right) = tokio::join!(
        first.recover_due(tenant, 10),
        second.recover_due(tenant, 10)
    );
    assert!(left.is_ok() && right.is_ok());
    assert_eq!(first.recover_due(tenant, 10).await.unwrap(), 0);
    let result = execution(&db, run).await;
    assert_eq!(result.status, ExecutionStatus::Completed);
    assert_eq!(result.context["last"], "after");
    assert_eq!(
        *calls.0.lock().unwrap(),
        vec![
            (tenant, effect_key(tenant, run, before.id)),
            (tenant, effect_key(tenant, run, after.id)),
        ]
    );
}

#[tokio::test]
async fn signal_requires_the_current_tenant_step_and_name_and_cannot_win_twice() {
    let (db, tenant, workflow) = fixture().await;
    let engine = WorkflowEngine::new(db.clone());
    let wait = step(
        workflow,
        StepType::WaitForSignal,
        json!({"signal":"review.done"}),
    );
    let next = step(workflow, StepType::WaitForSignal, wait.config.clone());
    let run = engine
        .execute(
            workflow,
            tenant,
            None,
            vec![wait.clone(), next.clone()],
            json!({"private":true}),
        )
        .await
        .unwrap();
    let info = engine.pending_wait(tenant, run).await.unwrap().unwrap();
    assert_eq!(info["signal"], "review.done");
    assert!(!info.to_string().contains("private"));
    assert!(
        engine
            .pending_wait(Uuid::new_v4(), run)
            .await
            .unwrap()
            .is_none()
    );
    for (tenant, step, name) in [
        (Uuid::new_v4(), wait.id, "review.done"),
        (tenant, next.id, "review.done"),
        (tenant, wait.id, "wrong"),
    ] {
        assert!(
            !engine
                .signal(tenant, run, step, name, Value::Null)
                .await
                .unwrap()
        );
    }
    let restart = WorkflowEngine::new(db.clone());
    let (a, b) = tokio::join!(
        engine.signal(tenant, run, wait.id, "review.done", json!(1)),
        restart.signal(tenant, run, wait.id, "review.done", json!(2)),
    );
    let first = a.unwrap();
    assert_ne!(first, b.unwrap());
    assert_eq!(
        execution(&db, run).await.context["signal"]["payload"],
        if first { 1 } else { 2 }
    );
    assert!(
        !restart
            .signal(tenant, run, wait.id, "review.done", json!(3))
            .await
            .unwrap()
    );
    let (signal, cancel) = tokio::join!(
        engine.signal(tenant, run, next.id, "review.done", json!(4)),
        restart.cancel(tenant, run),
    );
    let delivered = signal.unwrap();
    assert_ne!(delivered, cancel.unwrap());
    assert_eq!(
        execution(&db, run).await.status,
        if delivered {
            ExecutionStatus::Completed
        } else {
            ExecutionStatus::Cancelled
        }
    );
}

#[tokio::test]
async fn expired_signal_is_rejected_before_the_sweeper_arrives() {
    let (db, tenant, workflow) = fixture().await;
    let engine = WorkflowEngine::new(db.clone());
    let mut wait = step(workflow, StepType::WaitForSignal, json!({"signal":"ok"}));
    wait.timeout_ms = Some(60_000);
    let run = engine
        .execute(workflow, tenant, None, vec![wait.clone()], Value::Null)
        .await
        .unwrap();
    make_due(&db, run).await;
    assert!(
        !engine
            .signal(tenant, run, wait.id, "ok", Value::Null)
            .await
            .unwrap()
    );
    assert_eq!(engine.recover_due(tenant, 10).await.unwrap(), 1);
    assert_eq!(execution(&db, run).await.status, ExecutionStatus::TimedOut);
}

#[tokio::test]
async fn author_withdrawal_backoff_cannot_extend_an_expired_signal_deadline() {
    use sea_orm::ConnectionTrait;
    let (db, tenant, workflow) = fixture().await;
    crate::scenario::enable_test_author(&db, tenant).await;
    let extensions = crate::scenario::test_extensions();
    let engine = WorkflowEngine::new(db.clone()).with_extensions(&extensions);
    let mut wait = step(workflow, StepType::WaitForSignal, json!({"signal":"ok"}));
    wait.timeout_ms = Some(60_000);
    let run = engine
        .execute(workflow, tenant, None, vec![wait.clone()], Value::Null)
        .await
        .unwrap();
    make_due(&db, run).await;
    let expired = engine.pending_wait(tenant, run).await.unwrap().unwrap()["wake_at"].clone();
    db.execute_unprepared("UPDATE tenant_modules SET enabled=0 WHERE module_slug='test-author'")
        .await
        .unwrap();
    assert_eq!(engine.recover_due(tenant, 10).await.unwrap(), 0);
    let cursor = load_cursor(&db, tenant, run).await.unwrap().unwrap();
    assert!(cursor.due_at.unwrap() > Utc::now());
    assert_eq!(
        engine.pending_wait(tenant, run).await.unwrap().unwrap()["wake_at"],
        expired
    );
    db.execute_unprepared("UPDATE tenant_modules SET enabled=1 WHERE module_slug='test-author'")
        .await
        .unwrap();
    let restarted = WorkflowEngine::new(db.clone()).with_extensions(&extensions);
    assert!(
        !restarted
            .signal(tenant, run, wait.id, "ok", json!(true))
            .await
            .unwrap()
    );
    make_due(&db, run).await;
    assert_eq!(restarted.recover_due(tenant, 10).await.unwrap(), 1);
    assert_eq!(execution(&db, run).await.status, ExecutionStatus::TimedOut);
}

#[tokio::test]
async fn retry_count_and_backoff_survive_restart() {
    let (db, tenant, workflow) = fixture().await;
    let mut engine = WorkflowEngine::new(db.clone());
    let calls = Trace::default();
    engine.register_step(calls.clone());
    let mut action = step(
        workflow,
        StepType::Action,
        json!({"fail":true, "max_retries":1,"retry_base_ms":60_000}),
    );
    action.on_error = OnError::Retry;
    let id = engine
        .execute(workflow, tenant, None, vec![action], json!({}))
        .await
        .unwrap();
    assert_eq!(
        engine.pending_wait(tenant, id).await.unwrap().unwrap()["phase"],
        "retry"
    );
    assert_eq!(engine.recover_due(tenant, 10).await.unwrap(), 0);
    let mut restarted = WorkflowEngine::new(db.clone());
    restarted.register_step(calls.clone());
    make_due(&db, id).await;
    assert_eq!(restarted.recover_due(tenant, 10).await.unwrap(), 1);
    assert_eq!(execution(&db, id).await.status, ExecutionStatus::Failed);
    let recorded = calls.0.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0], recorded[1]);
}

#[test]
fn malformed_waits_and_unbounded_retry_parameters_are_rejected() {
    let workflow = Uuid::new_v4();
    for config in [
        json!({"duration_seconds":i64::MAX}),
        json!({"delay_ms":-1}),
        json!({"delay_ms":0,"duration_seconds":1}),
    ] {
        assert!(validate_wait(&step(workflow, StepType::Delay, config)).is_err());
    }
    assert!(
        validate_wait(&step(
            workflow,
            StepType::WaitForSignal,
            json!({"signal":"*"})
        ))
        .is_err()
    );
    let mut action = step(workflow, StepType::Action, json!({"max_retries":11}));
    action.on_error = OnError::Retry;
    assert!(retry_policy(&action).is_err());
}

#[tokio::test]
async fn missing_later_provider_cannot_be_skipped_after_an_earlier_effect() {
    let (db, tenant, workflow) = fixture().await;
    let mut engine = WorkflowEngine::new(db.clone());
    let calls = Trace::default();
    engine.register_step(calls.clone());
    engine.steps.remove("notify");
    let mut missing = step(workflow, StepType::Notify, json!({}));
    missing.on_error = OnError::Skip;
    let result = engine
        .execute(
            workflow,
            tenant,
            None,
            vec![step(workflow, StepType::Action, json!({})), missing],
            Value::Null,
        )
        .await;
    assert!(matches!(result, Err(WorkflowError::UnknownStepType(kind)) if kind == "notify"));
    assert!(calls.0.lock().unwrap().is_empty());
    assert!(execution::Entity::find().one(&db).await.unwrap().is_none());
}

struct LostResponse(Arc<tokio::sync::Notify>);

#[async_trait::async_trait]
impl crate::steps::WorkflowStep for LostResponse {
    fn step_type(&self) -> &'static str {
        "http"
    }

    async fn execute(&self, _: &Value, _: StepContext) -> WorkflowResult<StepOutput> {
        self.0.notify_one();
        std::future::pending().await
    }
}

#[tokio::test]
async fn interrupted_external_step_never_reissues_and_fences_the_stale_owner() {
    let (db, tenant, workflow) = fixture().await;
    let mut engine = WorkflowEngine::new(db.clone());
    let sent = Arc::new(tokio::sync::Notify::new());
    engine.register_step(LostResponse(sent.clone()));
    let event = Uuid::new_v4();
    let mut http = step(workflow, StepType::Http, json!({"retry_base_ms":0}));
    http.on_error = OnError::Retry;
    tokio::select! {
        () = sent.notified() => {}
        result = engine.execute(workflow,tenant,Some(event),vec![http.clone()],Value::Null) =>
            panic!("external attempt unexpectedly returned: {result:?}"),
        () = tokio::time::sleep(std::time::Duration::from_secs(10)) => panic!("attempt not dispatched"),
    }
    let id = execution::Entity::find()
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .id;
    let mut stale = Run::load(&db, tenant, id).await.unwrap().unwrap();
    assert!(!engine.cancel(tenant, id).await.unwrap());
    make_due(&db, id).await;
    let restarted = WorkflowEngine::new(db.clone());
    assert!(matches!(restarted.recover_due(tenant,10).await,
        Err(WorkflowError::ExecutionOutcomeUncertain(run)) if run == id));
    assert!(stale.claim(&db).await.unwrap().is_none());
    assert_eq!(
        execution(&db, id).await.status,
        ExecutionStatus::ReconciliationRequired
    );
    assert_eq!(restarted.recover_due(tenant, 10).await.unwrap(), 0);
    assert!(
        matches!(restarted.execute(workflow,tenant,Some(event),vec![http], Value::Null).await,
        Err(WorkflowError::ExecutionOutcomeUncertain(run)) if run == id)
    );
    let receipts = receipt::Entity::find().all(&db).await.unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(
        receipts[0].status,
        StepExecutionStatus::ReconciliationRequired
    );
    let actor = Uuid::new_v4();
    let evidence = "OPS-123 confirms worker shutdown and refund from destination";
    assert_eq!(
        restarted.execution_review(tenant, id).await.unwrap(),
        Some(json!({"pending":true}))
    );
    assert!(
        !restarted
            .close_interrupted(Uuid::new_v4(), id, actor, evidence, true)
            .await
            .unwrap()
    );
    assert!(
        restarted
            .close_interrupted(tenant, id, actor, evidence, false)
            .await
            .is_err()
    );
    assert!(
        restarted
            .close_interrupted(tenant, id, actor, "short", true)
            .await
            .is_err()
    );
    assert!(
        restarted
            .close_interrupted(tenant, id, actor, evidence, true)
            .await
            .unwrap()
    );
    assert!(
        !restarted
            .close_interrupted(tenant, id, Uuid::new_v4(), evidence, true)
            .await
            .unwrap()
    );
    assert_eq!(execution(&db, id).await.status, ExecutionStatus::Failed);
    let review = restarted
        .execution_review(tenant, id)
        .await
        .unwrap()
        .unwrap();
    let migration = crate::migrations::migrations().pop().unwrap();
    let error = migration.down(&SchemaManager::new(&db)).await.unwrap_err();
    assert!(
        error.to_string().contains("retain review records"),
        "{error}"
    );
    assert_eq!(review["actor_id"], json!(actor));
    assert!(review.get("evidence").is_none());
    assert_eq!(
        load_cursor(&db, tenant, id)
            .await
            .unwrap()
            .unwrap()
            .progress["review"]["evidence"],
        evidence
    );
    assert_eq!(receipt::Entity::find().all(&db).await.unwrap(), receipts);
}

#[tokio::test]
async fn overdue_tenant_pages_skip_earlier_unprocessed_tenants_without_duplicates() {
    let (db, tenant, workflow) = fixture().await;
    let engine = WorkflowEngine::new(db.clone());
    let other = Uuid::new_v4();
    let other_workflow = Uuid::new_v4();
    let mut owner = workflow::ActiveModel::from(
        workflow::Entity::find_by_id(workflow)
            .one(&db)
            .await
            .unwrap()
            .unwrap(),
    );
    owner.id = Set(other_workflow);
    owner.tenant_id = Set(other);
    owner.insert(&db).await.unwrap();
    for (tenant, workflow) in [
        (tenant, workflow),
        (other, other_workflow),
        (tenant, workflow),
    ] {
        let id = engine
            .execute(
                workflow,
                tenant,
                None,
                vec![step(workflow, StepType::Delay, json!({"delay_ms":60000}))],
                Value::Null,
            )
            .await
            .unwrap();
        make_due(&db, id).await;
    }
    let mut expected = vec![tenant, other];
    expected.sort();
    assert!(
        WorkflowEngine::due_tenants_after(&db, None, 0)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        WorkflowEngine::due_tenants(&db, 1).await.unwrap(),
        expected[..1]
    );
    assert_eq!(
        WorkflowEngine::due_tenants_after(&db, Some(expected[0]), 1)
            .await
            .unwrap(),
        expected[1..]
    );
    assert!(
        WorkflowEngine::due_tenants_after(&db, Some(expected[1]), 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn scheduler_resumes_overdue_work_and_preserves_a_revoked_author() {
    use sea_orm::ConnectionTrait;
    let (db, tenant, workflow) = fixture().await;
    crate::scenario::enable_test_author(&db, tenant).await;
    let extensions = crate::scenario::test_extensions();
    let engine = WorkflowEngine::new(db.clone()).with_extensions(&extensions);
    let id = engine
        .execute(
            workflow,
            tenant,
            None,
            vec![step(
                workflow,
                StepType::Delay,
                json!({"duration_seconds": 86400}),
            )],
            json!({}),
        )
        .await
        .unwrap();
    make_due(&db, id).await;
    db.execute_unprepared("UPDATE tenant_modules SET enabled=0 WHERE module_slug='test-author'")
        .await
        .unwrap();
    assert_eq!(engine.recover_due(tenant, 10).await.unwrap(), 0);
    assert_eq!(execution(&db, id).await.status, ExecutionStatus::Running);
    db.execute_unprepared("UPDATE tenant_modules SET enabled=1 WHERE module_slug='test-author'")
        .await
        .unwrap();
    make_due(&db, id).await;
    let (stop, rx) = tokio::sync::watch::channel(false);
    use rustok_runtime::{HostRuntimeContext, ModuleWorkRegistration, ModuleWorkScheduler};
    let scheduler = ModuleWorkScheduler::new();
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(Arc::new(extensions))
        .with_shared_value(rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_core::events::MemoryTransport::new(),
        )));
    super::super::WorkflowWorkRegistration
        .register(&host, &scheduler)
        .await
        .unwrap();
    let worker = tokio::spawn(async move {
        scheduler
            .run_until_stopped(rx, std::time::Duration::from_millis(10))
            .await;
    });
    tokio::time::timeout(std::time::Duration::from_secs(4), async {
        while execution(&db, id).await.status == ExecutionStatus::Running {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    stop.send(true).unwrap();
    worker.await.unwrap();
    assert_eq!(execution(&db, id).await.status, ExecutionStatus::Completed);
    assert!(
        crate::services::unconfirmed_executions_for_tenant(&db, tenant, 100)
            .await
            .unwrap()
            .is_empty()
    );
}

/// Run with WORKFLOW_TEST_POSTGRES_URL pointing at a disposable PostgreSQL
/// database. Each invocation creates its own schema and worker processes.
#[tokio::test]
#[ignore = "requires PostgreSQL"]
async fn postgres_upgrade_and_process_recovery() {
    use sea_orm::{ConnectOptions, ConnectionTrait};
    use std::process::Command;
    let url = std::env::var("WORKFLOW_TEST_POSTGRES_URL").unwrap();
    let worker = std::env::var("WORKFLOW_TEST_WORKER").ok();
    let tenant = worker
        .as_deref()
        .map(|id| Uuid::parse_str(id).unwrap())
        .unwrap_or_else(Uuid::new_v4);
    let schema = format!("workflow_test_{}", tenant.simple());
    let mut opts = ConnectOptions::new(url.clone());
    opts.set_schema_search_path(&schema);
    if worker.is_some() {
        let db = Database::connect(opts).await.unwrap();
        let mut engine = WorkflowEngine::new(db.clone());
        if let Ok(workflow) = std::env::var("WORKFLOW_TEST_INTERRUPT") {
            let workflow = Uuid::parse_str(&workflow).unwrap();
            let sent = Arc::new(tokio::sync::Notify::new());
            engine.register_step(LostResponse(sent.clone()));
            tokio::select! {
                () = sent.notified() => std::process::exit(73),
                result = engine.execute(workflow,tenant,None,vec![step(workflow,StepType::Http,json!({}))],json!({})) => panic!("unexpected result {result:?}"),
                () = tokio::time::sleep(std::time::Duration::from_secs(10)) => panic!("dispatch timed out"),
            }
        }
        db.execute_unprepared("INSERT INTO ready DEFAULT VALUES")
            .await
            .unwrap();
        for _ in 0..500 {
            if db
                .query_one_raw(sea_orm::Statement::from_string(
                    sea_orm::DbBackend::Postgres,
                    "SELECT 1 FROM ready OFFSET 2",
                ))
                .await
                .unwrap()
                .is_some()
            {
                match engine.recover_due(tenant, 100).await {
                    Ok(_) => (),
                    Err(WorkflowError::ExecutionOutcomeUncertain(run)) => assert_eq!(
                        run.to_string(),
                        std::env::var("WORKFLOW_TEST_UNCERTAIN").unwrap()
                    ),
                    Err(error) => panic!("recovery failed: {error}"),
                }
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("worker barrier timed out");
    }
    let owner = Database::connect(url).await.unwrap();
    owner
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();
    let db = Database::connect(opts).await.unwrap();
    let manager = SchemaManager::new(&db);
    let mut migrations = crate::migrations::migrations();
    let upgrade = migrations.pop().unwrap();
    for migration in migrations {
        migration.up(&manager).await.unwrap();
    }
    let id = Uuid::new_v4();
    let now = Utc::now().fixed_offset();
    let original = workflow::ActiveModel {
        id: Set(id),
        tenant_id: Set(tenant),
        name: Set("Upgrade".into()),
        description: Set(None),
        status: Set(WorkflowStatus::Active),
        trigger_config: Set(json!({"type":"manual"})),
        created_by: Set(None),
        created_at: Set(now),
        updated_at: Set(now),
        failure_count: Set(0),
        auto_disabled_at: Set(None),
        webhook_slug: Set(None),
        webhook_secret: Set(None),
    }
    .insert(&db)
    .await
    .unwrap();
    let old = execution::ActiveModel {
        id: Set(Uuid::new_v4()),
        workflow_id: Set(id),
        tenant_id: Set(tenant),
        trigger_event_id: Set(Some(Uuid::new_v4())),
        status: Set(ExecutionStatus::Completed),
        context: Set(json!({"before_upgrade":true})),
        error: Set(None),
        started_at: Set(now),
        completed_at: Set(Some(now)),
    }
    .insert(&db)
    .await
    .unwrap();
    upgrade.up(&manager).await.unwrap();
    assert_eq!(execution(&db, old.id).await, old);
    assert_eq!(
        workflow::Entity::find_by_id(id).one(&db).await.unwrap(),
        Some(original)
    );
    upgrade.down(&manager).await.unwrap();
    upgrade.up(&manager).await.unwrap();
    db.execute_unprepared("CREATE TABLE ready (id serial PRIMARY KEY)")
        .await
        .unwrap();
    let engine = WorkflowEngine::new(db.clone());
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args(["--ignored", "postgres_upgrade_and_process_recovery"])
        .env("WORKFLOW_TEST_WORKER", tenant.to_string());
    let interrupted = child
        .env("WORKFLOW_TEST_INTERRUPT", id.to_string())
        .status()
        .unwrap();
    assert_eq!(interrupted.code(), Some(73));
    let lost = execution::Entity::find()
        .filter(execution::Column::Status.eq(ExecutionStatus::Running))
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .id;
    make_due(&db, lost).await;
    let mut ids = Vec::new();
    for _ in 0..24 {
        let run = engine
            .execute(
                id,
                tenant,
                None,
                vec![step(id, StepType::Delay, json!({"delay_ms":60000}))],
                json!({}),
            )
            .await
            .unwrap();
        make_due(&db, run).await;
        ids.push(run);
    }
    assert!(
        upgrade
            .down(&manager)
            .await
            .unwrap_err()
            .to_string()
            .contains("retain review records")
    );
    drop(engine);
    child
        .env_remove("WORKFLOW_TEST_INTERRUPT")
        .env("WORKFLOW_TEST_UNCERTAIN", lost.to_string());
    let workers: Vec<_> = (0..3).map(|_| child.spawn().unwrap()).collect();
    for mut worker in workers {
        assert!(worker.wait().unwrap().success());
    }
    for run in ids {
        assert_eq!(execution(&db, run).await.status, ExecutionStatus::Completed);
        let row = load_cursor(&db, tenant, run).await.unwrap().unwrap();
        assert!(!row.active);
        assert_eq!(row.generation, 2);
    }
    assert_eq!(
        execution(&db, lost).await.status,
        ExecutionStatus::ReconciliationRequired
    );
    assert_eq!(receipt::Entity::find().all(&db).await.unwrap().len(), 25);
    assert!(
        upgrade
            .down(&manager)
            .await
            .unwrap_err()
            .to_string()
            .contains("retain review records")
    );
    let engine = WorkflowEngine::new(db.clone());
    assert!(
        engine
            .close_interrupted(
                tenant,
                lost,
                Uuid::new_v4(),
                "Verified worker termination and recipient state in test",
                true
            )
            .await
            .unwrap()
    );
    assert!(
        upgrade
            .down(&manager)
            .await
            .unwrap_err()
            .to_string()
            .contains("retain review records")
    );
    assert_eq!(engine.recover_due(tenant, 100).await.unwrap(), 0);
    owner
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
}
