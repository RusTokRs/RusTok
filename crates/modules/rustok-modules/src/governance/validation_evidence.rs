//! Owner validation stage evidence passes and transition detail contracts.

use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement, Value};

use super::helpers::*;
use super::receipts::{
    current_attachment_revision_sql, current_publication_stage_revision_sql,
    require_publication_stage_witness,
};
use super::*;

/// Correlated predicate for a stage row aliased as `s`. A passed status
/// alone is not proof: historical manual/remote results used the same row
/// status and cleared runner_kind. Even an exact old owner pass cannot
/// survive a different staging occurrence or same-byte reattachment.
pub(crate) fn owner_evidence_pass_exists_sql(backend: SupportedBackend) -> String {
    let json_text = |key: &str| match backend {
        SupportedBackend::Postgres => format!("e.details ->> '{key}'"),
        SupportedBackend::Sqlite => format!("CAST(json_extract(e.details, '$.{key}') AS TEXT)"),
    };
    let reason = json_text("reason_code");
    let attachment = json_text("attachment_revision");
    let stage_revision = json_text("stage_revision");
    let mut eligible = Vec::new();
    for origin in ModulePublicationArtifactOrigin::ALL {
        for stage in publication_follow_up_stages(origin) {
            if stage.runner_kind == "owner_evidence" {
                eligible.push(format!(
                    "(r.artifact_origin = '{}' AND s.stage_key = '{}' AND {reason} = '{}' AND {stage_revision} = CAST({current_stage} AS TEXT))",
                    origin.as_str(),
                    stage.key,
                    origin.owner_evidence_pass_reason_code(),
                    current_stage = current_publication_stage_revision_sql(origin, "r"),
                ));
            }
        }
    }
    let policy = if eligible.is_empty() {
        "1 = 0".to_string()
    } else {
        eligible.join(" OR ")
    };
    format!(
        "EXISTS (SELECT 1 FROM registry_governance_events e JOIN registry_publish_requests r ON r.id = e.request_id          WHERE e.request_id = s.request_id AND e.event_type = 'validation_stage_passed'            AND {stage_id} = CAST(s.id AS TEXT) AND {stage_key} = s.stage_key            AND {attempt} = CAST(s.attempt_number AS TEXT) AND {status} = 'passed'            AND {runner} = 'owner_evidence' AND {attachment} = CAST({current_attachment} AS TEXT) AND ({policy}))",
        current_attachment = current_attachment_revision_sql("r"),
        stage_id = json_text("stage_id"),
        stage_key = json_text("stage_key"),
        attempt = json_text("attempt_number"),
        status = json_text("status"),
        runner = json_text("runner_kind"),
    )
}

pub(crate) fn effective_validation_stage_status(
    stage: PublicationFollowUpStage,
    recorded_status: &str,
    owner_pass_proven: bool,
) -> &'static str {
    if stage.runner_kind == "owner_evidence" && recorded_status == "passed" && !owner_pass_proven {
        return "blocked";
    }
    match recorded_status {
        "queued" => "queued",
        "running" => "running",
        "passed" => "passed",
        "failed" => "failed",
        _ => "blocked",
    }
}

