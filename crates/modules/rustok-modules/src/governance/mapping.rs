//! Database row mappings, automated checks, and governance action derivation.

use sea_orm::QueryResult;

use super::helpers::*;
use super::*;

pub(crate) struct GovernanceRequestRow {
    pub(crate) snapshot: ModuleGovernanceRequestSnapshot,
    pub(crate) validated_at: Option<String>,
    pub(crate) approved_at: Option<String>,
}

pub(crate) struct GovernanceEventRow {
    pub(crate) snapshot: ModuleGovernanceEventSnapshot,
    pub(crate) details: serde_json::Value,
}

pub(crate) fn map_governance_owner_snapshot(
    row: &QueryResult,
) -> Result<ModuleGovernanceOwnerSnapshot, ModuleGovernanceError> {
    Ok(ModuleGovernanceOwnerSnapshot {
        revision: positive_governance_revision(row)?,
        owner_principal: required_json_text(row, "owner_principal")?,
        bound_by_principal: required_json_text(row, "bound_by_principal")?,
        bound_at: required_timestamp(row, "bound_at")?,
        updated_at: required_timestamp(row, "updated_at")?,
    })
}

pub(crate) fn map_governance_request_row(
    row: &QueryResult,
) -> Result<GovernanceRequestRow, ModuleGovernanceError> {
    Ok(GovernanceRequestRow {
        snapshot: ModuleGovernanceRequestSnapshot {
            id: required_column(row, "id")?,
            revision: required_column(row, "revision")?,
            slug: required_column(row, "slug")?,
            version: required_column(row, "version")?,
            status: required_column(row, "status")?,
            artifact_origin: required_column(row, "artifact_origin")?,
            requested_by_principal: required_json_text(row, "requested_by_principal")?,
            publisher_principal: optional_json_text(row, "publisher_principal")?,
            approved_by_principal: optional_json_text(row, "approved_by_principal")?,
            rejected_by_principal: optional_json_text(row, "rejected_by_principal")?,
            rejection_reason: optional_column(row, "rejection_reason")?,
            changes_requested_by_principal: optional_json_text(
                row,
                "changes_requested_by_principal",
            )?,
            changes_requested_reason: optional_column(row, "changes_requested_reason")?,
            changes_requested_reason_code: optional_column(row, "changes_requested_reason_code")?,
            changes_requested_at: optional_timestamp(row, "changes_requested_at")?,
            held_by_principal: optional_json_text(row, "held_by_principal")?,
            held_reason: optional_column(row, "held_reason")?,
            held_reason_code: optional_column(row, "held_reason_code")?,
            held_at: optional_timestamp(row, "held_at")?,
            held_from_status: optional_column(row, "held_from_status")?,
            warnings: json_string_list(optional_json_text(row, "validation_warnings")?)?,
            errors: json_string_list(optional_json_text(row, "validation_errors")?)?,
            created_at: required_timestamp(row, "created_at")?,
            updated_at: required_timestamp(row, "updated_at")?,
            published_at: optional_timestamp(row, "published_at")?,
        },
        validated_at: optional_timestamp(row, "validated_at")?,
        approved_at: optional_timestamp(row, "approved_at")?,
    })
}

pub(crate) fn map_governance_release_snapshot(
    row: &QueryResult,
) -> Result<ModuleGovernanceReleaseSnapshot, ModuleGovernanceError> {
    Ok(ModuleGovernanceReleaseSnapshot {
        revision: positive_governance_revision(row)?,
        version: required_column(row, "version")?,
        status: required_column(row, "status")?,
        publisher_principal: required_json_text(row, "publisher_principal")?,
        checksum_sha256: optional_column(row, "checksum_sha256")?,
        published_at: required_timestamp(row, "published_at")?,
        yanked_reason: optional_column(row, "yanked_reason")?,
        yanked_by_principal: optional_json_text(row, "yanked_by_principal")?,
        yanked_at: optional_timestamp(row, "yanked_at")?,
    })
}

