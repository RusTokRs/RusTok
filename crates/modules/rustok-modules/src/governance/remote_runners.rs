//! Remote validation runner leases, heartbeats, claims, and claim expiration reconciliation.

use sea_orm::{ConnectionTrait, Statement, Value};

use super::helpers::*;
use super::*;

impl SeaOrmModuleGovernanceService {
    /// Renews a remote validation lease through a conditional update. The
    /// claim id, runner id, running state, remote ownership, and unexpired
    /// lease are one compare-and-swap predicate.
    pub async fn heartbeat_remote_validation_stage(
        &self,
        command: ModuleRemoteValidationHeartbeatCommand,
    ) -> Result<ModuleRemoteValidationStageTransition, ModuleGovernanceError> {
        command.validate()?;
        let backend = SupportedBackend::new(self.db.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let ttl = i64::try_from(command.lease_ttl_ms)
            .map_err(|_| ModuleGovernanceError::InvalidRemoteValidationLeaseCommand)?;
        let sql = remote_validation_heartbeat_sql(backend, &remote_validation_stage_policy_sql());
        let updated = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                sql,
                vec![
                    command.claim_id.clone().into(),
                    command.runner_id.clone().into(),
                    ttl.into(),
                ],
            ))
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        if updated.rows_affected() == 1 {
            return Ok(ModuleRemoteValidationStageTransition {
                status: "running".to_string(),
            });
        }
        let stage = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT s.status, s.claimed_by, s.runner_kind, s.stage_key, r.artifact_origin, r.status AS request_status FROM registry_validation_stages s \
                     JOIN registry_publish_requests r ON r.id = s.request_id WHERE s.claim_id = {}",
                    mark(1)
                ),
                vec![command.claim_id.into()],
            ))
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?
            .ok_or(ModuleGovernanceError::RemoteValidationLeaseNotFound)?;
        let claimed_by: Option<String> = stage
            .try_get("", "claimed_by")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let runner_kind: Option<String> = stage
            .try_get("", "runner_kind")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        if claimed_by.as_deref() != Some(command.runner_id.as_str())
            || runner_kind.as_deref() != Some("remote")
        {
            return Err(ModuleGovernanceError::RemoteValidationLeaseRunnerMismatch);
        }
        let status: String = stage
            .try_get("", "status")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        if status != "running" {
            return Err(ModuleGovernanceError::RemoteValidationLeaseNotRunning(
                status,
            ));
        }
        let origin: String = stage.try_get("", "artifact_origin").map_err(store_error)?;
        let key: String = stage.try_get("", "stage_key").map_err(store_error)?;
        let request_status: String = stage.try_get("", "request_status").map_err(store_error)?;
        if !remote_validation_stage_allowed(&origin, &key)
            || !matches!(request_status.as_str(), "approved" | "published")
        {
            return Err(ModuleGovernanceError::RemoteValidationLeaseRunnerMismatch);
        }
        Err(ModuleGovernanceError::RemoteValidationLeaseExpired)
    }

    /// Claims the first eligible validation stage with a compare-and-swap and
    /// records the claim fact in the same transaction. Candidate discovery is
    /// advisory; the conditional update is the serialization point.
    pub async fn claim_remote_validation_stage(
        &self,
        command: ModuleRemoteValidationClaimCommand,
    ) -> Result<Option<ModuleRemoteValidationClaim>, ModuleGovernanceError> {
        let supported_stages = command.normalized_supported_stages()?;
        if supported_stages.is_empty() {
            return Ok(None);
        }
        let backend = SupportedBackend::new(self.db.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.lease_now_sql();
        let ttl = i64::try_from(command.lease_ttl_ms)
            .map_err(|_| ModuleGovernanceError::InvalidRemoteValidationLeaseCommand)?;
        let stage_marks = (1..=supported_stages.len())
            .map(&mark)
            .collect::<Vec<_>>()
            .join(", ");
        let remote_policy = remote_validation_stage_policy_sql();
        let candidate_values: Vec<Value> =
            supported_stages.iter().cloned().map(Value::from).collect();
        let candidates = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT s.id FROM registry_validation_stages s \
                     JOIN registry_publish_requests r ON r.id = s.request_id \
                     WHERE s.stage_key IN ({stage_marks}) AND s.runner_kind = 'remote' AND ({remote_policy}) \
                     AND ((s.status = 'queued' AND (s.claim_expires_at IS NULL OR s.claim_expires_at <= {now})) \
                     OR (s.status = 'running' AND s.claim_expires_at < {now})) \
                     AND r.status IN ('approved', 'published') AND r.artifact_storage_key IS NOT NULL \
                     AND r.artifact_checksum_sha256 IS NOT NULL AND r.revision > 0 AND r.revision < {max_revision} \
                     ORDER BY s.created_at ASC, s.id ASC LIMIT {}",
                    MAX_REMOTE_VALIDATION_CLAIM_CANDIDATES,
                    max_revision = i64::MAX,
                ),
                candidate_values,
            ))
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;

        for candidate in candidates {
            let stage_id: String = candidate
                .try_get("", "id")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let tx = crate::backend::begin_fenced_transaction(&self.db)
                .await
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            crate::backend::set_platform_scope(&tx)
                .await
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let tx_backend =
                SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
            let tx_mark = |n| tx_backend.placeholder(n);
            let tx_now = tx_backend.lease_now_sql();
            let Some(fenced_request) = lock_validation_request(
                &tx,
                tx_backend,
                ValidationRequestLocator::StageId,
                &stage_id,
            )
            .await?
            else {
                tx.rollback().await.map_err(store_error)?;
                continue;
            };
            let stage_lock = validation_child_lock(tx_backend, ValidationRequestLocator::StageId);
            let Some(stage) = tx
                .query_one_raw(Statement::from_sql_and_values(
                    tx_backend.db_backend(),
                    format!(
                        "SELECT s.stage_key, s.status, s.claim_id, s.claimed_by, s.attempt_number, \
                         s.queue_reason, r.id AS request_id, r.revision AS request_revision, \
                         r.slug, r.version, r.status AS request_status, r.artifact_origin, \
                         r.crate_name, r.artifact_storage_key, r.artifact_checksum_sha256 \
                         FROM registry_validation_stages s JOIN registry_publish_requests r ON r.id = s.request_id \
                         WHERE s.id = {} AND r.id = {}{stage_lock}",
                        tx_mark(1), tx_mark(2)
                    ),
                    vec![stage_id.clone().into(), fenced_request.into()],
                ))
                .await
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?
            else {
                tx.rollback()
                    .await
                    .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
                continue;
            };
            let request_status: String = stage
                .try_get("", "request_status")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let artifact_storage_key: Option<String> = stage
                .try_get("", "artifact_storage_key")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let artifact_checksum_sha256: Option<String> = stage
                .try_get("", "artifact_checksum_sha256")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let Some(artifact_checksum_sha256) = artifact_checksum_sha256 else {
                tx.rollback()
                    .await
                    .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
                continue;
            };
            if !matches!(request_status.as_str(), "approved" | "published")
                || artifact_storage_key.is_none()
            {
                tx.rollback()
                    .await
                    .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
                continue;
            }
            let stage_key: String = stage
                .try_get("", "stage_key")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let origin: String = stage.try_get("", "artifact_origin").map_err(store_error)?;
            if !remote_validation_stage_allowed(&origin, &stage_key) {
                tx.rollback().await.map_err(store_error)?;
                continue;
            }
            let status: String = stage
                .try_get("", "status")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let previous_claim_id: Option<String> = stage
                .try_get("", "claim_id")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let previous_runner_id: Option<String> = stage
                .try_get("", "claimed_by")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let request_id: String = stage
                .try_get("", "request_id")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let request_revision: i64 = stage
                .try_get("", "request_revision")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let slug: String = stage
                .try_get("", "slug")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let version: String = stage
                .try_get("", "version")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let crate_name: String = stage
                .try_get("", "crate_name")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let attempt_number: i32 = stage
                .try_get("", "attempt_number")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let queue_reason: String = stage
                .try_get("", "queue_reason")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let claim_id = self.infrastructure.prefixed_id("rvc");
            let reclaimed = status == "running";
            let detail = if reclaimed {
                format!(
                    "Remote runner '{}' reclaimed expired validation stage '{}' from runner '{}'.",
                    command.runner_id.trim(),
                    stage_key,
                    previous_runner_id.as_deref().unwrap_or("unknown")
                )
            } else {
                format!(
                    "Remote runner '{}' claimed validation stage '{}'.",
                    command.runner_id.trim(),
                    stage_key
                )
            };
            // Recheck the revision under the request lock before any stage
            // write. A revision at the signed maximum has no successor.
            if !(1..i64::MAX).contains(&request_revision) {
                tx.rollback().await.map_err(store_error)?;
                continue;
            }
            let updated = tx
                .execute_raw(Statement::from_sql_and_values(
                    tx_backend.db_backend(),
                    format!(
                        "UPDATE registry_validation_stages SET status = 'running', detail = {}, \
                         started_at = COALESCE(started_at, {tx_now}), finished_at = NULL, \
                         claim_id = {}, claimed_by = {}, claim_expires_at = {}, \
                         last_heartbeat_at = {tx_now}, runner_kind = 'remote', updated_at = {tx_now} \
                         WHERE id = {} AND runner_kind = 'remote' \
                         AND ((status = 'queued' AND (claim_expires_at IS NULL OR claim_expires_at <= {tx_now})) \
                         OR (status = 'running' AND runner_kind = 'remote' AND claim_expires_at < {tx_now})) \
                         AND EXISTS (SELECT 1 FROM registry_publish_requests r WHERE r.id = registry_validation_stages.request_id \
                         AND r.status IN ('approved', 'published') AND r.artifact_storage_key IS NOT NULL \
                         AND r.artifact_checksum_sha256 IS NOT NULL)",
                        tx_mark(1),
                        tx_mark(2),
                        tx_mark(3),
                        remote_lease_expiry_sql(tx_backend, 4),
                        tx_mark(5),
                    ),
                    vec![
                        detail.clone().into(),
                        claim_id.clone().into(),
                        command.runner_id.trim().to_string().into(),
                        ttl.into(),
                        stage_id.clone().into(),
                    ],
                ))
                .await
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            if updated.rows_affected() != 1 {
                tx.rollback()
                    .await
                    .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
                continue;
            }
            let request_updated = tx
                .execute_raw(Statement::from_sql_and_values(
                    tx_backend.db_backend(),
                    format!(
                        "UPDATE registry_publish_requests SET revision = revision + 1, updated_at = {tx_now} \
                         WHERE id = {} AND revision = {}",
                        tx_mark(1),
                        tx_mark(2),
                    ),
                    vec![request_id.clone().into(), request_revision.into()],
                ))
                .await
                .map_err(store_error)?;
            if request_updated.rows_affected() != 1 {
                tx.rollback().await.map_err(store_error)?;
                continue;
            }
            let actor = serde_json::json!({"kind":"remote_runner","id":command.runner_id.trim()});
            let details = serde_json::json!({
                "stage_id": stage_id,
                "stage_key": stage_key,
                "status": "running",
                "detail": detail,
                "attempt_number": attempt_number,
                "queue_reason": queue_reason,
                "request_status": request_status,
                "version": version,
                "claim_id": claim_id,
                "runner_id": command.runner_id.trim(),
                "runner_kind": "remote",
                "execution_mode": "local_workspace",
                "reclaimed_expired_lease": reclaimed,
                "previous_claim_id": previous_claim_id,
                "previous_runner_id": previous_runner_id,
            });
            tx.execute_raw(Statement::from_sql_and_values(
                tx_backend.db_backend(),
                format!(
                    "INSERT INTO registry_governance_events (id, slug, request_id, release_id, event_type, actor_principal, publisher_principal, details, created_at) VALUES ({}, {}, {}, NULL, 'validation_stage_running', {}, NULL, {}, {tx_now})",
                    tx_mark(1), tx_mark(2), tx_mark(3), tx_mark(4), tx_mark(5),
                ),
                vec![
                    self.infrastructure.prefixed_id("rge").into(),
                    slug.clone().into(),
                    request_id.clone().into(),
                    Value::Json(Some(Box::new(actor))),
                    Value::Json(Some(Box::new(details))),
                ],
            ))
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            tx.commit()
                .await
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            return Ok(Some(ModuleRemoteValidationClaim {
                claim_id,
                request_id,
                request_revision: request_revision + 1,
                slug,
                version,
                stage_key: stage_key.clone(),
                execution_mode: "local_workspace".to_string(),
                requires_manual_confirmation: stage_key == "security_policy_review",
                allowed_terminal_reason_codes: REGISTRY_VALIDATION_STAGE_REASON_CODES
                    .iter()
                    .map(|value| (*value).to_string())
                    .collect(),
                suggested_pass_reason_code: if stage_key == "security_policy_review" {
                    "manual_review_complete".to_string()
                } else {
                    "local_runner_passed".to_string()
                },
                suggested_failure_reason_code: match stage_key.as_str() {
                    "compile_smoke" => "build_failure",
                    "targeted_tests" => "test_failure",
                    "security_policy_review" => "policy_preflight_failed",
                    _ => "manual_override",
                }
                .to_string(),
                suggested_blocked_reason_code: if stage_key == "security_policy_review" {
                    "security_findings".to_string()
                } else {
                    "manual_override".to_string()
                },
                artifact_checksum_sha256,
                crate_name,
            }));
        }
        Ok(None)
    }

    /// Returns remote-runner lease counts from the registry owner. Expired
    /// claims are a subset of active claims: both require a remote runner and
    /// the durable `running` stage state.
    pub async fn remote_validation_runner_snapshot(
        &self,
    ) -> Result<ModuleRemoteValidationRunnerSnapshot, ModuleGovernanceError> {
        let backend = SupportedBackend::new(self.db.get_database_backend()).map_err(store_error)?;
        let now = backend.lease_now_sql();
        let snapshot = self
            .db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                format!(
                    "SELECT COUNT(*) AS active_claims, \
                     COALESCE(SUM(CASE WHEN claim_expires_at < {now} THEN 1 ELSE 0 END), 0) \
                     AS expired_claims \
                     FROM registry_validation_stages \
                     WHERE runner_kind = 'remote' AND status = 'running'"
                ),
            ))
            .await
            .map_err(|error| ModuleGovernanceError::Store(error.to_string()))?
            .ok_or_else(|| {
                ModuleGovernanceError::Store(
                    "remote validation runner snapshot did not return an aggregate row".to_string(),
                )
            })?;
        let active_claims: i64 = snapshot
            .try_get("", "active_claims")
            .map_err(|error| ModuleGovernanceError::Store(error.to_string()))?;
        let expired_claims: i64 = snapshot
            .try_get("", "expired_claims")
            .map_err(|error| ModuleGovernanceError::Store(error.to_string()))?;

        Ok(ModuleRemoteValidationRunnerSnapshot {
            active_claims: u64::try_from(active_claims).map_err(|_| {
                ModuleGovernanceError::Store(
                    "remote validation active claim count is negative".to_string(),
                )
            })?,
            expired_claims: u64::try_from(expired_claims).map_err(|_| {
                ModuleGovernanceError::Store(
                    "remote validation expired claim count is negative".to_string(),
                )
            })?,
        })
    }

    /// Retires obsolete remote work (including live leases) and expires
    /// eligible remote leases. Only the latest still-required stage receives a
    /// successor, using the origin-selected runner kind. All writes and audit
    /// facts advance the request revision in one transaction.
    pub async fn reconcile_remote_validation_claims(&self) -> Result<usize, ModuleGovernanceError> {
        let backend = SupportedBackend::new(self.db.get_database_backend()).map_err(store_error)?;
        let now = backend.lease_now_sql();
        let remote_policy = remote_validation_stage_policy_sql();
        let candidates = self.db.query_all_raw(Statement::from_string(
            backend.db_backend(),
            format!("SELECT s.id FROM registry_validation_stages s JOIN registry_publish_requests r ON r.id = s.request_id WHERE s.runner_kind = 'remote' AND s.status IN ('queued','running') AND (NOT ({remote_policy}) OR r.status NOT IN ('approved','published') OR (s.status = 'running' AND s.claim_expires_at < {now})) ORDER BY s.created_at ASC, s.id ASC"),
        )).await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let mut reconciled = 0;
        for candidate in candidates {
            let stage_id: String = candidate
                .try_get("", "id")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let tx = crate::backend::begin_fenced_transaction(&self.db)
                .await
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            crate::backend::set_platform_scope(&tx)
                .await
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
            let mark = |n| backend.placeholder(n);
            let now = backend.lease_now_sql();
            let Some(fenced_request) =
                lock_validation_request(&tx, backend, ValidationRequestLocator::StageId, &stage_id)
                    .await?
            else {
                tx.rollback().await.map_err(store_error)?;
                continue;
            };
            let stage_lock = validation_child_lock(backend, ValidationRequestLocator::StageId);
            let Some(stage) = tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT s.stage_key, s.attempt_number, s.queue_reason, s.claim_id, s.claimed_by, r.id AS request_id, r.revision AS request_revision, r.slug, r.version, r.artifact_origin, r.status AS request_status FROM registry_validation_stages s JOIN registry_publish_requests r ON r.id = s.request_id WHERE s.id = {} AND r.id = {}{stage_lock}", mark(1), mark(2)),
                vec![stage_id.clone().into(), fenced_request.into()],
            )).await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))? else {
                tx.rollback().await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
                continue;
            };
            let stage_key: String = stage
                .try_get("", "stage_key")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let attempt_number: i32 = stage
                .try_get("", "attempt_number")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let queue_reason: String = stage
                .try_get("", "queue_reason")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let request_id: String = stage
                .try_get("", "request_id")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let request_revision: i64 = stage
                .try_get("", "request_revision")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let slug: String = stage
                .try_get("", "slug")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let version: String = stage
                .try_get("", "version")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            let request_status: String = stage
                .try_get("", "request_status")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            if !(1..i64::MAX).contains(&request_revision) {
                return Err(ModuleGovernanceError::Store(
                    "remote validation request has no representable revision successor".to_string(),
                ));
            }
            let origin: String = stage.try_get("", "artifact_origin").map_err(store_error)?;
            let spec = ModulePublicationArtifactOrigin::parse(&origin)
                .and_then(|origin| publication_follow_up_stage(origin, &stage_key));
            let live = matches!(request_status.as_str(), "approved" | "published");
            let obsolete = !live || !remote_validation_stage_allowed(&origin, &stage_key);
            let queue_reason_code = if obsolete {
                "remote_stage_policy_changed"
            } else {
                "remote_lease_expired"
            };
            let detail = if obsolete {
                "Remote validation attempt no longer has origin-specific execution authority."
            } else {
                "Remote validation lease expired."
            };
            let expiry_guard = if obsolete {
                "status IN ('queued', 'running')".to_string()
            } else {
                format!("status = 'running' AND claim_expires_at < {now}")
            };
            let blocked = tx.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("UPDATE registry_validation_stages SET status = 'blocked', detail = {}, last_error = NULL, finished_at = {now}, claim_id = NULL, claimed_by = NULL, claim_expires_at = NULL, last_heartbeat_at = NULL, runner_kind = NULL, updated_at = {now} WHERE id = {} AND runner_kind = 'remote' AND {expiry_guard}", mark(1), mark(2)),
                vec![detail.into(), stage_id.clone().into()],
            )).await.map_err(store_error)?;
            if blocked.rows_affected() != 1 {
                tx.rollback().await.map_err(store_error)?;
                continue;
            }
            let latest = tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT id, attempt_number FROM registry_validation_stages WHERE request_id = {} AND stage_key = {} ORDER BY attempt_number DESC, created_at DESC, id DESC LIMIT 1", mark(1), mark(2)),
                vec![request_id.clone().into(), stage_key.clone().into()],
            )).await.map_err(store_error)?.ok_or(ModuleGovernanceError::ValidationStageNotFound)?;
            let latest_id: String = latest.try_get("", "id").map_err(store_error)?;
            let mut events = vec![(
                "validation_stage_blocked",
                serde_json::json!({"stage_id":stage_id,"stage_key":stage_key,"status":"blocked","detail":detail,"attempt_number":attempt_number,"queue_reason":queue_reason,"request_status":request_status,"version":version,"reason_code":queue_reason_code}),
            )];
            if let Some(spec) = spec.filter(|_| live && latest_id == stage_id) {
                let next_attempt = next_attempt_number(i64::from(attempt_number))?;
                let queued_id = self.infrastructure.prefixed_id("rvs");
                let queued_detail = if spec.runner_kind == "owner_evidence" {
                    super::mapping::governance_gate_detail(&stage_key)
                } else {
                    "Remote validation retry awaits a new lease."
                };
                tx.execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!("INSERT INTO registry_validation_stages (id, request_id, slug, version, stage_key, status, triggered_by, queue_reason, attempt_number, detail, started_at, finished_at, last_error, claim_id, claimed_by, claim_expires_at, last_heartbeat_at, runner_kind, created_at, updated_at) VALUES ({}, {}, {}, {}, {}, 'queued', 'system:registry-runner-reaper', {}, {}, {}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, {}, {now}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6), mark(7), mark(8), mark(9)),
                    vec![queued_id.clone().into(), request_id.clone().into(), slug.clone().into(), version.clone().into(), stage_key.clone().into(), queue_reason_code.into(), next_attempt.into(), queued_detail.into(), spec.runner_kind.into()],
                )).await.map_err(store_error)?;
                events.push(("validation_stage_queued", serde_json::json!({"stage_id":queued_id,"stage_key":stage_key,"status":"queued","detail":queued_detail,"attempt_number":next_attempt,"queue_reason":queue_reason_code,"request_status":request_status,"version":version,"runner_kind":spec.runner_kind})));
                events.push(("follow_up_gate_queued", serde_json::json!({"stage_key":stage_key,"status":"pending","detail":queued_detail})));
            }
            let request_updated = tx
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "UPDATE registry_publish_requests SET revision = revision + 1, updated_at = {now} \
                         WHERE id = {} AND revision = {}",
                        mark(1),
                        mark(2),
                    ),
                    vec![request_id.clone().into(), request_revision.into()],
                ))
                .await
                .map_err(store_error)?;
            if request_updated.rows_affected() != 1 {
                tx.rollback().await.map_err(store_error)?;
                continue;
            }
            let actor = serde_json::json!({"kind":"system","id":"registry-runner-reaper"});
            for (event_type, details) in events {
                tx.execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!("INSERT INTO registry_governance_events (id, slug, request_id, release_id, event_type, actor_principal, publisher_principal, details, created_at) VALUES ({}, {}, {}, NULL, {}, {}, NULL, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6)),
                    vec![self.infrastructure.prefixed_id("rge").into(), slug.clone().into(), request_id.clone().into(), event_type.into(), Value::Json(Some(Box::new(actor.clone()))), Value::Json(Some(Box::new(details)))],
                )).await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            }
            tx.commit()
                .await
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            reconciled += 1;
        }
        Ok(reconciled)
    }
}

