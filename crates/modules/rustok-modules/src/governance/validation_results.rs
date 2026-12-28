//! Validation job results application and retry recording.

use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult, Statement, Value};

use super::helpers::*;
use super::mapping::*;
use super::receipts::{
    current_build_attestation_sql, current_platform_admission_sql, current_publication_stage_sql,
    require_publication_stage_witness,
};
use super::staging_alloy::*;
use super::staging_external::*;
use super::validation_evidence::*;
use super::*;

/// A claim has one fixed deadline, derived from the DB-wall-clock start.
/// NULL/legacy claims and malformed SQLite timestamps fail closed.
pub(crate) fn validation_job_lease_live_sql(backend: SupportedBackend, prefix: &str) -> String {
    let deadline = match backend {
        SupportedBackend::Postgres => format!(
            "{prefix}started_at + INTERVAL '{} seconds' > clock_timestamp()",
            VALIDATION_JOB_STALE_AFTER_SECONDS
        ),
        SupportedBackend::Sqlite => format!(
            "julianday({prefix}started_at, '+{} seconds') > julianday('now')",
            VALIDATION_JOB_STALE_AFTER_SECONDS
        ),
    };
    format!(
        "{prefix}claim_token IS NOT NULL AND {prefix}claim_actor IS NOT NULL AND {prefix}claim_request_revision > 0 AND ({deadline})"
    )
}

pub(crate) async fn require_live_validation_job_lease(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    job_id: &str,
) -> Result<(), ModuleGovernanceError> {
    let live = validation_job_lease_live_sql(backend, "");
    if tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 FROM registry_validation_jobs WHERE id = {} AND ({live})",
                backend.placeholder(1)
            ),
            vec![job_id.to_string().into()],
        ))
        .await
        .map_err(store_error)?
        .is_none()
    {
        return Err(ModuleGovernanceError::ValidationJobNotRunning(
            "claim expired or unproven".to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn require_validation_job_claim(
    job: &QueryResult,
    claim_token: &str,
    actor: &serde_json::Value,
) -> Result<i64, ModuleGovernanceError> {
    let token: Option<String> = job.try_get("", "claim_token").map_err(store_error)?;
    let revision: Option<i64> = job
        .try_get("", "claim_request_revision")
        .map_err(store_error)?;
    if token.as_deref() != Some(claim_token)
        || optional_json_text(job, "claim_actor")?.as_ref() != Some(actor)
    {
        return Err(ModuleGovernanceError::ValidationJobNotRunning(
            "claim identity mismatch".to_string(),
        ));
    }
    revision.filter(|revision| *revision > 0).ok_or_else(|| {
        ModuleGovernanceError::ValidationJobNotRunning("unproven claim revision".to_string())
    })
}

/// Only contiguous, same-principal, currently valid owner evidence successors
/// can move the reviewed revision forward. In particular a different stage or
/// attachment has its own successor newer than the claimed revision.
pub(crate) struct ClaimedEvidenceRevision<'a> {
    pub(crate) request_id: &'a str,
    pub(crate) origin: ModulePublicationArtifactOrigin,
    pub(crate) claimed: i64,
    pub(crate) expected: i64,
    pub(crate) job_id: &'a str,
    pub(crate) actor: &'a serde_json::Value,
}

pub(crate) async fn require_claimed_result_revision(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    review: ClaimedEvidenceRevision<'_>,
) -> Result<(), ModuleGovernanceError> {
    let ClaimedEvidenceRevision {
        request_id,
        origin,
        claimed,
        expected,
        job_id,
        actor,
    } = review;
    if expected == claimed {
        return Ok(());
    }
    let conflict = || {
        ModuleGovernanceError::ValidationJobNotRunning(
            "result revision is not a claimed evidence successor".to_string(),
        )
    };
    let max_advance = match origin {
        ModulePublicationArtifactOrigin::PlatformBuilt => 2,
        ModulePublicationArtifactOrigin::AlloyAuthored
        | ModulePublicationArtifactOrigin::ExternalPrebuilt => 1,
    };
    if expected < claimed || expected - claimed > max_advance {
        return Err(conflict());
    }
    let admission = current_platform_admission_sql(origin, "e", "r");
    let valid = if origin == ModulePublicationArtifactOrigin::PlatformBuilt {
        format!(
            "({admission}) OR ({})",
            current_build_attestation_sql("e", "r")
        )
    } else {
        admission
    };
    let rows = tx.query_all_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT e.recorded_request_revision, e.authority, CAST(e.recorded_by_principal AS TEXT) AS recorded_by_principal FROM registry_publication_evidence e JOIN registry_publish_requests r ON r.id=e.request_id WHERE r.id={} AND e.recorded_request_revision > {} AND e.recorded_request_revision <= {} AND e.attachment_revision <= {} AND e.stage_revision <= {} AND e.validation_job_id = {} AND ({valid}) ORDER BY e.recorded_request_revision ASC LIMIT 3",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.placeholder(6)),
        vec![request_id.to_string().into(), claimed.into(), expected.into(), claimed.into(), claimed.into(), job_id.to_string().into()],
    )).await.map_err(store_error)?;
    if i64::try_from(rows.len()).map_err(store_error)? != expected - claimed {
        return Err(conflict());
    }
    for (index, row) in rows.iter().enumerate() {
        let revision: i64 = required_column(row, "recorded_request_revision")?;
        let authority: String = required_column(row, "authority")?;
        if revision != claimed + index as i64 + 1
            || &required_json_text(row, "recorded_by_principal")? != actor
            || (rows.len() == 2
                && authority
                    != if index == 0 {
                        "build_service_attestation"
                    } else {
                        "platform_admission"
                    })
        {
            return Err(conflict());
        }
    }
    Ok(())
}

