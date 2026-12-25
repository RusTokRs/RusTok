use std::{collections::HashSet, sync::Mutex};

use sea_orm::{ConnectionTrait, Database, DatabaseConnection, Statement};
use sea_orm_migration::SchemaManager;

use super::*;
use crate::{WorkflowService, entities::ExecutionStatus};

#[derive(Default, Clone)]
struct Log(Arc<Mutex<Vec<Call>>>);

#[derive(Clone)]
struct Call {
    key: &'static str,
    input: u32,
    effect: String,
    actor: PortActor,
    tenant: Uuid,
}

struct Record<const UNDO: bool>(Log);

#[async_trait]
impl<const UNDO: bool> Activity for Record<UNDO> {
    const MODULE: &'static str = "order";
    const KEY: &'static str = if UNDO { "undo" } else { "record" };
    const REVISION: u32 = 2;
    type Input = u32;
    type Output = u32;

    async fn execute(&self, ctx: ActivityContext<'_>, input: u32) -> Result<u32, ActivityError> {
        self.0.0.lock().unwrap().push(Call {
            key: Self::KEY,
            input,
            effect: ctx.effect_key.to_owned(),
            actor: ctx.actor,
            tenant: ctx.tenant_id,
        });
        match (UNDO, input) {
            (false, 12) => Err(ActivityError::Rejected("refused".into())),
            (false, 42) | (true, 102) => Err(ActivityError::Uncertain("lost response".into())),
            _ => Ok(input + 1),
        }
    }
}

struct Reservation;

impl Process for Reservation {
    const KEY: &'static str = "order.reserve";
    const REVISION: u32 = 1;
    type Input = u32;
    type Output = u32;

    fn plan(start: ProcessPlan<u32>) -> ProcessPlan<u32> {
        start
            .compensated::<Record<false>, Record<true>>()
            .compensated::<Record<false>, Record<true>>()
            .activity::<Record<false>>()
    }
}

struct AwaitApproval<const REVISION: u32>;

impl<const REVISION: u32> Process for AwaitApproval<REVISION> {
    const KEY: &'static str = Reservation::KEY;
    const REVISION: u32 = REVISION;
    type Input = u32;
    type Output = u32;

    fn plan(start: ProcessPlan<u32>) -> ProcessPlan<u32> {
        start
            .compensated::<Record<false>, Record<true>>()
            .wait_for_signal("approved", None)
            .activity::<Record<false>>()
    }
}

async fn fixture() -> (DatabaseConnection, ActivityRegistry, AuthContext, Log) {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    for migration in crate::migrations::migrations() {
        migration.up(&SchemaManager::new(&db)).await.unwrap();
    }
    let auth = AuthContext {
        tenant_id: Uuid::new_v4(),
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        grant_type: "direct".into(),
        client_id: None,
        permissions: vec![Permission::WORKFLOWS_EXECUTE],
        scopes: Vec::new(),
    };
    db.execute_unprepared(
        "CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id text, module_slug text, enabled integer)",
    )
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO tenant_modules (tenant_id, module_slug, enabled) VALUES (?1, 'workflow', 1), (?1, 'order', 1)",
        [auth.tenant_id.to_string().into()],
    ))
    .await
    .unwrap();
    let log = Log::default();
    let mut registry = ActivityRegistry::default();
    registry.register(Record::<false>(log.clone())).unwrap();
    registry.register(Record::<true>(log.clone())).unwrap();
    (db, registry, auth, log)
}

