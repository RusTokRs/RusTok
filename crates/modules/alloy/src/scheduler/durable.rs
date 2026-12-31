//! Alloy-owned scheduling decisions. The shared runtime drives this bounded
//! poll; a committed cursor, not an in-memory running flag, authorizes dispatch.
use std::{str::FromStr, sync::Arc};

use chrono::{DateTime, Duration, Utc};
use cron::Schedule;
use rustok_api::module_policy::SharedModuleEffectivePolicyReader;
use rustok_runtime::{
    HostRuntimeContext, ModuleWorkError, ModuleWorkPoller, ModuleWorkRegistration,
    ModuleWorkScheduler,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set, TransactionTrait,
    sea_query::Expr,
};
use tokio::sync::{Mutex, watch};
use uuid::Uuid;

use crate::execution_log::storage as log;
use crate::{
    ScriptExecutor, SeaOrmStorage, SharedAlloyRuntime,
    context::{ExecutionContext, ExecutionPhase},
    model::{Script, ScriptStatus, ScriptTrigger},
    storage::{ScriptRegistry, ScriptsColumn, ScriptsEntity},
};

const ALLOY_CRON_WORKER: &str = "alloy_cron";
const PAGE_SIZE: u64 = 64;
const RETENTION_INTERVAL: Duration = Duration::minutes(1);

pub(super) mod cursor {
    use chrono::{DateTime, Utc};
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "alloy_cron_cursors")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub tenant_id: Uuid,
        #[sea_orm(primary_key, auto_increment = false)]
        pub script_id: Uuid,
        pub scheduled_at: DateTime<Utc>,
        pub execution_id: Uuid,
        pub source_revision: i32,
        pub claimed_at: DateTime<Utc>,
        pub completed_at: Option<DateTime<Utc>>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub(crate) struct AlloyWorkRegistration;

#[async_trait::async_trait]
impl ModuleWorkRegistration for AlloyWorkRegistration {
    async fn register(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        if !scheduler.worker_enabled(ALLOY_CRON_WORKER) {
            return Ok(());
        }
        let Some(runtime) = host.shared_get::<SharedAlloyRuntime>() else {
            // The existing host deliberately omits the scripting runtime
            // when no isolated sandbox is configured.
            tracing::warn!("Alloy cron disabled: isolated runtime not available");
            return Ok(());
        };
        let policy = host
            .shared_get::<SharedModuleEffectivePolicyReader>()
            .ok_or_else(|| {
                ModuleWorkError::Handler(
                    "Alloy cron requires effective tenant module policy".into(),
                )
            })?;
        let db = host.db_clone();
        cursor::Entity::find()
            .limit(1)
            .all(&db)
            .await
            .map_err(source)?;
        let executor = ScriptExecutor::new(runtime.0.sandbox.clone(), runtime.0.storage.clone())
            .with_execution_log(runtime.0.execution_log.clone());
        scheduler
            .register_poller(Arc::new(AlloyCronPoller {
                db,
                executor,
                storage: runtime.0.storage.clone(),
                policy,
                state: Mutex::new(PollState {
                    after: None,
                    recovery_after: None,
                    retention_at: Utc::now(),
                }),
            }))
            .await
    }
}

struct PollState {
    after: Option<Uuid>,
    recovery_after: Option<(Uuid, Uuid)>,
    retention_at: DateTime<Utc>,
}

struct AlloyCronPoller {
    db: DatabaseConnection,
    executor: ScriptExecutor<SeaOrmStorage>,
    storage: Arc<SeaOrmStorage>,
    policy: SharedModuleEffectivePolicyReader,
    state: Mutex<PollState>,
}

fn source(error: impl std::fmt::Display) -> ModuleWorkError {
    ModuleWorkError::Source(error.to_string())
}