impl SeaOrmModuleGovernanceService {
    /// Applies an automated validation result atomically. A host worker may
    /// inspect and execute an artifact bundle, but it cannot independently
    /// complete the job, mutate the request, or create follow-up stages.
    pub async fn apply_validation_job_result(
        &self,
        command: ModuleValidationJobResultCommand,
    ) -> Result<String, ModuleGovernanceError> {
        command.validate()?;
        let automated_checks = normalize_governance_automated_checks(&command.automated_checks);
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.now_sql();
        let fenced_request = lock_validation_request(
            &tx,
            backend,
            ValidationRequestLocator::JobId,
            &command.validation_job_id,
        )
        .await?
        .ok_or(ModuleGovernanceError::ValidationJobNotFound)?;
        let child_lock = validation_child_lock(backend, ValidationRequestLocator::JobId);
        let job = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT j.claim_token, j.claim_actor, j.claim_request_revision, j.result_receipt, j.status AS job_status, j.request_id, j.attempt_number, j.queue_reason, r.slug, r.version, r.artifact_origin, r.status AS request_status, r.revision AS request_revision FROM registry_validation_jobs j JOIN registry_publish_requests r ON r.id = j.request_id WHERE j.id = {} AND r.id = {}{child_lock}", mark(1), mark(2)),
            vec![command.validation_job_id.clone().into(), fenced_request.into()],
        )).await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?.ok_or(ModuleGovernanceError::ValidationJobNotFound)?;
        let job_status: String = job
            .try_get("", "job_status")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let request_id: String = job
            .try_get("", "request_id")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let request_status: String = job
            .try_get("", "request_status")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let slug: String = job
            .try_get("", "slug")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let version: String = job
            .try_get("", "version")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let artifact_origin = ModulePublicationArtifactOrigin::parse(
            &job.try_get::<String>("", "artifact_origin")
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?,
        )
        .ok_or(ModuleGovernanceError::PublishRequestArtifactOriginUnclassified)?;
        let attempt_number: i32 = job
            .try_get("", "attempt_number")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let queue_reason: String = job
            .try_get("", "queue_reason")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let (terminal_job_status, terminal_event_type, terminal_request_status) =
            match command.outcome {
                ModuleValidationJobResultOutcome::Passed => {
                    ("succeeded", "validation_job_succeeded", "approved")
                }
                ModuleValidationJobResultOutcome::Failed => {
                    ("failed", "validation_job_failed", "rejected")
                }
            };
        let claimed_revision =
            require_validation_job_claim(&job, &command.claim_token, &command.actor_principal)?;
        let warnings = dedupe_validation_messages(command.warnings.clone());
        let errors = dedupe_validation_messages(command.errors.clone());
        let result_receipt = serde_json::json!({
            "expected_request_revision": command.expected_request_revision,
            "outcome": command.outcome,
            "warnings": warnings,
            "errors": errors,
            "automated_checks": automated_checks,
        });
        if job_status != "running" {
            if job_status == terminal_job_status
                && optional_json_text(&job, "result_receipt")?.as_ref() == Some(&result_receipt)
            {
                tx.commit()
                    .await
                    .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
                return Ok(request_id);
            }
            return Err(ModuleGovernanceError::ValidationJobNotRunning(job_status));
        }
        if request_status != "validating" {
            return Err(ModuleGovernanceError::ValidationJobRequestStateMismatch(
                request_status,
            ));
        }
        let current_revision: i64 = job
            .try_get("", "request_revision")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        if command.expected_request_revision != current_revision {
            return Err(ModuleGovernanceError::PublishRequestRevisionConflict {
                expected: command.expected_request_revision,
                current: current_revision,
            });
        }

        require_live_validation_job_lease(&tx, backend, &command.validation_job_id).await?;
        require_claimed_result_revision(
            &tx,
            backend,
            ClaimedEvidenceRevision {
                request_id: &request_id,
                origin: artifact_origin,
                claimed: claimed_revision,
                expected: command.expected_request_revision,
                job_id: &command.validation_job_id,
                actor: &command.actor_principal,
            },
        )
        .await?;
        if artifact_origin == ModulePublicationArtifactOrigin::ExternalPrebuilt
            && command.outcome == ModuleValidationJobResultOutcome::Passed
        {
            let proof = current_platform_admission_sql(artifact_origin, "e", "r");
            if tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM registry_publication_evidence e JOIN registry_publish_requests r ON r.id=e.request_id WHERE r.id={} AND e.validation_job_id={} AND ({proof}) LIMIT 1", mark(1), mark(2)),
                vec![request_id.clone().into(), command.validation_job_id.clone().into()],
            )).await.map_err(store_error)?.is_none() {
                return Err(ModuleGovernanceError::PublishRequestMissingExternalPlatformAdmission);
            }
        }
        let live_lease = validation_job_lease_live_sql(backend, "");
        let last_error = errors.first().cloned();
        let actor = validation_stage_actor_label(&command.actor_principal)?;
        let request_updated = match command.outcome {
            ModuleValidationJobResultOutcome::Passed => tx.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("UPDATE registry_publish_requests SET status = 'approved', validation_warnings = {}, validation_errors = {}, rejected_by_principal = NULL, rejection_reason = NULL, validated_at = {now}, approved_by_principal = {}, approved_at = {now}, revision = revision + 1, updated_at = {now} WHERE id = {} AND status = 'validating' AND revision = {}", mark(1), mark(2), mark(3), mark(4), mark(5)),
                vec![Value::Json(Some(Box::new(serde_json::json!(warnings.clone())))), Value::Json(Some(Box::new(serde_json::json!([])))), Value::Json(Some(Box::new(command.actor_principal.clone()))), request_id.clone().into(), command.expected_request_revision.into()],
            )),
            ModuleValidationJobResultOutcome::Failed => tx.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("UPDATE registry_publish_requests SET status = 'rejected', validation_warnings = {}, validation_errors = {}, rejected_by_principal = {}, rejection_reason = {}, validated_at = {now}, approved_by_principal = NULL, approved_at = NULL, published_at = NULL, revision = revision + 1, updated_at = {now} WHERE id = {} AND status = 'validating' AND revision = {}", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6)),
                vec![Value::Json(Some(Box::new(serde_json::json!(warnings.clone())))), Value::Json(Some(Box::new(serde_json::json!(errors.clone())))), Value::Json(Some(Box::new(command.actor_principal.clone()))), last_error.clone().into(), request_id.clone().into(), command.expected_request_revision.into()],
            )),
        }.await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        if request_updated.rows_affected() != 1 {
            return Err(publish_request_revision_conflict(
                &tx,
                backend,
                &request_id,
                command.expected_request_revision,
            )
            .await?);
        }
        let job_updated = tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("UPDATE registry_validation_jobs SET status = {}, finished_at = {now}, last_error = {}, updated_at = {now}, result_receipt = {} WHERE id = {} AND status = 'running' AND ({live_lease})", mark(1), mark(2), mark(3), mark(4)),
            vec![terminal_job_status.into(), last_error.clone().into(), result_receipt.to_string().into(), command.validation_job_id.clone().into()],
        )).await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        if job_updated.rows_affected() != 1 {
            return Err(ModuleGovernanceError::ValidationJobNotRunning(
                "concurrently changed".to_string(),
            ));
        }

        let mut stage_details = Vec::new();
        let mut follow_up_gates = Vec::new();
        if command.outcome == ModuleValidationJobResultOutcome::Passed {
            let platform_build_staged = artifact_origin
                == ModulePublicationArtifactOrigin::PlatformBuilt
                && tx
                    .query_one_raw(Statement::from_sql_and_values(
                        backend.db_backend(),
                        format!(
                            "SELECT 1 FROM registry_publish_build_staging stage JOIN registry_publish_requests request ON request.id = stage.request_id WHERE stage.request_id = {} AND ({current_stage}) LIMIT 1",
                            mark(1), current_stage = current_publication_stage_sql(ModulePublicationArtifactOrigin::PlatformBuilt, "stage", "request")
                        ),
                        vec![request_id.clone().into()],
                    ))
                    .await
                    .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?
                    .is_some();
            let external_supply_chain_evidence_current = artifact_origin
                == ModulePublicationArtifactOrigin::ExternalPrebuilt
                && external_prebuilt_supply_chain_evidence(&tx, backend, &request_id)
                    .await?
                    .is_some();
            let alloy_supply_chain_evidence_current = artifact_origin
                == ModulePublicationArtifactOrigin::AlloyAuthored
                && alloy_authored_supply_chain_evidence(&tx, backend, &request_id)
                    .await?
                    .is_some();
            for stage in publication_follow_up_stages(artifact_origin) {
                let stage_key = stage.key;
                let latest_stage = tx.query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!("SELECT status FROM registry_validation_stages WHERE request_id = {} AND stage_key = {} ORDER BY attempt_number DESC, created_at DESC, id DESC LIMIT 1", mark(1), mark(2)),
                    vec![request_id.clone().into(), stage_key.into()],
                )).await.map_err(store_error)?;
                let latest_status = latest_stage
                    .as_ref()
                    .map(|row| row.try_get::<String>("", "status"))
                    .transpose()
                    .map_err(store_error)?;
                let initially_passed = stage.runner_kind == "owner_evidence"
                    && (platform_build_staged
                        || external_supply_chain_evidence_current
                        || alloy_supply_chain_evidence_current);
                let witness = if initially_passed {
                    Some(require_publication_stage_witness(&tx, backend, &request_id).await?)
                } else {
                    None
                };
                let status = if initially_passed { "passed" } else { "queued" };
                let (detail, pass_reason_code) = match (
                    artifact_origin,
                    initially_passed,
                ) {
                    (ModulePublicationArtifactOrigin::PlatformBuilt, true) => (
                        format!(
                            "Platform build evidence satisfied validation stage '{stage_key}'."
                        ),
                        Some(artifact_origin.owner_evidence_pass_reason_code()),
                    ),
                    (ModulePublicationArtifactOrigin::ExternalPrebuilt, true) => (
                        "External provenance, quarantine, author-signature, and admitted signature/SBOM/SLSA/vulnerability evidence satisfied the security policy stage."
                            .to_string(),
                        Some(artifact_origin.owner_evidence_pass_reason_code()),
                    ),
                    (ModulePublicationArtifactOrigin::AlloyAuthored, true) => (
                        "Reviewed Alloy source, capability-free production sandbox smoke, author-signature, and exact platform-admission evidence satisfied the security policy stage."
                            .to_string(),
                        Some(artifact_origin.owner_evidence_pass_reason_code()),
                    ),
                    _ => (
                        follow_up_validation_stage_detail(stage_key).to_string(),
                        None,
                    ),
                };
                if latest_status
                    .as_deref()
                    .is_some_and(|status| matches!(status, "queued" | "running"))
                {
                    if let Some(reason_code) = pass_reason_code {
                        pass_owner_evidence_validation_stage(
                            &self.infrastructure,
                            &tx,
                            backend,
                            OwnerEvidenceStage {
                                request_id: &request_id,
                                slug: &slug,
                                version: &version,
                                stage_key,
                                actor_principal: &command.actor_principal,
                                detail: &detail,
                                reason_code,
                            },
                        )
                        .await?;
                    }
                    continue;
                }
                let prior_attempt = tx.query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!("SELECT CAST(COALESCE(MAX(attempt_number), 0) AS BIGINT) AS attempt_number FROM registry_validation_stages WHERE request_id = {} AND stage_key = {}", mark(1), mark(2)),
                    vec![request_id.clone().into(), stage_key.into()],
                )).await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?.ok_or_else(|| ModuleGovernanceError::Store("missing validation stage attempt aggregate".to_string()))?;
                let attempt_number = prior_attempt
                    .try_get::<i64>("", "attempt_number")
                    .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
                let attempt_number = next_attempt_number(attempt_number)?;
                let stage_id = self.infrastructure.prefixed_id("rvs");
                let started_at = if initially_passed { now } else { "NULL" };
                let finished_at = if initially_passed { now } else { "NULL" };
                let runner_kind = if initially_passed {
                    None
                } else {
                    Some(stage.runner_kind.to_string())
                };
                tx.execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!("INSERT INTO registry_validation_stages (id, request_id, slug, version, stage_key, status, triggered_by, queue_reason, attempt_number, detail, started_at, finished_at, last_error, claim_id, claimed_by, claim_expires_at, last_heartbeat_at, runner_kind, created_at, updated_at) VALUES ({}, {}, {}, {}, {}, {}, {}, 'validation_passed', {}, {}, {started_at}, {finished_at}, NULL, NULL, NULL, NULL, NULL, {}, {now}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6), mark(7), mark(8), mark(9), mark(10)),
                    vec![stage_id.clone().into(), request_id.clone().into(), slug.clone().into(), version.clone().into(), stage_key.into(), status.into(), actor.clone().into(), attempt_number.into(), detail.clone().into(), runner_kind.into()],
                )).await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
                let stage_value = serde_json::json!({"stage_id":stage_id,"stage_key":stage_key,"status":status,"detail":detail,"attempt_number":attempt_number,"queue_reason":"validation_passed","runner_kind":stage.runner_kind,"started_at":serde_json::Value::Null,"finished_at":serde_json::Value::Null,"attachment_revision":witness.map(|w| w.attachment_revision),"stage_revision":witness.map(|w| w.stage_revision)});
                stage_details.push(stage_value.clone());
                let stage_event_type = if initially_passed {
                    "validation_stage_passed"
                } else {
                    "validation_stage_queued"
                };
                let gate_event_type = if initially_passed {
                    "follow_up_gate_passed"
                } else {
                    "follow_up_gate_queued"
                };
                let gate_status = if initially_passed {
                    "passed"
                } else {
                    "pending"
                };
                follow_up_gates.push(serde_json::json!({
                    "key": stage_key,
                    "status": gate_status,
                    "detail": detail,
                    "runner_kind": stage.runner_kind,
                    "attachment_revision": witness.map(|w| w.attachment_revision),
                    "stage_revision": witness.map(|w| w.stage_revision),
                }));
                for (event_type, details) in [
                    (
                        stage_event_type,
                        serde_json::json!({"stage_id":stage_id,"stage_key":stage_key,"status":status,"detail":detail,"attempt_number":attempt_number,"queue_reason":"validation_passed","request_status":"approved","version":version,"runner_kind":stage.runner_kind,"reason_code":pass_reason_code,"attachment_revision":witness.map(|w| w.attachment_revision),"stage_revision":witness.map(|w| w.stage_revision),"started_at":serde_json::Value::Null,"finished_at":serde_json::Value::Null}),
                    ),
                    (
                        gate_event_type,
                        serde_json::json!({"stage_key":stage_key,"status":gate_status,"detail":detail,"reason_code":pass_reason_code,"attachment_revision":witness.map(|w| w.attachment_revision),"stage_revision":witness.map(|w| w.stage_revision)}),
                    ),
                ] {
                    tx.execute_raw(Statement::from_sql_and_values(
                        backend.db_backend(),
                        format!("INSERT INTO registry_governance_events (id, slug, request_id, release_id, event_type, actor_principal, publisher_principal, details, created_at) VALUES ({}, {}, {}, NULL, {}, {}, NULL, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6)),
                        vec![self.infrastructure.prefixed_id("rge").into(), slug.clone().into(), request_id.clone().into(), event_type.into(), Value::Json(Some(Box::new(command.actor_principal.clone()))), Value::Json(Some(Box::new(details)))],
                    )).await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
                }
            }
        }
        let result_event = match command.outcome {
            ModuleValidationJobResultOutcome::Passed => (
                "validation_passed",
                serde_json::json!({"version":version,"status":"approved","warnings":warnings,"automated_checks":automated_checks,"follow_up_gates":follow_up_gates,"validation_stages":stage_details}),
            ),
            ModuleValidationJobResultOutcome::Failed => (
                "validation_failed",
                serde_json::json!({"version":version,"status":"rejected","reason":last_error,"warnings":warnings,"errors":errors,"automated_checks":automated_checks}),
            ),
        };
        for (event_type, details) in [
            result_event,
            (
                terminal_event_type,
                serde_json::json!({"job_id":command.validation_job_id,"attempt_number":attempt_number,"queue_reason":queue_reason,"request_status":terminal_request_status,"version":version,"error":last_error}),
            ),
        ] {
            tx.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("INSERT INTO registry_governance_events (id, slug, request_id, release_id, event_type, actor_principal, publisher_principal, details, created_at) VALUES ({}, {}, {}, NULL, {}, {}, NULL, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6)),
                vec![self.infrastructure.prefixed_id("rge").into(), slug.clone().into(), request_id.clone().into(), event_type.into(), Value::Json(Some(Box::new(command.actor_principal.clone()))), Value::Json(Some(Box::new(details)))],
            )).await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        }
        require_live_validation_job_lease(&tx, backend, &command.validation_job_id).await?;
        tx.commit()
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        Ok(request_id)
    }

    /// Records an in-flight worker retry observation as an owner-owned audit
    /// fact. It does not change the job or request state.
    pub async fn record_validation_job_retry(
        &self,
        command: ModuleValidationJobRetryCommand,
    ) -> Result<(), ModuleGovernanceError> {
        command.validate()?;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.now_sql();
        let fenced_request = lock_validation_request(
            &tx,
            backend,
            ValidationRequestLocator::JobId,
            &command.validation_job_id,
        )
        .await?
        .ok_or(ModuleGovernanceError::ValidationJobNotFound)?;
        let child_lock = validation_child_lock(backend, ValidationRequestLocator::JobId);
        let job = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT j.claim_token, j.claim_actor, j.claim_request_revision, j.retry_attempt, j.retry_after_seconds, j.status, j.attempt_number, r.id AS request_id, r.slug, r.version, r.status AS request_status, r.revision AS request_revision FROM registry_validation_jobs j JOIN registry_publish_requests r ON r.id = j.request_id WHERE j.id = {} AND r.id = {}{child_lock}", mark(1), mark(2)),
            vec![command.validation_job_id.clone().into(), fenced_request.into()],
        )).await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?.ok_or(ModuleGovernanceError::ValidationJobNotFound)?;
        let status: String = job
            .try_get("", "status")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        if status != "running" {
            return Err(ModuleGovernanceError::ValidationJobNotRunning(status));
        }
        let request_id: String = job
            .try_get("", "request_id")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let slug: String = job
            .try_get("", "slug")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let version: String = job
            .try_get("", "version")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let request_status: String = job
            .try_get("", "request_status")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let claim_revision =
            require_validation_job_claim(&job, &command.claim_token, &command.actor_principal)?;
        let current_revision: i64 = required_column(&job, "request_revision")?;
        if request_status != "validating"
            || current_revision != claim_revision
            || command.expected_request_revision != claim_revision
        {
            return Err(ModuleGovernanceError::ValidationJobRequestStateMismatch(
                request_status,
            ));
        }
        require_live_validation_job_lease(&tx, backend, &command.validation_job_id).await?;
        let prior_attempt: i64 = required_column(&job, "retry_attempt")?;
        let prior_delay: Option<i64> = job
            .try_get("", "retry_after_seconds")
            .map_err(store_error)?;
        let attempt = i64::from(command.attempt);
        let delay = command
            .retry_after_seconds
            .map(i64::try_from)
            .transpose()
            .map_err(store_error)?;
        if prior_attempt == attempt && prior_delay == delay {
            tx.commit().await.map_err(store_error)?;
            return Ok(());
        }
        if attempt != prior_attempt + 1 || (prior_attempt != 0 && prior_delay.is_none()) {
            return Err(ModuleGovernanceError::InvalidValidationJobRetryCommand);
        }
        let live = validation_job_lease_live_sql(backend, "");
        let updated = tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("UPDATE registry_validation_jobs SET retry_attempt={}, retry_after_seconds={} WHERE id={} AND status='running' AND ({live}) AND retry_attempt={}", mark(1), mark(2), mark(3), mark(4)),
            vec![attempt.into(), delay.into(), command.validation_job_id.clone().into(), prior_attempt.into()],
        )).await.map_err(store_error)?;
        if updated.rows_affected() != 1 {
            return Err(ModuleGovernanceError::ValidationJobNotRunning(
                "retry claim lost".to_string(),
            ));
        }
        let job_attempt: i32 = job
            .try_get("", "attempt_number")
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let event_type = if command.retry_after_seconds.is_some() {
            "validation_retry_scheduled"
        } else {
            "validation_retry_exhausted"
        };
        let mut details = serde_json::json!({
            "job_id": command.validation_job_id,
            "job_attempt": job_attempt,
            "version": version,
            "status": request_status,
            "attempt": command.attempt,
            "error": VALIDATION_JOB_RETRY_ERROR,
        });
        if let Some(retry_after_seconds) = command.retry_after_seconds {
            details["next_attempt"] = serde_json::json!(command.attempt + 1);
            details["retry_after_seconds"] = serde_json::json!(retry_after_seconds);
        } else {
            details["max_attempts"] = serde_json::json!(command.attempt);
        }
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO registry_governance_events (id, slug, request_id, release_id, event_type, actor_principal, publisher_principal, details, created_at) VALUES ({}, {}, {}, NULL, {}, {}, NULL, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6)),
            vec![self.infrastructure.prefixed_id("rge").into(), slug.into(), request_id.into(), event_type.into(), Value::Json(Some(Box::new(command.actor_principal))), Value::Json(Some(Box::new(details)))],
        )).await.map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        require_live_validation_job_lease(&tx, backend, &command.validation_job_id).await?;
        tx.commit()
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        Ok(())
    }
}