#[tokio::test]
async fn successful_replay_preserves_identity_and_rejects_changed_plan_or_command() {
    let (db, registry, auth, log) = fixture().await;
    let mut extensions = ModuleRuntimeExtensions::default();
    assert!(ActivityRegistry::contribute(&mut extensions, Record::<false>(log.clone())).is_err());
    extensions.insert(registry);
    let engine = process_port(db.clone(), &extensions);
    let command = Uuid::new_v4();
    let id = engine
        .start_process::<Reservation>(&auth, command, 1)
        .await
        .unwrap();
    let run = WorkflowService::new(db)
        .get_execution(auth.tenant_id, id)
        .await
        .unwrap();
    assert_eq!(run.status, ExecutionStatus::Completed);
    assert_eq!(run.context["process_value"], 4);
    assert_eq!(
        engine
            .start_process::<Reservation>(&auth, command, 1)
            .await
            .unwrap(),
        id
    );
    assert!(
        engine
            .start_process::<Reservation>(&auth, command, 2)
            .await
            .is_err()
    );
    assert!(
        engine
            .start_process::<AwaitApproval<1>>(&auth, Uuid::new_v4(), 1)
            .await
            .is_err()
    );
    let mut other = auth.clone();
    other.user_id = Uuid::new_v4();
    assert!(
        engine
            .start_process::<Reservation>(&other, command, 1)
            .await
            .is_err()
    );
    assert_eq!(log.0.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn rejection_undoes_only_confirmed_work_in_reverse_using_each_original_receipt() {
    let (db, registry, auth, log) = fixture().await;
    let engine = WorkflowEngine::new(db.clone()).with_activities(registry);
    let id = engine
        .start_process::<Reservation>(&auth, Uuid::new_v4(), 10)
        .await
        .unwrap();
    let run = WorkflowService::new(db)
        .get_execution(auth.tenant_id, id)
        .await
        .unwrap();
    assert_eq!(run.status, ExecutionStatus::Failed);
    assert_eq!(run.step_executions.len(), 5);
    let calls = log.0.lock().unwrap();
    assert_eq!(
        calls.iter().map(|c| (c.key, c.input)).collect::<Vec<_>>(),
        [
            ("record", 10),
            ("record", 11),
            ("record", 12),
            ("undo", 12),
            ("undo", 11)
        ]
    );
    assert!(
        calls
            .iter()
            .all(|c| c.actor == auth.port_actor() && c.tenant == auth.tenant_id)
    );
    assert_eq!(
        calls
            .iter()
            .map(|c| &c.effect)
            .collect::<HashSet<_>>()
            .len(),
        5
    );
}

#[tokio::test]
async fn ambiguous_effect_neither_compensates_nor_retries() {
    let (db, registry, auth, log) = fixture().await;
    let engine = WorkflowEngine::new(db.clone()).with_activities(registry);
    let command = Uuid::new_v4();
    for _ in 0..2 {
        let result = engine
            .start_process::<Reservation>(&auth, command, 40)
            .await;
        let Err(WorkflowError::ExecutionOutcomeUncertain(id)) = result else {
            panic!("expected unresolved receipt: {result:?}");
        };
        let run = WorkflowService::new(db.clone())
            .get_execution(auth.tenant_id, id)
            .await
            .unwrap();
        assert_eq!(run.status, ExecutionStatus::ReconciliationRequired);
    }
    assert_eq!(log.0.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn missing_binding_or_authority_refuses_the_whole_plan_before_dispatch() {
    let (db, registry, auth, log) = fixture().await;
    let mut missing_undo = ActivityRegistry::default();
    missing_undo.register(Record::<false>(log.clone())).unwrap();
    assert!(
        missing_undo
            .register(Record::<false>(Log::default()))
            .is_err()
    );
    let engine = WorkflowEngine::new(db).with_activities(missing_undo);
    assert!(matches!(
        engine
            .start_process::<Reservation>(&auth, Uuid::new_v4(), 1)
            .await,
        Err(WorkflowError::UnknownStepType(_))
    ));
    let engine = engine.with_activities(registry);
    let mut denied = auth.clone();
    denied.permissions.clear();
    assert!(
        engine
            .start_process::<Reservation>(&denied, Uuid::new_v4(), 1)
            .await
            .is_err()
    );
    denied = auth;
    denied.tenant_id = Uuid::new_v4();
    assert!(matches!(
        engine
            .start_process::<Reservation>(&denied, Uuid::new_v4(), 1)
            .await,
        Err(WorkflowError::NotActive(_))
    ));
    assert!(log.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cancellation_after_restart_uses_pinned_undo_and_original_actor() {
    let (db, registry, auth, log) = fixture().await;
    let id = WorkflowEngine::new(db.clone())
        .with_activities(registry.clone())
        .start_process::<AwaitApproval<2>>(&auth, Uuid::new_v4(), 1)
        .await
        .unwrap();
    let restarted = WorkflowEngine::new(db.clone()).with_activities(registry);
    assert!(!restarted.cancel(Uuid::new_v4(), id).await.unwrap());
    assert!(restarted.cancel(auth.tenant_id, id).await.unwrap());
    assert!(!restarted.cancel(auth.tenant_id, id).await.unwrap());
    let run = WorkflowService::new(db)
        .get_execution(auth.tenant_id, id)
        .await
        .unwrap();
    assert_eq!(run.status, ExecutionStatus::Cancelled);
    let calls = log.0.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].key, "undo");
    assert_eq!(calls[1].input, 2);
    assert_eq!(calls[1].actor, auth.port_actor());
}

#[tokio::test]
async fn provider_withdrawal_disallows_forward_and_reverse_effects_on_resume() {
    let (db, registry, auth, log) = fixture().await;
    let engine = WorkflowEngine::new(db.clone()).with_activities(registry);
    let id = engine
        .start_process::<AwaitApproval<2>>(&auth, Uuid::new_v4(), 1)
        .await
        .unwrap();
    let wait = engine
        .pending_wait(auth.tenant_id, id)
        .await
        .unwrap()
        .unwrap();
    let step_id = serde_json::from_value(wait["step_id"].clone()).unwrap();
    db.execute_unprepared("UPDATE tenant_modules SET enabled = 0 WHERE module_slug = 'order'")
        .await
        .unwrap();
    assert!(
        matches!(engine.signal(auth.tenant_id, id, step_id, "approved", json!(true)).await,
        Err(WorkflowError::ExecutionOutcomeUncertain(run)) if run == id)
    );
    let run = WorkflowService::new(db)
        .get_execution(auth.tenant_id, id)
        .await
        .unwrap();
    assert_eq!(run.status, ExecutionStatus::ReconciliationRequired);
    assert_eq!(log.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn native_signal_does_not_advance_while_workflow_is_disabled() {
    let (db, registry, auth, log) = fixture().await;
    let engine = WorkflowEngine::new(db.clone()).with_activities(registry.clone());
    let id = engine
        .start_process::<AwaitApproval<2>>(&auth, Uuid::new_v4(), 1)
        .await
        .unwrap();
    let wait = engine
        .pending_wait(auth.tenant_id, id)
        .await
        .unwrap()
        .unwrap();
    let step_id = serde_json::from_value(wait["step_id"].clone()).unwrap();
    db.execute_unprepared("UPDATE tenant_modules SET enabled=0 WHERE module_slug='workflow'")
        .await
        .unwrap();
    assert!(
        !engine
            .signal(auth.tenant_id, id, step_id, "approved", json!(true))
            .await
            .unwrap()
    );
    assert_eq!(
        engine
            .pending_wait(auth.tenant_id, id)
            .await
            .unwrap()
            .unwrap(),
        wait
    );
    assert_eq!(log.0.lock().unwrap().len(), 1);
    db.execute_unprepared("UPDATE tenant_modules SET enabled=1 WHERE module_slug='workflow'")
        .await
        .unwrap();
    let restarted = WorkflowEngine::new(db.clone()).with_activities(registry);
    assert!(
        restarted
            .signal(auth.tenant_id, id, step_id, "approved", json!(true))
            .await
            .unwrap()
    );
    let run = WorkflowService::new(db)
        .get_execution(auth.tenant_id, id)
        .await
        .unwrap();
    assert_eq!(run.status, ExecutionStatus::Completed);
    assert_eq!(log.0.lock().unwrap().len(), 2);
}
