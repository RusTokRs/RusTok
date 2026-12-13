//! Owner journal for cold native monolith replacement. Recording an observed
//! clean exit is deliberately not a worker/traffic admission decision.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativePredecessorDrainCommand {
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Uuid,
    pub node_id: String,
    pub expected_rollout_state_revision: u64,
    pub candidate_observation_revision: u64,
    pub predecessor_observation_revision: u64,
    pub candidate_artifact_digest: String,
    pub predecessor_artifact_digest: String,
    pub predecessor_pid: u32,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticNativePredecessorDrainReceipt {
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Uuid,
    pub node_id: String,
    pub idempotency_key: Uuid,
    pub evidence_digest: String,
}

impl<A: ModuleStaticDistributionRolloutAuthorizer, T>
    SeaOrmModuleStaticDistributionRolloutService<A, T>
{
    /// Accept only from a separately authorized supervisor with exact local
    /// exit evidence. This command is not exposed by the native agent port.
    pub async fn record_native_predecessor_drain(
        &self,
        command: ModuleStaticNativePredecessorDrainCommand,
    ) -> Result<ModuleStaticNativePredecessorDrainReceipt, ModuleStaticDistributionRolloutError>
    {
        self.authorizer
            .authorize_native_predecessor_drain(&command)
            .await?;
        self.record_authenticated_native_predecessor_drain(command)
            .await
    }

    pub(super) async fn record_authenticated_native_predecessor_drain(
        &self,
        command: ModuleStaticNativePredecessorDrainCommand,
    ) -> Result<ModuleStaticNativePredecessorDrainReceipt, ModuleStaticDistributionRolloutError>
    {
        validate_command(&command)?;
        let digest =
            crate::idempotency::semantic_request_digest(&command).map_err(promotion_error)?;
        if already_recorded(&self.db, &command, &digest).await? {
            return Ok(receipt(command, digest));
        }
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        load_release_state(&tx, true).await.map_err(release_error)?;
        let state = load_rollout_state(&tx, true).await?;
        if already_recorded(&tx, &command, &digest).await? {
            tx.commit().await.map_err(store_error)?;
            return Ok(receipt(command, digest));
        }
        if state.revision != command.expected_rollout_state_revision {
            return Err(ModuleStaticDistributionRolloutError::RevisionConflict {
                expected: command.expected_rollout_state_revision,
                current: state.revision,
            });
        }
        if state.desired_id != Some(command.rollout_id)
            || state.observed_id != Some(command.predecessor_rollout_id)
        {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        let rollout = load_rollout(&tx, command.rollout_id, true).await?;
        if rollout.status != ModuleStaticDistributionRolloutStatus::Preparing
            || rollout.transition_kind != ModuleStaticDistributionTransitionKind::Update
            || rollout.predecessor_rollout_id != Some(command.predecessor_rollout_id)
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidTransition);
        }
        validate_rollout_release_identity(&tx, &rollout).await?;
        let predecessor = load_rollout(&tx, command.predecessor_rollout_id, true).await?;
        if predecessor.status != ModuleStaticDistributionRolloutStatus::Converged
            || predecessor.assignments.len() != 1
            || rollout.assignments.len() != 1
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidTopology);
        }

        let role = ModuleStaticDistributionRole::Monolith;
        let candidate =
            load_rollout_assignment(&tx, command.rollout_id, &command.node_id, role, true).await?;
        let old = load_rollout_assignment(
            &tx,
            command.predecessor_rollout_id,
            &command.node_id,
            role,
            true,
        )
        .await?;
        validate_assignments(&command, &candidate, &old)?;
        persist(&tx, &command, &digest).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(receipt(command, digest))
    }
}

fn validate_command(
    command: &ModuleStaticNativePredecessorDrainCommand,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if command.rollout_id.is_nil()
        || command.predecessor_rollout_id.is_nil()
        || command.rollout_id == command.predecessor_rollout_id
        || command.expected_rollout_state_revision == 0
        || command.predecessor_observation_revision == 0
        || command.candidate_observation_revision == 0
        || command.predecessor_pid == 0
        || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
        || !valid_digest(&command.candidate_artifact_digest)
        || !valid_digest(&command.predecessor_artifact_digest)
        || command.context.tenant_id.is_some()
        || command.context.validate().is_err()
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    Ok(())
}

fn validate_assignments(
    command: &ModuleStaticNativePredecessorDrainCommand,
    candidate: &ModuleStaticDistributionRolloutAssignment,
    old: &ModuleStaticDistributionRolloutAssignment,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if candidate.phase != ModuleReconciliationPhase::Prepared
        || old.phase != ModuleReconciliationPhase::Active
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidTransition);
    }
    if candidate.observation_revision != command.candidate_observation_revision
        || old.observation_revision != command.predecessor_observation_revision
        || candidate.candidate_artifact_digest != command.candidate_artifact_digest
        || old.candidate_artifact_digest != command.predecessor_artifact_digest
        || candidate.predecessor_artifact_digest.as_deref()
            != Some(command.predecessor_artifact_digest.as_str())
    {
        return Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch);
    }
    Ok(())
}

fn receipt(
    command: ModuleStaticNativePredecessorDrainCommand,
    digest: String,
) -> ModuleStaticNativePredecessorDrainReceipt {
    ModuleStaticNativePredecessorDrainReceipt {
        rollout_id: command.rollout_id,
        predecessor_rollout_id: command.predecessor_rollout_id,
        node_id: command.node_id,
        idempotency_key: command.context.idempotency_key,
        evidence_digest: digest,
    }
}