pub(crate) fn map_governance_event_row(
    row: &QueryResult,
) -> Result<GovernanceEventRow, ModuleGovernanceError> {
    let details = optional_json_text(row, "details")?.unwrap_or(serde_json::Value::Null);
    Ok(GovernanceEventRow {
        snapshot: ModuleGovernanceEventSnapshot {
            id: required_column(row, "id")?,
            event_type: required_column(row, "event_type")?,
            actor_principal: required_json_text(row, "actor_principal")?,
            publisher_principal: optional_json_text(row, "publisher_principal")?,
            payload: governance_event_payload(&details),
            created_at: required_timestamp(row, "created_at")?,
        },
        details,
    })
}

pub(crate) fn derive_governance_validation_stages(
    latest_request: Option<&GovernanceRequestRow>,
    recent_events: &[GovernanceEventRow],
    stage_rows: &[QueryResult],
) -> Result<Vec<ModuleGovernanceValidationStageSnapshot>, ModuleGovernanceError> {
    let Some(request) = latest_request else {
        return Ok(Vec::new());
    };
    let origin = ModulePublicationArtifactOrigin::parse(&request.snapshot.artifact_origin)
        .ok_or_else(|| {
            ModuleGovernanceError::InvalidLifecycleArtifactOrigin(
                request.snapshot.artifact_origin.clone(),
            )
        })?;
    let required_stages = publication_follow_up_stages(origin);
    let mut latest_by_key = std::collections::HashMap::new();
    for row in stage_rows {
        let key: String = required_column(row, "stage_key")?;
        latest_by_key.entry(key).or_insert(row);
    }

    let mut snapshots = Vec::new();
    for required_stage in required_stages {
        if let Some(row) = latest_by_key.get(required_stage.key) {
            snapshots.push(map_governance_validation_stage_row(row, *required_stage)?);
            continue;
        }

        if let Some(event) = recent_events.iter().find(|event| {
            matches!(
                event.snapshot.event_type.as_str(),
                "follow_up_gate_queued" | "follow_up_gate_passed" | "follow_up_gate_failed"
            ) && event
                .details
                .get("stage_key")
                .and_then(serde_json::Value::as_str)
                == Some(required_stage.key)
        }) {
            let status = event
                .details
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(match event.snapshot.event_type.as_str() {
                    "follow_up_gate_passed" => "passed",
                    "follow_up_gate_failed" => "failed",
                    _ => "queued",
                });
            snapshots.push(governance_validation_stage_snapshot(
                *required_stage,
                if status.eq_ignore_ascii_case("pending") {
                    "queued"
                } else {
                    status
                },
                event
                    .details
                    .get("detail")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_else(|| governance_gate_detail(required_stage.key)),
                0,
                event.snapshot.created_at.clone(),
                None,
                None,
            ));
            continue;
        }

        if matches!(request.snapshot.status.as_str(), "approved" | "published") {
            snapshots.push(governance_validation_stage_snapshot(
                *required_stage,
                "queued",
                governance_gate_detail(required_stage.key),
                0,
                request
                    .validated_at
                    .as_ref()
                    .or(request.approved_at.as_ref())
                    .cloned()
                    .unwrap_or_default(),
                None,
                None,
            ));
        }
    }
    Ok(snapshots)
}

pub(crate) fn map_governance_validation_stage_row(
    row: &QueryResult,
    stage: PublicationFollowUpStage,
) -> Result<ModuleGovernanceValidationStageSnapshot, ModuleGovernanceError> {
    Ok(governance_validation_stage_snapshot(
        stage,
        &required_column::<String>(row, "status")?,
        &required_column::<String>(row, "detail")?,
        required_column(row, "attempt_number")?,
        required_timestamp(row, "updated_at")?,
        optional_timestamp(row, "started_at")?,
        optional_timestamp(row, "finished_at")?,
    ))
}