/// Current publication profiles never delegate their evidence gates to a
/// generic remote runner. Keep the selection predicate tied to the owner
/// policy rather than trusting the historical child row's runner_kind.
pub(crate) fn remote_validation_stage_allowed(origin: &str, stage_key: &str) -> bool {
    ModulePublicationArtifactOrigin::parse(origin)
        .and_then(|origin| publication_follow_up_stage(origin, stage_key))
        .is_some_and(|stage| stage.runner_kind == "remote")
}

fn remote_validation_stage_policy_sql() -> String {
    let mut pairs = Vec::new();
    for origin in ModulePublicationArtifactOrigin::ALL {
        for stage in publication_follow_up_stages(origin) {
            if stage.runner_kind == "remote" {
                pairs.push(format!(
                    "(r.artifact_origin = '{}' AND s.stage_key = '{}')",
                    origin.as_str(),
                    stage.key
                ));
            }
        }
    }
    if pairs.is_empty() {
        "1 = 0".to_string()
    } else {
        pairs.join(" OR ")
    }
}

/// SQL for the already-authorized remote child lease. The production caller
/// always supplies the predicate generated from the origin policy.
pub(crate) fn remote_validation_heartbeat_sql(
    backend: SupportedBackend,
    remote_policy: &str,
) -> String {
    let now = backend.lease_now_sql();
    let authorized = format!(
        "EXISTS (SELECT 1 FROM registry_publish_requests r WHERE r.id = s.request_id AND r.status IN ('approved', 'published') AND ({remote_policy}))"
    );
    match backend {
        // A heartbeat touches only the child row. Materialize the exact
        // locked row before sampling the clock, even when an unchanged
        // row was held by a competing transaction until expiry.
        SupportedBackend::Postgres => format!(
            "WITH locked AS MATERIALIZED (SELECT s.id, s.claim_expires_at \
             FROM registry_validation_stages s WHERE s.claim_id = $1 AND s.claimed_by = $2 \
             AND s.runner_kind = 'remote' AND s.status = 'running' AND {authorized} FOR UPDATE), \
             sampled AS MATERIALIZED (SELECT id, claim_expires_at, clock_timestamp() AS sampled_at FROM locked) \
             UPDATE registry_validation_stages AS target SET last_heartbeat_at = sampled.sampled_at, \
             claim_expires_at = sampled.sampled_at + ($3::bigint * INTERVAL '1 millisecond'), \
             updated_at = sampled.sampled_at FROM sampled \
             WHERE target.id = sampled.id AND sampled.claim_expires_at >= sampled.sampled_at"
        ),
        SupportedBackend::Sqlite => format!(
            "UPDATE registry_validation_stages AS s SET last_heartbeat_at = {now}, \
             claim_expires_at = {}, updated_at = {now} WHERE claim_id = ?1 \
             AND claimed_by = ?2 AND runner_kind = 'remote' AND status = 'running' \
             AND claim_expires_at >= {now} AND {authorized}",
            remote_lease_expiry_sql(backend, 3),
        ),
    }
}

/// Expiry is issued by the same database wall clock used by the lease CAS.
/// The TTL is a validated, bounded integer parameter, never SQL text.
fn remote_lease_expiry_sql(backend: SupportedBackend, position: usize) -> String {
    let parameter = backend.placeholder(position);
    match backend {
        SupportedBackend::Postgres => {
            format!("clock_timestamp() + ({parameter}::bigint * INTERVAL '1 millisecond')")
        }
        SupportedBackend::Sqlite => format!(
            "strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', ({parameter} / 1000.0) || ' seconds')"
        ),
    }
}