/// Keep the previous scheduler's coalescing semantics: execute at most the
/// latest recent occurrence, not a backlog of arbitrary remote side effects.
/// A script revision cannot schedule an occurrence before it was selected.
fn due_slot(script: &Script, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let ScriptTrigger::Cron { expression } = &script.trigger else {
        return None;
    };
    if script.status != ScriptStatus::Active || script.tenant_id.is_nil() || script.id.is_nil() {
        return None;
    }
    let schedule = Schedule::from_str(expression).ok()?;
    let from = script.updated_at.max(now - Duration::minutes(1));
    schedule.after(&from).take_while(|slot| *slot <= now).last()
}

impl AlloyCronPoller {
    /// Recovery is independent of the next cron occurrence or current
    /// author/module status. A terminal owner log can close an old fence.
    async fn recover_completed(
        &self,
        state: &mut PollState,
        now: DateTime<Utc>,
    ) -> Result<(), ModuleWorkError> {
        let mut query = cursor::Entity::find()
            .filter(cursor::Column::CompletedAt.is_null())
            .order_by_asc(cursor::Column::ScriptId)
            .order_by_asc(cursor::Column::TenantId)
            .limit(PAGE_SIZE);
        if let Some((script, tenant)) = state.recovery_after {
            query = query.filter(
                Condition::any()
                    .add(cursor::Column::ScriptId.gt(script))
                    .add(
                        Condition::all()
                            .add(cursor::Column::ScriptId.eq(script))
                            .add(cursor::Column::TenantId.gt(tenant)),
                    ),
            );
        }
        let rows = query.all(&self.db).await.map_err(source)?;
        state.recovery_after = if rows.len() == PAGE_SIZE as usize {
            rows.last().map(|row| (row.script_id, row.tenant_id))
        } else {
            None
        };
        for row in rows {
            if has_terminal_log(&self.db, row.tenant_id, row.script_id, row.execution_id)
                .await
                .map_err(source)?
            {
                complete(
                    &self.db,
                    row.tenant_id,
                    row.script_id,
                    row.execution_id,
                    now,
                )
                .await
                .map_err(source)?;
            } else if row.claimed_at < now - Duration::minutes(5) {
                tracing::warn!(execution_id = %row.execution_id, script_id = %row.script_id,
                    "Alloy cron is fenced awaiting completion evidence; will not replay");
            }
        }
        Ok(())
    }