pub(crate) fn governance_validation_stage_snapshot(
    stage: PublicationFollowUpStage,
    status: &str,
    detail: &str,
    attempt_number: i32,
    updated_at: String,
    started_at: Option<String>,
    finished_at: Option<String>,
) -> ModuleGovernanceValidationStageSnapshot {
    let key = stage.key;
    let owner_evidence = stage.runner_kind == "owner_evidence";
    ModuleGovernanceValidationStageSnapshot {
        key: key.to_string(),
        status: status.to_string(),
        detail: detail.to_string(),
        attempt_number,
        updated_at,
        started_at,
        finished_at,
        execution_mode: stage.runner_kind.to_string(),
        runnable: !owner_evidence,
        requires_manual_confirmation: stage.runner_kind == "manual_review",
        allowed_terminal_reason_codes: if owner_evidence {
            Vec::new()
        } else {
            REGISTRY_VALIDATION_STAGE_REASON_CODES
                .iter()
                .map(|value| (*value).to_string())
                .collect()
        },
        suggested_pass_reason_code: (!owner_evidence)
            .then(|| governance_stage_pass_reason_code(key))
            .flatten()
            .map(str::to_string),
        suggested_failure_reason_code: (!owner_evidence)
            .then(|| governance_stage_failure_reason_code(key))
            .flatten()
            .map(str::to_string),
        suggested_blocked_reason_code: (!owner_evidence)
            .then(|| governance_stage_blocked_reason_code(key))
            .flatten()
            .map(str::to_string),
    }
}

pub(crate) fn derive_governance_follow_up_gates(
    latest_request: Option<&GovernanceRequestRow>,
    recent_events: &[GovernanceEventRow],
    validation_stages: &[ModuleGovernanceValidationStageSnapshot],
) -> Result<Vec<ModuleGovernanceGateSnapshot>, ModuleGovernanceError> {
    if !validation_stages.is_empty() {
        return Ok(validation_stages
            .iter()
            .map(|stage| ModuleGovernanceGateSnapshot {
                key: stage.key.clone(),
                status: if stage.status == "queued" {
                    "pending".to_string()
                } else {
                    stage.status.clone()
                },
                detail: stage.detail.clone(),
                updated_at: stage.updated_at.clone(),
            })
            .collect());
    }

    let Some(request) = latest_request else {
        return Ok(Vec::new());
    };
    let origin = ModulePublicationArtifactOrigin::parse(&request.snapshot.artifact_origin)
        .ok_or_else(|| {
            ModuleGovernanceError::InvalidLifecycleArtifactOrigin(
                request.snapshot.artifact_origin.clone(),
            )
        })?;
    let mut gates = Vec::new();
    for required_stage in publication_follow_up_stages(origin) {
        if let Some(event) = recent_events.iter().find(|event| {
            matches!(
                event.snapshot.event_type.as_str(),
                "follow_up_gate_queued" | "follow_up_gate_passed" | "follow_up_gate_failed"
            ) && event
                .details
                .get("stage_key")
                .and_then(serde_json::Value::as_str)
                == Some(required_stage.key)
        }) {
            let status = event
                .details
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(match event.snapshot.event_type.as_str() {
                    "follow_up_gate_passed" => "passed",
                    "follow_up_gate_failed" => "failed",
                    _ => "pending",
                });
            gates.push(ModuleGovernanceGateSnapshot {
                key: required_stage.key.to_string(),
                status: status.to_string(),
                detail: event
                    .details
                    .get("detail")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_else(|| governance_gate_detail(required_stage.key))
                    .to_string(),
                updated_at: event.snapshot.created_at.clone(),
            });
        } else if matches!(request.snapshot.status.as_str(), "approved" | "published") {
            gates.push(ModuleGovernanceGateSnapshot {
                key: required_stage.key.to_string(),
                status: "pending".to_string(),
                detail: governance_gate_detail(required_stage.key).to_string(),
                updated_at: request
                    .validated_at
                    .as_ref()
                    .or(request.approved_at.as_ref())
                    .cloned()
                    .unwrap_or_default(),
            });
        }
    }
    Ok(gates)
}