pub(crate) fn validation_stage_actor_label(
    principal: &serde_json::Value,
) -> Result<String, ModuleGovernanceError> {
    principal
        .get("id")
        .or_else(|| principal.get("subject"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .ok_or(ModuleGovernanceError::InvalidValidationStageReportCommand)
}

pub(crate) struct OwnerEvidenceStage<'a> {
    pub(crate) request_id: &'a str,
    pub(crate) slug: &'a str,
    pub(crate) version: &'a str,
    pub(crate) stage_key: &'a str,
    pub(crate) actor_principal: &'a serde_json::Value,
    pub(crate) detail: &'a str,
    pub(crate) reason_code: &'a str,
}

pub(crate) async fn pass_owner_evidence_validation_stage(
    infrastructure: &ControlPlaneInfrastructure,
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    stage: OwnerEvidenceStage<'_>,
) -> Result<(), ModuleGovernanceError> {
    let OwnerEvidenceStage {
        request_id,
        slug,
        version,
        stage_key,
        actor_principal,
        detail,
        reason_code,
    } = stage;
    let mark = |n| backend.placeholder(n);
    let now = backend.now_sql();
    let Some(stage) = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT s.id, s.status, s.attempt_number, s.queue_reason, s.runner_kind, \
                        {proof} AS owner_pass_proven \
                 FROM registry_validation_stages s WHERE s.request_id = {} AND s.stage_key = {} \
                 ORDER BY s.attempt_number DESC, s.created_at DESC, s.id DESC LIMIT 1",
                mark(1),
                mark(2),
                proof = owner_evidence_pass_exists_sql(backend),
            ),
            vec![request_id.to_string().into(), stage_key.to_string().into()],
        ))
        .await
        .map_err(store_error)?
    else {
        // Origin evidence may be recorded before artifact validation finishes.
        // The later validation transaction creates the stage from the same
        // durable owner facts.
        return Ok(());
    };
    let witness = require_publication_stage_witness(tx, backend, request_id).await?;
    let status: String = stage.try_get("", "status").map_err(store_error)?;
    if status == "passed"
        && stage
            .try_get::<bool>("", "owner_pass_proven")
            .map_err(store_error)?
    {
        return Ok(());
    }
    let runner_kind: Option<String> = stage.try_get("", "runner_kind").map_err(store_error)?;
    let prior_attempt: i32 = stage.try_get("", "attempt_number").map_err(store_error)?;
    let prior_queue_reason: String = stage.try_get("", "queue_reason").map_err(store_error)?;
    let detail = detail.to_string();
    // A previous terminal or non-owner attempt is history, not a witness.
    // Close obsolete work before inserting a fresh evidence-owned attempt.
    let new_attempt = matches!(status.as_str(), "failed" | "passed")
        || runner_kind.as_deref() != Some("owner_evidence");
    let (stage_id, attempt_number, queue_reason) = if new_attempt {
        if matches!(status.as_str(), "queued" | "running") {
            let obsolete_id: String = stage.try_get("", "id").map_err(store_error)?;
            let retired = tx.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("UPDATE registry_validation_stages SET status = 'blocked', detail = 'Superseded by origin-specific owner evidence.', finished_at = {now}, claim_id = NULL, claimed_by = NULL, claim_expires_at = NULL, last_heartbeat_at = NULL, runner_kind = NULL, updated_at = {now} WHERE id = {} AND status IN ('queued', 'running')", mark(1)),
                vec![obsolete_id.clone().into()],
            )).await.map_err(store_error)?;
            if retired.rows_affected() != 1 {
                return Err(ModuleGovernanceError::Store(
                    "obsolete validation attempt changed under the request lock".into(),
                ));
            }
            tx.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("INSERT INTO registry_governance_events (id, slug, request_id, release_id, event_type, actor_principal, publisher_principal, details, created_at) VALUES ({}, {}, {}, NULL, 'validation_stage_blocked', {}, NULL, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5)),
                vec![infrastructure.prefixed_id("rge").into(), slug.to_string().into(), request_id.to_string().into(),
                    Value::Json(Some(Box::new(actor_principal.clone()))),
                    Value::Json(Some(Box::new(serde_json::json!({"stage_id":obsolete_id,"stage_key":stage_key,"attempt_number":prior_attempt,"status":"blocked","reason_code":"remote_stage_policy_changed","detail":"Superseded by origin-specific owner evidence."}))))],
            )).await.map_err(store_error)?;
        }
        let stage_id = infrastructure.prefixed_id("rvs");
        let attempt_number = next_attempt_number(i64::from(prior_attempt))?;
        let queue_reason = reason_code.to_string();
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO registry_validation_stages \
                 (id, request_id, slug, version, stage_key, status, triggered_by, queue_reason, \
                  attempt_number, detail, started_at, finished_at, last_error, claim_id, claimed_by, \
                  claim_expires_at, last_heartbeat_at, runner_kind, created_at, updated_at) \
                 VALUES ({}, {}, {}, {}, {}, 'passed', {}, {}, {}, {}, {now}, {now}, NULL, NULL, \
                         NULL, NULL, NULL, NULL, {now}, {now})",
                mark(1), mark(2), mark(3), mark(4), mark(5), mark(6), mark(7), mark(8), mark(9),
            ),
            vec![
                stage_id.clone().into(),
                request_id.to_string().into(),
                slug.to_string().into(),
                version.to_string().into(),
                stage_key.to_string().into(),
                validation_stage_actor_label(actor_principal)?.into(),
                queue_reason.clone().into(),
                attempt_number.into(),
                detail.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
        (stage_id, attempt_number, queue_reason)
    } else {
        let stage_id: String = stage.try_get("", "id").map_err(store_error)?;
        let updated = tx
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE registry_validation_stages SET status = 'passed', detail = {}, \
                     last_error = NULL, started_at = COALESCE(started_at, {now}), \
                     finished_at = {now}, claim_id = NULL, claimed_by = NULL, \
                     claim_expires_at = NULL, last_heartbeat_at = NULL, runner_kind = NULL, \
                     updated_at = {now} WHERE id = {} AND status IN ('queued', 'running', 'blocked') \
                     AND runner_kind = 'owner_evidence'",
                    mark(1),
                    mark(2),
                ),
                vec![detail.clone().into(), stage_id.clone().into()],
            ))
            .await
            .map_err(store_error)?;
        if updated.rows_affected() != 1 {
            return Err(ModuleGovernanceError::Store(format!(
                "validation stage '{stage_key}' changed while owner evidence was applied"
            )));
        }
        (stage_id, prior_attempt, prior_queue_reason)
    };

    let actor = actor_principal.clone();
    for (event_type, details) in [
        (
            "validation_stage_passed",
            serde_json::json!({
                "stage_id": stage_id,
                "stage_key": stage_key,
                "status": "passed",
                "detail": detail,
                "attempt_number": attempt_number,
                "queue_reason": queue_reason,
                "request_status": "approved",
                "version": version,
                "reason_code": reason_code,
                "runner_kind": "owner_evidence",
                "attachment_revision": witness.attachment_revision,
                "stage_revision": witness.stage_revision,
            }),
        ),
        (
            "follow_up_gate_passed",
            serde_json::json!({
                "stage_key": stage_key,
                "status": "passed",
                "detail": detail,
                "reason_code": reason_code,
                "attachment_revision": witness.attachment_revision,
                "stage_revision": witness.stage_revision,
            }),
        ),
    ] {
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO registry_governance_events \
                 (id, slug, request_id, release_id, event_type, actor_principal, \
                  publisher_principal, details, created_at) \
                 VALUES ({}, {}, {}, NULL, {}, {}, NULL, {}, {now})",
                mark(1),
                mark(2),
                mark(3),
                mark(4),
                mark(5),
                mark(6),
            ),
            vec![
                infrastructure.prefixed_id("rge").into(),
                slug.to_string().into(),
                request_id.to_string().into(),
                event_type.into(),
                Value::Json(Some(Box::new(actor.clone()))),
                Value::Json(Some(Box::new(details))),
            ],
        ))
        .await
        .map_err(store_error)?;
    }
    Ok(())
}