async fn already_recorded<C: ConnectionTrait>(
    db: &C,
    command: &ModuleStaticNativePredecessorDrainCommand,
    digest: &str,
) -> Result<bool, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(db.get_database_backend()).map_err(store_error)?;
    let existing = db
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
            "SELECT idempotency_key, request_digest FROM module_static_native_predecessor_drains
             WHERE rollout_id = {} AND node_id = {} AND role = 'monolith'",
            backend.placeholder(1), backend.placeholder(2),
        ),
            vec![
                backend.uuid_value(command.rollout_id),
                command.node_id.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    let Some(row) = existing else {
        return Ok(false);
    };
    let key = uuid_from_row(&row, "idempotency_key", backend).map_err(store_error)?;
    let recorded: String = row.try_get("", "request_digest").map_err(store_error)?;
    if key != command.context.idempotency_key || recorded != digest {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    Ok(true)
}

async fn persist(
    tx: &DatabaseTransaction,
    command: &ModuleStaticNativePredecessorDrainCommand,
    digest: &str,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let values = (1..=11)
        .map(|n| backend.placeholder(n))
        .collect::<Vec<_>>()
        .join(", ");
    let written = tx
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_native_predecessor_drains (
             rollout_id, predecessor_rollout_id, node_id, predecessor_pid,
             candidate_observation_revision, predecessor_observation_revision,
             candidate_artifact_digest, predecessor_artifact_digest,
             actor_id, idempotency_key, request_digest, role)
             VALUES ({values}, 'monolith') ON CONFLICT DO NOTHING"
            ),
            vec![
                backend.uuid_value(command.rollout_id),
                backend.uuid_value(command.predecessor_rollout_id),
                command.node_id.clone().into(),
                i64::from(command.predecessor_pid).into(),
                i64::try_from(command.candidate_observation_revision)
                    .map_err(|_| ModuleStaticDistributionRolloutError::RevisionOverflow)?
                    .into(),
                i64::try_from(command.predecessor_observation_revision)
                    .map_err(|_| ModuleStaticDistributionRolloutError::RevisionOverflow)?
                    .into(),
                command.candidate_artifact_digest.clone().into(),
                command.predecessor_artifact_digest.clone().into(),
                backend.uuid_value(command.context.actor_id),
                backend.uuid_value(command.context.idempotency_key),
                digest.to_owned().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    if written.rows_affected() != 1 && !already_recorded(tx, command, digest).await? {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::Database;
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    fn command() -> ModuleStaticNativePredecessorDrainCommand {
        ModuleStaticNativePredecessorDrainCommand {
            rollout_id: Uuid::new_v4(),
            predecessor_rollout_id: Uuid::new_v4(),
            node_id: Uuid::new_v4().to_string(),
            expected_rollout_state_revision: 5,
            candidate_observation_revision: 1,
            predecessor_observation_revision: 3,
            candidate_artifact_digest: format!("sha256:{}", "a".repeat(64)),
            predecessor_artifact_digest: format!("sha256:{}", "b".repeat(64)),
            predecessor_pid: 42,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "native-drain-test".to_owned(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        }
    }

    #[tokio::test]
    async fn sqlite_drain_journal_replays_exact_evidence_and_rejects_replacement() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_static_distribution_rollout_assignments (
             rollout_id TEXT NOT NULL, node_id TEXT NOT NULL, role TEXT NOT NULL,
             PRIMARY KEY (rollout_id,node_id,role))",
        )
        .await
        .unwrap();
        crate::migrations::m20261213_000324_native_predecessor_drains::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let command = command();
        validate_command(&command).unwrap();
        for id in [command.rollout_id, command.predecessor_rollout_id] {
            db.execute_raw(Statement::from_sql_and_values(
                sea_orm::DbBackend::Sqlite,
                "INSERT INTO module_static_distribution_rollout_assignments VALUES (?1, ?2, 'monolith')",
                vec![id.to_string().into(), command.node_id.clone().into()],
            )).await.unwrap();
        }

        let digest = crate::idempotency::semantic_request_digest(&command).unwrap();
        let tx = db.begin().await.unwrap();
        assert!(!already_recorded(&tx, &command, &digest).await.unwrap());
        persist(&tx, &command, &digest).await.unwrap();
        tx.commit().await.unwrap();
        let tx = db.begin().await.unwrap();
        assert!(already_recorded(&tx, &command, &digest).await.unwrap());
        persist(&tx, &command, &digest).await.unwrap();

        let mut changed = command.clone();
        changed.predecessor_pid += 1;
        let changed_digest = crate::idempotency::semantic_request_digest(&changed).unwrap();
        assert!(matches!(
            persist(&tx, &changed, &changed_digest).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        tx.commit().await.unwrap();
        let row = db.query_one_raw(Statement::from_string(
            sea_orm::DbBackend::Sqlite,
            "SELECT COUNT(*) AS receipts, MIN(predecessor_pid) AS pid FROM module_static_native_predecessor_drains",
        )).await.unwrap().unwrap();
        assert_eq!(row.try_get::<i64>("", "receipts").unwrap(), 1);
        assert_eq!(row.try_get::<i64>("", "pid").unwrap(), 42);
    }

    #[test]
    fn drain_command_requires_the_exact_distinct_predecessor() {
        let mut command = command();
        validate_command(&command).unwrap();
        command.predecessor_rollout_id = command.rollout_id;
        assert!(matches!(
            validate_command(&command),
            Err(ModuleStaticDistributionRolloutError::InvalidCommand)
        ));
    }
}