pub(crate) fn derive_governance_request_actions(
    request: &ModuleGovernanceRequestSnapshot,
    authorization: &ModuleGovernanceRequestAuthorizationSnapshot,
    approval_override_required: bool,
    rejected_retry_allowed: bool,
    can_approve: bool,
) -> Vec<ModuleGovernanceAction> {
    let can_manage = authorization.can_manage;
    let can_review = authorization.can_review;
    let mut actions = Vec::new();

    if can_manage && matches!(request.status.as_str(), "draft" | "changes_requested") {
        actions.push(governance_action(
            "upload_artifact",
            false,
            false,
            &[],
            false,
        ));
    }
    if can_manage
        && (matches!(request.status.as_str(), "artifact_uploaded" | "submitted")
            || (request.status == "rejected" && rejected_retry_allowed))
    {
        actions.push(governance_action("validate", false, false, &[], false));
    }
    if can_approve && request.status == "approved" {
        actions.push(governance_action(
            "approve",
            approval_override_required,
            approval_override_required,
            if approval_override_required {
                REGISTRY_APPROVE_OVERRIDE_REASON_CODES
            } else {
                &[]
            },
            false,
        ));
    }
    if can_review && request.status == "approved" {
        actions.push(governance_action(
            "request_changes",
            true,
            true,
            REGISTRY_REQUEST_CHANGES_REASON_CODES,
            false,
        ));
    }
    if can_review
        && matches!(
            request.status.as_str(),
            "submitted" | "approved" | "changes_requested"
        )
    {
        actions.push(governance_action(
            "hold",
            true,
            true,
            REGISTRY_HOLD_REASON_CODES,
            false,
        ));
    }
    if can_review && request.status == "on_hold" {
        actions.push(governance_action(
            "resume",
            true,
            true,
            REGISTRY_RESUME_REASON_CODES,
            false,
        ));
    }
    if can_review
        && !matches!(
            request.status.as_str(),
            "rejected" | "published" | "on_hold"
        )
    {
        actions.push(governance_action(
            "reject",
            true,
            true,
            REGISTRY_REJECT_REASON_CODES,
            true,
        ));
    }
    actions
}

pub(crate) fn governance_actor_can_manage_request(
    request: &ModuleGovernanceRequestSnapshot,
    owner_binding: Option<&ModuleGovernanceOwnerSnapshot>,
    actor: Option<&ModuleGovernanceActorContext>,
) -> bool {
    actor.is_some_and(|actor| {
        governance_actor_can_manage_request_principals(
            &request.requested_by_principal,
            request.publisher_principal.as_ref(),
            owner_binding.map(|owner| &owner.owner_principal),
            &actor.principal,
            actor.can_manage_modules,
        )
    })
}

pub(crate) fn governance_actor_can_manage_request_principals(
    requested_by_principal: &serde_json::Value,
    publisher_principal: Option<&serde_json::Value>,
    owner_principal: Option<&serde_json::Value>,
    actor_principal: &serde_json::Value,
    actor_can_manage_modules: bool,
) -> bool {
    actor_can_manage_modules
        || principal_matches_governance_actor(owner_principal, actor_principal)
        || (owner_principal.is_none()
            && (principal_matches_governance_actor(Some(requested_by_principal), actor_principal)
                || principal_matches_governance_actor(publisher_principal, actor_principal)))
}

/// Namespace policy for publish-request creation: the bound owner of a slug,
/// or an actor holding the `can_manage_modules` capability. There is no
/// first-comer claim for unowned slugs: the first published release binds
/// its publisher as the durable owner (see `publication.rs`), so letting any
/// authenticated user open a request for an unowned slug would be namespace
/// squatting by first-comer. Bootstrapping a new namespace is therefore a
/// module-manager action; a future self-service marketplace must introduce
/// an explicit, separately authorized namespace-claim flow instead of
/// widening this gate again.
pub(crate) fn governance_actor_can_create_publish_request(
    owner_principal: Option<&serde_json::Value>,
    actor_principal: &serde_json::Value,
    actor_can_manage_modules: bool,
) -> bool {
    actor_can_manage_modules || principal_matches_governance_actor(owner_principal, actor_principal)
}

pub(crate) fn governance_actor_can_manage_release(
    publisher_principal: &serde_json::Value,
    owner_principal: Option<&serde_json::Value>,
    actor_principal: &serde_json::Value,
    actor_can_manage_modules: bool,
) -> bool {
    actor_can_manage_modules
        || principal_matches_governance_actor(Some(publisher_principal), actor_principal)
        || principal_matches_governance_actor(owner_principal, actor_principal)
}