    async fn execute_due(
        &self,
        script: Script,
        stop: &watch::Receiver<bool>,
    ) -> Result<(), ModuleWorkError> {
        let now = Utc::now();
        let Some(slot) = due_slot(&script, now) else {
            return Ok(());
        };
        let enabled = self
            .policy
            .0
            .resolve(script.tenant_id)
            .await
            .map_err(source)?
            .decisions
            .iter()
            .any(|decision| decision.module_slug == "alloy" && decision.enabled);
        if !enabled || *stop.borrow() {
            return Ok(());
        }
        let Some(execution_id) = claim(&self.db, &script, slot, now).await.map_err(source)? else {
            return Ok(());
        };
        let mut ctx = ExecutionContext::new(ExecutionPhase::Scheduled)
            .with_tenant(script.tenant_id.to_string());
        ctx.execution_id = execution_id;
        let _result = self.executor.execute(&script, &ctx, None).await;
        // A returned timeout or failure is still a terminal recorded attempt.
        // If the durable log is absent, keep the fence for reconciliation.
        if has_terminal_log(&self.db, script.tenant_id, script.id, execution_id)
            .await
            .map_err(source)?
        {
            complete(
                &self.db,
                script.tenant_id,
                script.id,
                execution_id,
                Utc::now(),
            )
            .await
            .map_err(source)?;
        } else {
            tracing::error!(%execution_id, script_id = %script.id,
                "Alloy cron execution lacks durable completion evidence");
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl ModuleWorkPoller for AlloyCronPoller {
    fn worker_slug(&self) -> &'static str {
        ALLOY_CRON_WORKER
    }

    async fn poll(&self, stop: &watch::Receiver<bool>) -> Result<(), ModuleWorkError> {
        let mut state = self.state.lock().await;
        if *stop.borrow() {
            return Ok(());
        }
        let now = Utc::now();
        if state.retention_at <= now {
            state.retention_at = now + RETENTION_INTERVAL;
            if let Err(error) = self.recover_completed(&mut state, now).await {
                tracing::error!(%error, "Alloy cron reconciliation sweep failed");
            }
            if let Err(error) = self.storage.purge_expired_evidence(now, 64).await {
                tracing::error!(%error, "Alloy evidence retention sweep failed");
            }
        }
        if *stop.borrow() {
            return Ok(());
        }
        let mut query = ScriptsEntity::find()
            .select_only()
            .column(ScriptsColumn::Id)
            .column(ScriptsColumn::TenantId)
            .filter(ScriptsColumn::Status.eq("active"))
            .filter(ScriptsColumn::TriggerType.eq("cron"))
            .order_by_asc(ScriptsColumn::Id)
            .limit(PAGE_SIZE);
        if let Some(after) = state.after {
            query = query.filter(ScriptsColumn::Id.gt(after));
        }
        let rows: Vec<(Uuid, Uuid)> = query.into_tuple().all(&self.db).await.map_err(source)?;
        state.after = if rows.len() == PAGE_SIZE as usize {
            rows.last().map(|(id, _)| *id)
        } else {
            None
        };
        for (id, tenant) in rows {
            if *stop.borrow() {
                break;
            }
            let script = match self.storage.for_tenant(tenant).get(id).await {
                Ok(script) => script,
                Err(error) => {
                    tracing::warn!(script_id = %id, %error, "Scheduled script unavailable");
                    continue;
                }
            };
            if let Err(error) = self.execute_due(script, stop).await {
                tracing::error!(script_id = %id, %error, "Alloy cron dispatch failed");
            }
        }
        Ok(())
    }

    // Every accepted operation is awaited inside poll. The runtime joins the
    // in-flight poll before drain, never detaching a script execution.
    async fn drain(&self) {}
}

pub(super) async fn has_terminal_log(
    db: &impl ConnectionTrait,
    tenant: Uuid,
    script: Uuid,
    execution: Uuid,
) -> Result<bool, sea_orm::DbErr> {
    Ok(log::Entity::find_by_id(execution)
        .filter(log::Column::TenantId.eq(tenant))
        .filter(log::Column::ScriptId.eq(script))
        .filter(log::Column::Phase.eq("scheduled"))
        .filter(log::Column::Outcome.is_in(["success", "failed", "aborted"]))
        .one(db)
        .await?
        .is_some())
}

async fn complete(
    db: &impl ConnectionTrait,
    tenant: Uuid,
    script: Uuid,
    execution: Uuid,
    now: DateTime<Utc>,
) -> Result<(), sea_orm::DbErr> {
    cursor::Entity::update_many()
        .col_expr(cursor::Column::CompletedAt, Expr::value(now))
        .filter(cursor::Column::TenantId.eq(tenant))
        .filter(cursor::Column::ScriptId.eq(script))
        .filter(cursor::Column::ExecutionId.eq(execution))
        .filter(cursor::Column::CompletedAt.is_null())
        .exec(db)
        .await?;
    Ok(())
}

async fn lock_script(tx: &DatabaseTransaction, script: &Script) -> Result<bool, sea_orm::DbErr> {
    let revision = i32::try_from(script.version)
        .map_err(|_| sea_orm::DbErr::Custom("Invalid Alloy source revision".into()))?;
    let query = ScriptsEntity::find_by_id(script.id)
        .filter(ScriptsColumn::TenantId.eq(script.tenant_id))
        .filter(ScriptsColumn::Version.eq(revision))
        .filter(ScriptsColumn::Status.eq("active"))
        .filter(ScriptsColumn::TriggerType.eq("cron"));
    let current = if tx.get_database_backend() == DatabaseBackend::Sqlite {
        // Acquire SQLite's writer reservation before reading the cursor.
        ScriptsEntity::update_many()
            .col_expr(
                ScriptsColumn::UpdatedAt,
                Expr::col(ScriptsColumn::UpdatedAt),
            )
            .filter(ScriptsColumn::Id.eq(script.id))
            .filter(ScriptsColumn::TenantId.eq(script.tenant_id))
            .exec(tx)
            .await?;
        query.one(tx).await?
    } else {
        query.lock_exclusive().one(tx).await?
    };
    // Comparing decoded timestamps avoids backend-specific precision and
    // text encoding differences, and rejects a deleted/recreated identity.
    Ok(current.is_some_and(|row| {
        row.updated_at == script.updated_at && row.created_at == script.created_at
    }))
}

pub(super) async fn claim(
    db: &DatabaseConnection,
    script: &Script,
    slot: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<Option<Uuid>, sea_orm::DbErr> {
    let tx = db.begin().await?;
    if !lock_script(&tx, script).await? {
        tx.rollback().await?;
        return Ok(None);
    }
    let current = cursor::Entity::find_by_id((script.tenant_id, script.id))
        .one(&tx)
        .await?;
    if let Some(ref prior) = current {
        if prior.completed_at.is_none() {
            if !has_terminal_log(&tx, script.tenant_id, script.id, prior.execution_id).await? {
                // A lost process/response is not proof of no external effect.
                // Do not retry this slot or overlap another execution.
                tx.rollback().await?;
                return Ok(None);
            }
            complete(&tx, script.tenant_id, script.id, prior.execution_id, now).await?;
        }
        if prior.scheduled_at >= slot {
            tx.commit().await?;
            return Ok(None);
        }
    }
    let execution_id = Uuid::new_v4();
    let model = cursor::ActiveModel {
        tenant_id: Set(script.tenant_id),
        script_id: Set(script.id),
        scheduled_at: Set(slot),
        execution_id: Set(execution_id),
        source_revision: Set(script.version as i32),
        claimed_at: Set(now),
        completed_at: Set(None),
    };
    if current.is_some() {
        model.update(&tx).await?;
    } else {
        model.insert(&tx).await?;
    }
    tx.commit().await?;
    Ok(Some(execution_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RhaiWorkspace;
    use sea_orm::Database;
    use sea_orm_migration::SchemaManager;

    async fn fixture() -> (DatabaseConnection, Script) {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for migration in crate::migrations::migrations() {
            migration.up(&SchemaManager::new(&db)).await.unwrap();
        }
        let mut script = Script::new(
            "scheduled",
            RhaiWorkspace::single_source("40 + 2"),
            ScriptTrigger::Cron {
                expression: "* * * * * *".into(),
            },
        );
        script.tenant_id = Uuid::new_v4();
        script.status = ScriptStatus::Active;
        let script = SeaOrmStorage::new(db.clone()).save(script).await.unwrap();
        (db, script)
    }

    #[tokio::test]
    async fn durable_claim_fences_same_slot_and_unresolved_effect_after_restart() {
        let (db, script) = fixture().await;
        let slot = Utc::now();
        let first = claim(&db, &script, slot, slot).await.unwrap().unwrap();
        // A different owner instance sees exactly the same fence.
        assert!(
            claim(&db.clone(), &script, slot, slot)
                .await
                .unwrap()
                .is_none()
        );
        let later = slot + Duration::seconds(1);
        assert!(
            claim(&db.clone(), &script, later, later)
                .await
                .unwrap()
                .is_none()
        );
        // Closing an exact terminal receipt is allowed after a crashed cursor write.
        log::ActiveModel {
            id: Set(first),
            script_id: Set(script.id),
            script_name: Set(script.name.clone()),
            phase: Set("scheduled".into()),
            outcome: Set("success".into()),
            duration_ms: Set(1),
            user_id: Set(None),
            error: Set(None),
            tenant_id: Set(Some(script.tenant_id)),
            source_revision: Set(Some(script.version as i32)),
            source_digest: Set(None),
            policy_digest: Set(None),
            executor: Set(None),
            runtime_abi: Set(None),
            created_at: Set(slot),
        }
        .insert(&db)
        .await
        .unwrap();
        assert!(claim(&db, &script, slot, later).await.unwrap().is_none());
        let second = claim(&db, &script, later, later).await.unwrap().unwrap();
        assert_ne!(first, second);
        // Stale completion cannot clear the new attempt.
        complete(&db, script.tenant_id, script.id, first, later)
            .await
            .unwrap();
        assert!(
            cursor::Entity::find_by_id((script.tenant_id, script.id))
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .completed_at
                .is_none()
        );
    }

    #[tokio::test]
    async fn unresolved_cursor_blocks_rollback_and_wrong_tenant_cannot_close_it() {
        let (db, script) = fixture().await;
        let now = Utc::now();
        let id = claim(&db, &script, now, now).await.unwrap().unwrap();
        complete(&db, Uuid::new_v4(), script.id, id, now)
            .await
            .unwrap();
        assert!(
            cursor::Entity::find_by_id((script.tenant_id, script.id))
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .completed_at
                .is_none()
        );
        let migration = crate::migrations::migrations()
            .into_iter()
            .find(|migration| migration.name() == "m20261223_000012_add_alloy_cron_cursor")
            .expect("cron cursor migration");
        let error = migration
            .down(&SchemaManager::new(&db))
            .await
            .expect_err("pending dispatch must block rollback");
        assert_eq!(
            error.to_string(),
            sea_orm::DbErr::Custom("Alloy cron has unresolved execution claims".into()).to_string()
        );
        let retained = cursor::Entity::find_by_id((script.tenant_id, script.id))
            .one(&db)
            .await
            .unwrap()
            .expect("unresolved fence survives refused rollback");
        assert_eq!(retained.execution_id, id);
        assert!(retained.completed_at.is_none());
    }

    #[tokio::test]
    async fn simultaneous_claims_elect_at_most_one_dispatch() {
        let (db, script) = fixture().await;
        let now = Utc::now();
        let (a, b) = tokio::join!(claim(&db, &script, now, now), claim(&db, &script, now, now));
        assert_eq!(
            [a, b].iter().filter(|r| matches!(r, Ok(Some(_)))).count(),
            1
        );
        assert_eq!(cursor::Entity::find().all(&db).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn changed_or_disabled_script_cannot_claim_an_old_snapshot() {
        let (db, script) = fixture().await;
        let storage = SeaOrmStorage::new(db.clone());
        let mut replacement = script.clone();
        replacement.status = ScriptStatus::Paused;
        storage.save(replacement).await.unwrap();
        let slot = Utc::now();
        assert!(claim(&db, &script, slot, slot).await.unwrap().is_none());
        assert!(cursor::Entity::find().all(&db).await.unwrap().is_empty());
    }

    #[test]
    fn due_schedule_coalesces_and_respects_revision_cutoff() {
        let now = Utc::now();
        let mut script = Script::new(
            "scheduled",
            RhaiWorkspace::single_source("40 + 2"),
            ScriptTrigger::Cron {
                expression: "* * * * * *".into(),
            },
        );
        script.tenant_id = Uuid::new_v4();
        script.status = ScriptStatus::Active;
        script.updated_at = now - Duration::minutes(2);
        let slot = due_slot(&script, now).unwrap();
        assert!(slot <= now && slot > now - Duration::seconds(2));
        script.updated_at = now;
        assert!(due_slot(&script, now).is_none());
        script.status = ScriptStatus::Paused;
        assert!(due_slot(&script, now + Duration::seconds(10)).is_none());
    }
}