pub(crate) fn follow_up_validation_stage_detail(stage_key: &str) -> &'static str {
    match stage_key {
        "compile_smoke" => "Compile smoke awaits exact platform build-worker validation evidence.",
        "targeted_tests" => "Targeted tests await exact platform build-worker validation evidence.",
        "security_policy_review" => {
            "Security and policy review await exact origin-specific owner evidence."
        }
        _ => "External follow-up gate is still pending.",
    }
}

pub(crate) fn content_free_validation_stage_detail(
    stage_key: &str,
    status: &str,
    reason_code: Option<&str>,
) -> String {
    let reason_code = reason_code.unwrap_or("not_reported");
    format!(
        "Registry validation stage '{stage_key}' entered status '{status}' with reason code '{reason_code}'."
    )
}

pub(crate) fn validation_stage_transition_allowed(
    current: &str,
    next: &str,
    stage_key: &str,
) -> Result<(), ModuleGovernanceError> {
    let allowed = match current {
        "queued" | "running" | "blocked" => {
            matches!(next, "running" | "passed" | "failed" | "blocked")
        }
        "passed" | "failed" => false,
        _ => false,
    };
    if allowed {
        return Ok(());
    }
    Err(ModuleGovernanceError::InvalidValidationStageTransition {
        stage_key: stage_key.to_string(),
        current: current.to_string(),
        next: next.to_string(),
    })
}