pub(crate) fn governance_actor_can_transfer_owner(
    owner_principal: &serde_json::Value,
    actor_principal: &serde_json::Value,
    actor_can_manage_modules: bool,
) -> bool {
    actor_can_manage_modules
        || principal_matches_governance_actor(Some(owner_principal), actor_principal)
}

pub(crate) fn governance_actor_can_approve_publication(
    requested_by: &serde_json::Value,
    publisher: Option<&serde_json::Value>,
    effective_publisher: Option<&serde_json::Value>,
    actor: &serde_json::Value,
    actor_can_manage_modules: bool,
) -> bool {
    actor_can_manage_modules
        && governance_principal_user_id(requested_by).is_some_and(|id| !id.trim().is_empty())
        && publisher.is_none_or(|principal| {
            governance_principal_user_id(principal).is_some_and(|id| !id.trim().is_empty())
        })
        && effective_publisher
            .and_then(governance_principal_user_id)
            .is_some_and(|id| !id.trim().is_empty())
        && !principal_matches_governance_actor(Some(requested_by), actor)
        && !principal_matches_governance_actor(publisher, actor)
        && !principal_matches_governance_actor(effective_publisher, actor)
}

pub(crate) fn governance_actor_can_review_request(
    owner_binding: Option<&ModuleGovernanceOwnerSnapshot>,
    actor: Option<&ModuleGovernanceActorContext>,
) -> bool {
    actor.is_some_and(|actor| {
        actor.can_manage_modules
            || principal_matches_governance_actor(
                owner_binding.map(|owner| &owner.owner_principal),
                &actor.principal,
            )
    })
}

pub(crate) fn governance_pending_stage_labels(
    validation_stages: &[ModuleGovernanceValidationStageSnapshot],
) -> Vec<String> {
    validation_stages
        .iter()
        .filter(|stage| !stage.status.eq_ignore_ascii_case("passed"))
        .map(|stage| format!("{} ({})", stage.key, stage.status.to_ascii_lowercase()))
        .collect()
}

pub(crate) fn governance_rejected_request_can_retry(
    validation_failed: bool,
    manually_rejected: bool,
) -> bool {
    validation_failed && !manually_rejected
}

pub(crate) fn publish_request_next_action(
    request: &ModuleGovernanceRequestSnapshot,
    approval_override_required: bool,
    rejected_retry_allowed: bool,
) -> Result<Option<ModuleGovernancePublishRequestNextAction>, ModuleGovernanceError> {
    if request.status == "approved" {
        if !approval_override_required {
            return Ok(Some(
                ModuleGovernancePublishRequestNextAction::FinalizePublication,
            ));
        }
        let artifact_origin = ModulePublicationArtifactOrigin::parse(&request.artifact_origin)
            .ok_or_else(|| {
                ModuleGovernanceError::InvalidLifecycleArtifactOrigin(
                    request.artifact_origin.clone(),
                )
            })?;
        let stage_action = match artifact_origin {
            ModulePublicationArtifactOrigin::ExternalPrebuilt => {
                ModuleGovernancePublishRequestNextAction::StageExternalPrebuilt
            }
            ModulePublicationArtifactOrigin::PlatformBuilt => {
                ModuleGovernancePublishRequestNextAction::StagePlatformBuild
            }
            ModulePublicationArtifactOrigin::AlloyAuthored => {
                ModuleGovernancePublishRequestNextAction::StageAlloyRelease
            }
        };
        return Ok(Some(stage_action));
    }

    let next_action = match request.status.as_str() {
        "draft" => ModuleGovernancePublishRequestNextAction::UploadArtifact,
        "changes_requested" => ModuleGovernancePublishRequestNextAction::UploadArtifactRevision,
        "artifact_uploaded" | "submitted" => {
            ModuleGovernancePublishRequestNextAction::TriggerValidation
        }
        "validating" => ModuleGovernancePublishRequestNextAction::PollStatus,
        "on_hold" => ModuleGovernancePublishRequestNextAction::Resume,
        "rejected" if rejected_retry_allowed => {
            ModuleGovernancePublishRequestNextAction::RetryRejected
        }
        "rejected" => return Ok(None),
        "published" => return Ok(None),
        status => {
            return Err(ModuleGovernanceError::InvalidPublishRequestStatus(
                status.to_string(),
            ));
        }
    };

    Ok(Some(next_action))
}

pub(crate) fn principal_matches_governance_actor(
    persisted_principal: Option<&serde_json::Value>,
    actor_principal: &serde_json::Value,
) -> bool {
    let Some(persisted_principal) = persisted_principal else {
        return false;
    };
    // Identity is matched on stable identifiers only: the `user_id` of a
    // `user` principal or the namespaced subject of a `runner` principal.
    // Display/legacy labels are presentation data — they are neither unique
    // nor unforgeable and must never authorize ownership or review actions.
    // Legacy principals therefore never match here; only actors with
    // `can_manage_modules` may act on legacy-bound records until they are
    // rebound to a stable identity.
    match (
        governance_principal_identity(persisted_principal),
        governance_principal_identity(actor_principal),
    ) {
        (
            Some(GovernancePrincipalIdentity::User(persisted)),
            Some(GovernancePrincipalIdentity::User(actor)),
        ) => persisted.eq_ignore_ascii_case(actor),
        (
            Some(GovernancePrincipalIdentity::Runner(persisted)),
            Some(GovernancePrincipalIdentity::Runner(actor)),
        ) => persisted == actor,
        _ => false,
    }
}

/// Stable identity extracted from a governance principal document. Anything
/// that is only a human-readable label yields `None` and cannot authorize.
enum GovernancePrincipalIdentity<'a> {
    User(&'a str),
    Runner(&'a str),
}

fn governance_principal_identity(
    principal: &serde_json::Value,
) -> Option<GovernancePrincipalIdentity<'_>> {
    if let Some(user_id) = governance_principal_user_id(principal) {
        return Some(GovernancePrincipalIdentity::User(user_id));
    }
    if principal.get("kind").and_then(serde_json::Value::as_str) == Some("runner")
        && let Some(subject) = principal
            .get("subject")
            .and_then(serde_json::Value::as_str)
            .filter(|subject| {
                subject
                    .strip_prefix("remote-runner:")
                    .is_some_and(|id| !id.trim().is_empty())
            })
    {
        return Some(GovernancePrincipalIdentity::Runner(subject));
    }
    // Legacy persisted principals may be a bare namespaced subject string.
    // Only a parseable stable identity (`user:<uuid>` / `remote-runner:<id>`)
    // is honored; a bare label is not an identity.
    let bare = principal.as_str()?;
    if let Some(user_id) = bare.strip_prefix("user:") {
        let is_uuid_shaped = user_id.len() == 36
            && user_id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || byte == b'-');
        return is_uuid_shaped.then_some(GovernancePrincipalIdentity::User(user_id));
    }
    bare.strip_prefix("remote-runner:")
        .filter(|id| !id.trim().is_empty())
        .map(|_| GovernancePrincipalIdentity::Runner(bare))
}

pub(crate) fn governance_principal_user_id(principal: &serde_json::Value) -> Option<&str> {
    (principal.get("kind").and_then(serde_json::Value::as_str) == Some("user"))
        .then(|| {
            principal
                .get("user_id")
                .or_else(|| principal.get("id"))
                .and_then(serde_json::Value::as_str)
        })
        .flatten()
}

pub(crate) fn derive_governance_actions(
    latest_request: Option<&ModuleGovernanceRequestSnapshot>,
    latest_release: Option<&ModuleGovernanceReleaseSnapshot>,
    owner_binding: Option<&ModuleGovernanceOwnerSnapshot>,
    validation_stages: &[ModuleGovernanceValidationStageSnapshot],
) -> Vec<ModuleGovernanceAction> {
    let mut actions = Vec::new();
    if let Some(request) = latest_request {
        let approval_override_required = request.status == "approved"
            && validation_stages
                .iter()
                .any(|stage| !stage.status.eq_ignore_ascii_case("passed"));
        match request.status.as_str() {
            "artifact_uploaded" | "submitted" => {
                actions.push(governance_action("validate", false, false, &[], false));
            }
            "approved" => {
                actions.push(governance_action(
                    "approve",
                    approval_override_required,
                    approval_override_required,
                    if approval_override_required {
                        REGISTRY_APPROVE_OVERRIDE_REASON_CODES
                    } else {
                        &[]
                    },
                    false,
                ));
                actions.push(governance_action(
                    "request_changes",
                    true,
                    true,
                    REGISTRY_REQUEST_CHANGES_REASON_CODES,
                    false,
                ));
            }
            _ => {}
        }
        if matches!(
            request.status.as_str(),
            "submitted" | "approved" | "changes_requested"
        ) {
            actions.push(governance_action(
                "hold",
                true,
                true,
                REGISTRY_HOLD_REASON_CODES,
                false,
            ));
        }
        if request.status == "on_hold" {
            actions.push(governance_action(
                "resume",
                true,
                true,
                REGISTRY_RESUME_REASON_CODES,
                false,
            ));
        }
        if !matches!(
            request.status.as_str(),
            "rejected" | "published" | "on_hold"
        ) {
            actions.push(governance_action(
                "reject",
                true,
                true,
                REGISTRY_REJECT_REASON_CODES,
                true,
            ));
        }
        if request
            .publisher_principal
            .as_ref()
            .is_some_and(|publisher| {
                owner_binding.is_none_or(|owner| owner.owner_principal != *publisher)
            })
            || owner_binding.is_some()
        {
            actions.push(governance_action(
                "owner_transfer",
                true,
                true,
                REGISTRY_OWNER_TRANSFER_REASON_CODES,
                true,
            ));
        }
    } else if owner_binding.is_some() {
        actions.push(governance_action(
            "owner_transfer",
            true,
            true,
            REGISTRY_OWNER_TRANSFER_REASON_CODES,
            true,
        ));
    }
    if latest_release.is_some_and(|release| release.status == "active") {
        actions.push(governance_action(
            "yank",
            true,
            true,
            REGISTRY_YANK_REASON_CODES,
            true,
        ));
    }
    if latest_release.is_some_and(|release| release.status == "yanked") {
        actions.push(governance_action(
            "unyank",
            true,
            true,
            REGISTRY_UNYANK_REASON_CODES,
            true,
        ));
    }
    let mut seen = std::collections::HashSet::new();
    actions
        .into_iter()
        .filter(|action| seen.insert(action.key.clone()))
        .collect()
}

pub(crate) fn governance_action(
    key: &str,
    reason_required: bool,
    reason_code_required: bool,
    reason_codes: &[&str],
    destructive: bool,
) -> ModuleGovernanceAction {
    ModuleGovernanceAction {
        key: key.to_string(),
        reason_required,
        reason_code_required,
        reason_codes: reason_codes
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        destructive,
    }
}

pub(crate) fn governance_event_payload(
    details: &serde_json::Value,
) -> ModuleGovernanceEventPayload {
    let string = |key| {
        details
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(ToString::to_string)
    };
    ModuleGovernanceEventPayload {
        reason: string("reason"),
        reason_code: string("reason_code"),
        detail: string("detail"),
        version: string("version"),
        stage_key: string("stage_key"),
        attempt_number: details
            .get("attempt_number")
            .and_then(serde_json::Value::as_i64)
            .and_then(|value| i32::try_from(value).ok()),
        owner_transition: details
            .get("owner_transition")
            .and_then(serde_json::Value::as_object)
            .map(|transition| ModuleGovernanceOwnerTransition {
                previous_owner_principal: transition.get("previous_owner").cloned(),
                new_owner_principal: transition.get("new_owner").cloned(),
                bound_by_principal: transition.get("bound_by").cloned(),
            }),
        warnings: details
            .get("warnings")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .map(ToString::to_string)
            .collect(),
        errors: details
            .get("errors")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .map(ToString::to_string)
            .collect(),
        mode: string("mode"),
        automated_checks: details
            .get("automated_checks")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let key = item.get("key")?.as_str()?.trim();
                let status = item.get("status")?.as_str()?.trim();
                if key.is_empty() || status.is_empty() {
                    return None;
                }
                let detail = item
                    .get("detail")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|detail| !detail.is_empty())
                    .map(ToString::to_string);
                Some(ModuleGovernanceAutomatedCheck {
                    key: key.to_string(),
                    status: status.to_string(),
                    detail,
                })
            })
            .collect(),
    }
}

pub(crate) fn normalize_governance_automated_checks(
    checks: &[ModuleGovernanceAutomatedCheck],
) -> Vec<ModuleGovernanceAutomatedCheck> {
    checks
        .iter()
        .map(|check| ModuleGovernanceAutomatedCheck {
            key: check.key.trim().to_string(),
            status: check.status.trim().to_string(),
            detail: check
                .detail
                .as_deref()
                .map(str::trim)
                .filter(|detail| !detail.is_empty())
                .map(ToString::to_string),
        })
        .collect()
}

pub(crate) fn governance_gate_detail(key: &str) -> &'static str {
    match key {
        "compile_smoke" => "Compile smoke awaits exact platform build-worker validation evidence.",
        "targeted_tests" => "Targeted tests await exact platform build-worker validation evidence.",
        "security_policy_review" => {
            "Security and policy review await exact origin-specific owner evidence."
        }
        _ => "External follow-up gate is still pending.",
    }
}

pub(crate) fn governance_stage_pass_reason_code(key: &str) -> Option<&'static str> {
    match key {
        "compile_smoke" | "targeted_tests" => Some("local_runner_passed"),
        "security_policy_review" => Some("manual_review_complete"),
        _ => None,
    }
}

pub(crate) fn governance_stage_failure_reason_code(key: &str) -> Option<&'static str> {
    match key {
        "compile_smoke" => Some("build_failure"),
        "targeted_tests" => Some("test_failure"),
        "security_policy_review" => Some("policy_preflight_failed"),
        _ => None,
    }
}

pub(crate) fn governance_stage_blocked_reason_code(key: &str) -> Option<&'static str> {
    match key {
        "security_policy_review" => Some("security_findings"),
        "compile_smoke" | "targeted_tests" => Some("other"),
        _ => None,
    }
}

#[cfg(test)]
mod principal_identity_tests {
    use super::principal_matches_governance_actor;

    #[test]
    fn display_label_collision_does_not_authorize() {
        let persisted = serde_json::json!({
            "kind": "legacy",
            "subject": "alice",
            "display_label": "alice",
            "legacy_label": "alice"
        });
        let actor = serde_json::json!({
            "kind": "legacy",
            "subject": "alice",
            "display_label": "alice",
            "legacy_label": "alice"
        });
        assert!(!principal_matches_governance_actor(
            Some(&persisted),
            &actor
        ));
    }

    #[test]
    fn stable_user_and_runner_identities_still_match() {
        let persisted_user = serde_json::json!({
            "kind": "user",
            "user_id": "7c9e6679-7425-40de-944b-e07fc1f90ae7",
            "subject": "user:7c9e6679-7425-40de-944b-e07fc1f90ae7",
            "display_label": "Alice"
        });
        let actor_user = serde_json::json!({
            "kind": "user",
            "user_id": "7c9e6679-7425-40de-944b-e07fc1f90ae7",
            "subject": "user:7c9e6679-7425-40de-944b-e07fc1f90ae7",
            "display_label": "Mallory"
        });
        assert!(principal_matches_governance_actor(
            Some(&persisted_user),
            &actor_user
        ));

        let legacy_bare = serde_json::json!("user:7c9e6679-7425-40de-944b-e07fc1f90ae7");
        assert!(principal_matches_governance_actor(
            Some(&legacy_bare),
            &actor_user
        ));

        let persisted_runner = serde_json::json!({
            "kind": "runner",
            "subject": "remote-runner:ci-1",
            "display_label": "remote-runner:ci-1"
        });
        assert!(principal_matches_governance_actor(
            Some(&persisted_runner),
            &persisted_runner
        ));
        assert!(!principal_matches_governance_actor(
            Some(&persisted_runner),
            &actor_user
        ));
    }
}

fn positive_governance_revision(row: &QueryResult) -> Result<i64, ModuleGovernanceError> {
    let revision: i64 = required_column(row, "revision")?;
    if revision <= 0 {
        return Err(ModuleGovernanceError::Store(
            "Invalid registry governance revision".into(),
        ));
    }
    Ok(revision)
}
