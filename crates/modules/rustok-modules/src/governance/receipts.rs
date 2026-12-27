//! Idempotent operation receipts for releases, owners, artifacts, and validations.
//!
//! Governance replay identity is the aggregate, idempotency key, semantic
//! command fields, and the authenticated actor/authority boundary. Trace,
//! correlation, and free-text reason values are stored as audit evidence but
//! are not replay identity, so a retry may carry fresh observability context.

use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement, Value};

use super::helpers::*;
use super::*;
use crate::ModuleCommandContext;

pub(crate) struct ReleaseYankReceipt<'a> {
    pub(crate) release_id: &'a str,
    pub(crate) context: &'a ModuleCommandContext,
    pub(crate) expected_revision: i64,
    pub(crate) actor_principal: &'a serde_json::Value,
    pub(crate) actor_can_manage_modules: bool,
    pub(crate) reason: &'a str,
    pub(crate) reason_code: &'a str,
}

pub(crate) async fn release_yank_replay(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    receipt: &ReleaseYankReceipt<'_>,
) -> Result<bool, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let existing = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT expected_revision, CAST(actor_id AS TEXT) AS actor_id, trace_id, \
                 CAST(correlation_id AS TEXT) AS correlation_id, \
                 CAST(actor_principal AS TEXT) AS actor_principal, actor_can_manage_modules, \
                 reason, reason_code, resulting_status FROM registry_release_yank_operations \
                 WHERE release_id = {} AND idempotency_key = {}",
                mark(1),
                mark(2),
            ),
            vec![
                receipt.release_id.to_string().into(),
                backend.uuid_value(receipt.context.idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    let Some(existing) = existing else {
        return Ok(false);
    };
    let stored_actor: serde_json::Value = serde_json::from_str(
        &existing
            .try_get::<String>("", "actor_principal")
            .map_err(store_error)?,
    )
    .map_err(store_error)?;
    if existing
        .try_get::<Option<i64>>("", "expected_revision")
        .map_err(store_error)?
        != Some(receipt.expected_revision)
        || existing
            .try_get::<String>("", "actor_id")
            .map_err(store_error)?
            != receipt.context.actor_id.to_string()
        || stored_actor != *receipt.actor_principal
        || backend
            .bool_from_row(&existing, "actor_can_manage_modules")
            .map_err(store_error)?
            != receipt.actor_can_manage_modules
        || existing
            .try_get::<String>("", "reason_code")
            .map_err(store_error)?
            != receipt.reason_code
    {
        return Err(ModuleGovernanceError::ReleaseYankIdempotencyConflict);
    }
    if required_column::<String>(&existing, "resulting_status")? != "yanked" {
        return Err(ModuleGovernanceError::Store(
            "registry release receipt status is invalid".into(),
        ));
    }
    verify_release_receipt_outcome(
        tx,
        backend,
        receipt.release_id,
        receipt.expected_revision,
        "yanked",
        false,
    )
    .await?;
    Ok(true)
}

pub(crate) async fn record_release_yank_receipt(
    infrastructure: &ControlPlaneInfrastructure,
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    now: &str,
    receipt: &ReleaseYankReceipt<'_>,
) -> Result<(), ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "INSERT INTO registry_release_yank_operations \
             (operation_id, expected_revision, release_id, idempotency_key, actor_id, trace_id, correlation_id, \
              actor_principal, actor_can_manage_modules, reason, reason_code, resulting_status, \
              committed_at) \
             VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, 'yanked', {now})",
            mark(1),
            mark(2),
            mark(3),
            mark(4),
            mark(5),
            mark(6),
            mark(7),
            mark(8),
            mark(9),
            mark(10),
            mark(11),
        ),
        vec![
            backend.uuid_value(infrastructure.new_id()),
            receipt.expected_revision.into(),
            receipt.release_id.to_string().into(),
            backend.uuid_value(receipt.context.idempotency_key),
            backend.uuid_value(receipt.context.actor_id),
            receipt.context.trace_id.clone().into(),
            backend.uuid_value(receipt.context.correlation_id),
            Value::Json(Some(Box::new(receipt.actor_principal.clone()))),
            backend.bool_value(receipt.actor_can_manage_modules),
            receipt.reason.to_string().into(),
            receipt.reason_code.to_string().into(),
        ],
    ))
    .await
    .map_err(store_error)?;
    if !release_yank_replay(tx, backend, receipt).await? {
        return Err(ModuleGovernanceError::Store(
            "registry release receipt was not recorded".into(),
        ));
    }
    verify_release_receipt_outcome(
        tx,
        backend,
        receipt.release_id,
        receipt.expected_revision,
        "yanked",
        true,
    )
    .await?;
    Ok(())
}

pub(crate) struct ReleaseUnyankReceipt<'a> {
    pub(crate) release_id: &'a str,
    pub(crate) context: &'a ModuleCommandContext,
    pub(crate) expected_revision: i64,
    pub(crate) actor_principal: &'a serde_json::Value,
    pub(crate) actor_can_manage_modules: bool,
    pub(crate) reason: &'a str,
    pub(crate) reason_code: &'a str,
}

pub(crate) async fn release_unyank_replay(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    receipt: &ReleaseUnyankReceipt<'_>,
) -> Result<bool, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let existing = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT expected_revision, CAST(actor_id AS TEXT) AS actor_id, \
                 CAST(actor_principal AS TEXT) AS actor_principal, actor_can_manage_modules, \
                 reason, reason_code, resulting_status FROM registry_release_unyank_operations \
                 WHERE release_id = {} AND idempotency_key = {}",
                mark(1),
                mark(2),
            ),
            vec![
                receipt.release_id.to_string().into(),
                backend.uuid_value(receipt.context.idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    let Some(existing) = existing else {
        return Ok(false);
    };
    let stored_actor: serde_json::Value = serde_json::from_str(
        &existing
            .try_get::<String>("", "actor_principal")
            .map_err(store_error)?,
    )
    .map_err(store_error)?;
    if existing
        .try_get::<Option<i64>>("", "expected_revision")
        .map_err(store_error)?
        != Some(receipt.expected_revision)
        || existing
            .try_get::<String>("", "actor_id")
            .map_err(store_error)?
            != receipt.context.actor_id.to_string()
        || stored_actor != *receipt.actor_principal
        || backend
            .bool_from_row(&existing, "actor_can_manage_modules")
            .map_err(store_error)?
            != receipt.actor_can_manage_modules
        || existing
            .try_get::<String>("", "reason_code")
            .map_err(store_error)?
            != receipt.reason_code
    {
        return Err(ModuleGovernanceError::ReleaseUnyankIdempotencyConflict);
    }
    if required_column::<String>(&existing, "resulting_status")? != "active" {
        return Err(ModuleGovernanceError::Store(
            "registry release receipt status is invalid".into(),
        ));
    }
    verify_release_receipt_outcome(
        tx,
        backend,
        receipt.release_id,
        receipt.expected_revision,
        "active",
        false,
    )
    .await?;
    Ok(true)
}

pub(crate) async fn record_release_unyank_receipt(
    infrastructure: &ControlPlaneInfrastructure,
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    now: &str,
    receipt: &ReleaseUnyankReceipt<'_>,
) -> Result<(), ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "INSERT INTO registry_release_unyank_operations \
             (operation_id, expected_revision, release_id, idempotency_key, actor_id, trace_id, correlation_id, \
              actor_principal, actor_can_manage_modules, reason, reason_code, resulting_status, \
              committed_at) \
             VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, 'active', {now})",
            mark(1),
            mark(2),
            mark(3),
            mark(4),
            mark(5),
            mark(6),
            mark(7),
            mark(8),
            mark(9),
            mark(10),
            mark(11),
        ),
        vec![
            backend.uuid_value(infrastructure.new_id()),
            receipt.expected_revision.into(),
            receipt.release_id.to_string().into(),
            backend.uuid_value(receipt.context.idempotency_key),
            backend.uuid_value(receipt.context.actor_id),
            receipt.context.trace_id.clone().into(),
            backend.uuid_value(receipt.context.correlation_id),
            Value::Json(Some(Box::new(receipt.actor_principal.clone()))),
            backend.bool_value(receipt.actor_can_manage_modules),
            receipt.reason.to_string().into(),
            receipt.reason_code.to_string().into(),
        ],
    ))
    .await
    .map_err(store_error)?;
    if !release_unyank_replay(tx, backend, receipt).await? {
        return Err(ModuleGovernanceError::Store(
            "registry release receipt was not recorded".into(),
        ));
    }
    verify_release_receipt_outcome(
        tx,
        backend,
        receipt.release_id,
        receipt.expected_revision,
        "active",
        true,
    )
    .await?;
    Ok(())
}

/// The permanent release witness is monotonic; an exact historical receipt
/// never substitutes the later release status. At settlement, prove the exact
/// successor and resulting release state; replay permits later transitions.
async fn verify_release_receipt_outcome(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    release_id: &str,
    expected_revision: i64,
    status: &str,
    require_current: bool,
) -> Result<(), ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT r.status, w.revision, (SELECT COUNT(*) FROM registry_release_yank_operations y WHERE y.release_id=r.id AND y.expected_revision={rev}) + (SELECT COUNT(*) FROM registry_release_unyank_operations u WHERE u.release_id=r.id AND u.expected_revision={rev}) AS receipt_count FROM registry_module_releases r JOIN registry_release_authority_revisions w ON w.slug=r.slug AND w.version=r.version WHERE r.id={id}", rev=mark(2), id=mark(1)),
        [release_id.to_owned().into(), expected_revision.into()])).await.map_err(store_error)?.ok_or(ModuleGovernanceError::ReleaseNotFound)?;
    let settled = expected_revision.checked_add(1).ok_or_else(|| {
        ModuleGovernanceError::Store("registry release receipt revision overflow".into())
    })?;
    let revision: i64 = required_column(&row, "revision")?;
    if required_column::<i64>(&row, "receipt_count")? != 1
        || revision < settled
        || (require_current && revision != settled)
        || (revision == settled && required_column::<String>(&row, "status")? != status)
    {
        return Err(ModuleGovernanceError::Store(
            "registry release receipt has invalid or ambiguous outcome".into(),
        ));
    }
    Ok(())
}

pub(crate) struct OwnerTransferReceipt<'a> {
    pub(crate) slug: &'a str,
    pub(crate) context: &'a ModuleCommandContext,
    pub(crate) expected_revision: i64,
    pub(crate) previous_owner_principal: &'a serde_json::Value,
    pub(crate) new_owner_principal: &'a serde_json::Value,
    pub(crate) actor_principal: &'a serde_json::Value,
    pub(crate) actor_can_manage_modules: bool,
    pub(crate) reason: &'a str,
    pub(crate) reason_code: &'a str,
}

pub(crate) async fn owner_transfer_replay(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    receipt: &OwnerTransferReceipt<'_>,
) -> Result<bool, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let existing = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT expected_revision, CAST(actor_id AS TEXT) AS actor_id, trace_id, CAST(correlation_id AS TEXT) AS correlation_id, CAST(previous_owner_principal AS TEXT) AS previous_owner_principal, CAST(new_owner_principal AS TEXT) AS new_owner_principal, CAST(actor_principal AS TEXT) AS actor_principal, actor_can_manage_modules, reason, reason_code FROM registry_owner_transfer_operations WHERE slug = {} AND idempotency_key = {}", mark(1), mark(2)),
        vec![receipt.slug.to_string().into(), backend.uuid_value(receipt.context.idempotency_key)],
    )).await.map_err(store_error)?;
    let Some(existing) = existing else {
        return Ok(false);
    };
    let json = |name| -> Result<serde_json::Value, ModuleGovernanceError> {
        serde_json::from_str(&existing.try_get::<String>("", name).map_err(store_error)?)
            .map_err(store_error)
    };
    if existing
        .try_get::<Option<i64>>("", "expected_revision")
        .map_err(store_error)?
        != Some(receipt.expected_revision)
        || existing
            .try_get::<String>("", "actor_id")
            .map_err(store_error)?
            != receipt.context.actor_id.to_string()
        || json("new_owner_principal")? != *receipt.new_owner_principal
        || json("actor_principal")? != *receipt.actor_principal
        || backend
            .bool_from_row(&existing, "actor_can_manage_modules")
            .map_err(store_error)?
            != receipt.actor_can_manage_modules
        || existing
            .try_get::<String>("", "reason_code")
            .map_err(store_error)?
            != receipt.reason_code
    {
        return Err(ModuleGovernanceError::OwnerTransferIdempotencyConflict);
    }
    let previous = json("previous_owner_principal")?;
    if previous == *receipt.new_owner_principal
        || super::mapping::principal_matches_governance_actor(
            Some(&previous),
            receipt.new_owner_principal,
        )
    {
        return Err(ModuleGovernanceError::Store(
            "registry owner receipt has unchanged principal".into(),
        ));
    }
    verify_owner_transfer_receipt_outcome(tx, backend, receipt, false).await?;
    Ok(true)
}

pub(crate) async fn record_owner_transfer_receipt(
    infrastructure: &ControlPlaneInfrastructure,
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    now: &str,
    receipt: &OwnerTransferReceipt<'_>,
) -> Result<(), ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    tx.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!("INSERT INTO registry_owner_transfer_operations (operation_id, expected_revision, slug, idempotency_key, actor_id, trace_id, correlation_id, previous_owner_principal, new_owner_principal, actor_principal, actor_can_manage_modules, reason, reason_code, committed_at) VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6), mark(7), mark(8), mark(9), mark(10), mark(11), mark(12), mark(13)), vec![backend.uuid_value(infrastructure.new_id()), receipt.expected_revision.into(), receipt.slug.to_string().into(), backend.uuid_value(receipt.context.idempotency_key), backend.uuid_value(receipt.context.actor_id), receipt.context.trace_id.clone().into(), backend.uuid_value(receipt.context.correlation_id), Value::Json(Some(Box::new(receipt.previous_owner_principal.clone()))), Value::Json(Some(Box::new(receipt.new_owner_principal.clone()))), Value::Json(Some(Box::new(receipt.actor_principal.clone()))), backend.bool_value(receipt.actor_can_manage_modules), receipt.reason.to_string().into(), receipt.reason_code.to_string().into()])).await.map_err(store_error)?;
    if !owner_transfer_replay(tx, backend, receipt).await? {
        return Err(ModuleGovernanceError::Store(
            "registry owner transfer receipt was not recorded".into(),
        ));
    }
    verify_owner_transfer_receipt_outcome(tx, backend, receipt, true).await?;
    Ok(())
}

async fn verify_owner_transfer_receipt_outcome(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    receipt: &OwnerTransferReceipt<'_>,
    require_current: bool,
) -> Result<(), ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT o.revision, CAST(o.owner_principal AS TEXT) AS owner_principal, CAST(o.bound_by_principal AS TEXT) AS bound_by_principal, (SELECT COUNT(*) FROM registry_owner_transfer_operations x WHERE x.slug=o.slug AND x.expected_revision={rev}) AS receipt_count FROM registry_module_owners o WHERE o.slug={slug}", rev=mark(2), slug=mark(1)),
        [receipt.slug.to_owned().into(), receipt.expected_revision.into()])).await.map_err(store_error)?.ok_or(ModuleGovernanceError::OwnerBindingNotFound)?;
    let settled = receipt.expected_revision.checked_add(1).ok_or_else(|| {
        ModuleGovernanceError::Store("registry owner receipt revision overflow".into())
    })?;
    let revision: i64 = required_column(&row, "revision")?;
    if required_column::<i64>(&row, "receipt_count")? != 1
        || revision < settled
        || (require_current && revision != settled)
        || (revision == settled
            && (required_json_text(&row, "owner_principal")? != *receipt.new_owner_principal
                || required_json_text(&row, "bound_by_principal")? != *receipt.actor_principal))
    {
        return Err(ModuleGovernanceError::Store(
            "registry owner receipt has invalid or ambiguous outcome".into(),
        ));
    }
    Ok(())
}

pub(crate) struct AuthorSignatureEvidenceReceipt<'a> {
    pub(crate) command: &'a ModuleAuthorSignatureEvidenceCommand,
    pub(crate) subject_digest_sha256: String,
    pub(crate) attachment_revision: i64,
}

pub(crate) async fn author_signature_evidence_replay(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    receipt: &AuthorSignatureEvidenceReceipt<'_>,
) -> Result<Option<ModulePublicationEvidenceResult>, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let existing = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT expected_revision, CAST(actor_id AS TEXT) AS actor_id, trace_id, \
                 CAST(correlation_id AS TEXT) AS correlation_id, CAST(actor_principal AS TEXT) AS actor_principal, \
                 subject_digest_sha256, evidence_reference, signature_digest_sha256, signer_identity, \
                 policy_revision, evidence_id, resulting_revision, recorded, \
                 (SELECT e.attachment_revision FROM registry_publication_evidence e
                    WHERE e.id = operation.evidence_id AND e.request_id = operation.request_id
                      AND e.authority = 'author_signature' AND e.subject_digest_sha256 = operation.subject_digest_sha256
                      AND e.evidence_reference = operation.evidence_reference AND e.signature_digest_sha256 = operation.signature_digest_sha256
                      AND e.issuer_identity = operation.signer_identity AND e.policy_revision = operation.policy_revision) AS attachment_revision \
                 FROM registry_author_signature_evidence_operations operation \
                 WHERE request_id = {} AND idempotency_key = {}",
                mark(1),
                mark(2),
            ),
            vec![
                receipt.command.request_id.clone().into(),
                backend.uuid_value(receipt.command.context.idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    let Some(existing) = existing else {
        return Ok(None);
    };
    let actor_principal: serde_json::Value = serde_json::from_str(
        &existing
            .try_get::<String>("", "actor_principal")
            .map_err(store_error)?,
    )
    .map_err(store_error)?;
    if existing
        .try_get::<Option<i64>>("", "attachment_revision")
        .map_err(store_error)?
        != Some(receipt.attachment_revision)
        || existing
            .try_get::<i64>("", "expected_revision")
            .map_err(store_error)?
            != receipt.command.expected_revision
        || existing
            .try_get::<String>("", "actor_id")
            .map_err(store_error)?
            != receipt.command.context.actor_id.to_string()
        || actor_principal != receipt.command.actor_principal
        || existing
            .try_get::<String>("", "subject_digest_sha256")
            .map_err(store_error)?
            != receipt.subject_digest_sha256
        || existing
            .try_get::<String>("", "evidence_reference")
            .map_err(store_error)?
            != receipt.command.evidence_reference
        || existing
            .try_get::<String>("", "signature_digest_sha256")
            .map_err(store_error)?
            != receipt.command.signature_digest_sha256
        || existing
            .try_get::<String>("", "signer_identity")
            .map_err(store_error)?
            != receipt.command.signer_identity
        || existing
            .try_get::<String>("", "policy_revision")
            .map_err(store_error)?
            != receipt.command.policy_revision
    {
        return Err(ModuleGovernanceError::AuthorSignatureEvidenceIdempotencyConflict);
    }
    Ok(Some(ModulePublicationEvidenceResult {
        evidence_id: existing.try_get("", "evidence_id").map_err(store_error)?,
        // A receipt replay never creates another immutable evidence fact,
        // even when the original delivery was the one that recorded it.
        recorded: false,
        attachment_revision: Some(receipt.attachment_revision),
        stage_revision: None,
        request_revision: existing
            .try_get("", "resulting_revision")
            .map_err(store_error)?,
    }))
}

pub(crate) async fn record_author_signature_evidence_receipt(
    infrastructure: &ControlPlaneInfrastructure,
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    now: &str,
    receipt: &AuthorSignatureEvidenceReceipt<'_>,
    result: &ModulePublicationEvidenceResult,
) -> Result<(), ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "INSERT INTO registry_author_signature_evidence_operations \
             (operation_id, request_id, idempotency_key, expected_revision, actor_id, trace_id, \
              correlation_id, actor_principal, subject_digest_sha256, evidence_reference, \
              signature_digest_sha256, signer_identity, policy_revision, evidence_id, \
              resulting_revision, recorded, committed_at) \
             VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {now})",
            mark(1),
            mark(2),
            mark(3),
            mark(4),
            mark(5),
            mark(6),
            mark(7),
            mark(8),
            mark(9),
            mark(10),
            mark(11),
            mark(12),
            mark(13),
            mark(14),
            mark(15),
            mark(16),
        ),
        vec![
            backend.uuid_value(infrastructure.new_id()),
            receipt.command.request_id.clone().into(),
            backend.uuid_value(receipt.command.context.idempotency_key),
            receipt.command.expected_revision.into(),
            backend.uuid_value(receipt.command.context.actor_id),
            receipt.command.context.trace_id.clone().into(),
            backend.uuid_value(receipt.command.context.correlation_id),
            Value::Json(Some(Box::new(receipt.command.actor_principal.clone()))),
            receipt.subject_digest_sha256.clone().into(),
            receipt.command.evidence_reference.clone().into(),
            receipt.command.signature_digest_sha256.clone().into(),
            receipt.command.signer_identity.clone().into(),
            receipt.command.policy_revision.clone().into(),
            result.evidence_id.clone().into(),
            result.request_revision.into(),
            result.recorded.into(),
        ],
    ))
    .await
    .map_err(store_error)?;
    Ok(())
}

/// The current attachment generation is the successful upload command's
/// resulting aggregate revision, not a new counter or a wall-clock timestamp.
/// The latest receipt must uniquely match every current attachment fact. A
/// missing, ambiguous or inconsistent historical receipt is not proof.
pub(crate) fn current_attachment_revision_sql(request_alias: &str) -> String {
    format!(
        "(SELECT receipt.expected_revision + 1 FROM registry_publish_artifact_operations receipt
          WHERE receipt.request_id = {request_alias}.id
            AND receipt.expected_revision > 0 AND receipt.expected_revision < {request_alias}.revision
            AND receipt.expected_revision = (SELECT MAX(latest.expected_revision) FROM registry_publish_artifact_operations latest WHERE latest.request_id = {request_alias}.id)
            AND (SELECT COUNT(*) FROM registry_publish_artifact_operations same_revision WHERE same_revision.request_id = receipt.request_id AND same_revision.expected_revision = receipt.expected_revision) = 1
            AND receipt.artifact_storage_key = {request_alias}.artifact_storage_key
            AND receipt.checksum_sha256 = {request_alias}.artifact_checksum_sha256
            AND receipt.artifact_size = {request_alias}.artifact_size
            AND receipt.content_type = {request_alias}.artifact_content_type)"
    )
}

/// Author evidence is valid for the exact current attachment occurrence.
pub(crate) fn current_author_signature_sql(evidence: &str, request: &str) -> String {
    format!(
        "{evidence}.attachment_revision = {} AND {evidence}.request_id = {request}.id AND {evidence}.subject_digest_sha256 = {request}.artifact_checksum_sha256 AND {evidence}.authority = 'author_signature' AND {evidence}.signature_digest_sha256 IS NOT NULL",
        current_attachment_revision_sql(request)
    )
}

pub(crate) fn current_author_signature_exists_sql(evidence: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM registry_publish_requests request WHERE {})",
        current_author_signature_sql(evidence, "request")
    )
}

/// Build attestation applies to one exact selected stage and its OCI manifest
/// and signature-manifest subjects, never to a same-digest restage.
pub(crate) fn current_build_attestation_subject_sql(evidence: &str, request: &str) -> String {
    let current_stage = current_publication_stage_sql(
        ModulePublicationArtifactOrigin::PlatformBuilt,
        "build_stage",
        request,
    );
    format!("{evidence}.authority = 'build_service_attestation'
        AND {evidence}.request_id = {request}.id
        AND {evidence}.attachment_revision = {}
        AND EXISTS (SELECT 1 FROM registry_publish_build_staging build_stage
            WHERE ({current_stage}) AND {evidence}.stage_revision = build_stage.expected_revision + 1
            AND ('sha256:' || {evidence}.subject_digest_sha256) = build_stage.artifact_manifest_digest
            AND substr({evidence}.evidence_reference, length({evidence}.evidence_reference) - 71) = ('@' || build_stage.signature_manifest_digest))",
        current_attachment_revision_sql(request))
}

/// A staged evidence fact must also have settled its aggregate revision.
pub(crate) fn current_build_attestation_sql(evidence: &str, request: &str) -> String {
    format!(
        "({}) AND {}",
        current_build_attestation_subject_sql(evidence, request),
        settled_stage_evidence_sql(evidence, request)
    )
}

fn settled_stage_evidence_sql(evidence: &str, request: &str) -> String {
    format!(
        "{evidence}.recorded_request_revision > {evidence}.stage_revision AND {evidence}.recorded_request_revision <= {request}.revision"
    )
}

pub(crate) fn current_build_attestation_exists_sql(evidence: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM registry_publish_requests request WHERE {})",
        current_build_attestation_sql(evidence, "request")
    )
}

/// The admitted contract must be an exact immutable fact of the current stage.
pub(crate) fn current_platform_admission_sql(
    origin: ModulePublicationArtifactOrigin,
    evidence: &str,
    request: &str,
) -> String {
    let table = publication_stage_table(origin);
    let current_stage = current_publication_stage_sql(origin, "admission_stage", request);
    let subject_and_payload = match origin {
        ModulePublicationArtifactOrigin::PlatformBuilt => format!(
            "contract.manifest_digest = admission_stage.artifact_manifest_digest AND contract.payload_digest = admission_stage.component_digest AND ('sha256:' || {evidence}.subject_digest_sha256) = contract.manifest_digest"
        ),
        ModulePublicationArtifactOrigin::ExternalPrebuilt => format!(
            "admission_stage.artifact_digest = ('sha256:' || {request}.artifact_checksum_sha256)
             AND admission_stage.source_evidence_kind = 'reproducible'
             AND contract.registry = admission_stage.artifact_registry
             AND {evidence}.validation_job_id IS NOT NULL
             AND contract.repository = admission_stage.artifact_repository
             AND contract.manifest_digest = admission_stage.artifact_manifest_digest
             AND contract.payload_digest = admission_stage.payload_digest
             AND contract.descriptor_digest = admission_stage.descriptor_digest
             AND contract.provenance_reference = admission_stage.provenance_reference
             AND contract.provenance_digest = admission_stage.provenance_digest
             AND {evidence}.policy_revision = admission_stage.provenance_policy_revision
             AND ('sha256:' || {evidence}.subject_digest_sha256) = contract.manifest_digest"
        ),
        ModulePublicationArtifactOrigin::AlloyAuthored => format!(
            "contract.payload_digest = admission_stage.artifact_digest AND {evidence}.subject_digest_sha256 = {request}.artifact_checksum_sha256 AND contract.payload_digest = ('sha256:' || {request}.artifact_checksum_sha256)"
        ),
    };
    format!("{evidence}.authority = 'platform_admission' AND {evidence}.request_id = {request}.id
        AND ({settled})
        AND {evidence}.attachment_revision = {}
        AND EXISTS (SELECT 1 FROM {table} admission_stage
            JOIN registry_publish_platform_admissions contract ON contract.request_id = admission_stage.request_id
            WHERE ({current_stage}) AND {evidence}.stage_revision = admission_stage.expected_revision + 1
            AND contract.stage_revision = {evidence}.stage_revision AND contract.attachment_revision = {evidence}.attachment_revision
            AND contract.admission_digest = {evidence}.evidence_digest_sha256 AND contract.admission_reference = {evidence}.evidence_reference
            AND ({subject_and_payload}))", current_attachment_revision_sql(request), settled = settled_stage_evidence_sql(evidence, request))
}

pub(crate) fn current_platform_admission_exists_sql(
    origin: ModulePublicationArtifactOrigin,
    evidence: &str,
) -> String {
    format!(
        "EXISTS (SELECT 1 FROM registry_publish_requests request WHERE {})",
        current_platform_admission_sql(origin, evidence, "request")
    )
}

/// Published contracts pin the admission via the immutable evidence digest,
/// not the newest admission row. This also selects preserved historical rows.
pub(crate) fn published_admission_matches_sql(
    backend: SupportedBackend,
    artifact: &str,
    admission: &str,
) -> String {
    match backend {
        SupportedBackend::Postgres => format!(
            "EXISTS (SELECT 1 FROM jsonb_array_elements({artifact}.artifact->'evidence') e WHERE e->>'kind' = 'platform_admission' AND e->>'digest' = ('sha256:' || {admission}.admission_digest))"
        ),
        SupportedBackend::Sqlite => format!(
            "EXISTS (SELECT 1 FROM json_each({artifact}.artifact, '$.evidence') e WHERE json_extract(e.value, '$.kind') = 'platform_admission' AND json_extract(e.value, '$.digest') = ('sha256:' || {admission}.admission_digest))"
        ),
    }
}

pub(crate) fn publication_stage_table(origin: ModulePublicationArtifactOrigin) -> &'static str {
    match origin {
        ModulePublicationArtifactOrigin::PlatformBuilt => "registry_publish_build_staging",
        ModulePublicationArtifactOrigin::ExternalPrebuilt => "registry_publish_external_staging",
        ModulePublicationArtifactOrigin::AlloyAuthored => "registry_publish_alloy_staging",
    }
}

/// Exact latest committed stage for the current attachment. The existing
/// stage command revision is its durable ordering witness: an attachment
/// increments the aggregate first, and a successful stage increments it
/// again. No timestamp or digest equality can bridge a reupload.
pub(crate) fn current_publication_stage_sql(
    origin: ModulePublicationArtifactOrigin,
    stage: &str,
    request: &str,
) -> String {
    let table = publication_stage_table(origin);
    let generation = current_attachment_revision_sql(request);
    format!(
        "{request}.artifact_origin = '{origin}' AND {stage}.request_id = {request}.id
         AND {stage}.expected_revision >= {generation}
         AND {stage}.expected_revision < {request}.revision
         AND {stage}.expected_revision = (SELECT MAX(latest.expected_revision) FROM {table} latest WHERE latest.request_id = {request}.id)
         AND (SELECT COUNT(*) FROM {table} same_revision WHERE same_revision.request_id = {request}.id AND same_revision.expected_revision = {stage}.expected_revision) = 1",
         origin = origin.as_str(),
    )
}

/// Where a reader already selects a stage but does not join the aggregate,
/// correlate it to the exact latest stage using the same owner predicate.
pub(crate) fn current_publication_stage_exists_sql(
    origin: ModulePublicationArtifactOrigin,
    stage: &str,
) -> String {
    format!(
        "EXISTS (SELECT 1 FROM registry_publish_requests r WHERE {})",
        current_publication_stage_sql(origin, stage, "r")
    )
}

/// The exact committed stage's successor within its current attachment.
pub(crate) fn current_publication_stage_revision_sql(
    origin: ModulePublicationArtifactOrigin,
    request: &str,
) -> String {
    let table = publication_stage_table(origin);
    let current = current_publication_stage_sql(origin, "witness_stage", request);
    format!(
        "(SELECT witness_stage.expected_revision + 1 FROM {table} witness_stage WHERE {current})"
    )
}

/// Owner proof read under the request lock. A stage revision is an existing
/// command successor, not a new counter; absent/ambiguous history fails closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PublicationStageWitness {
    pub(crate) attachment_revision: i64,
    pub(crate) stage_revision: i64,
    pub(crate) request_revision: i64,
}

pub(crate) async fn require_publication_stage_witness(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    request_id: &str,
) -> Result<PublicationStageWitness, ModuleGovernanceError> {
    let mark = backend.placeholder(1);
    let request = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT artifact_origin FROM registry_publish_requests WHERE id = {mark}"),
            vec![request_id.to_string().into()],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
    let origin = ModulePublicationArtifactOrigin::parse(&required_column::<String>(
        &request,
        "artifact_origin",
    )?)
    .ok_or(ModuleGovernanceError::PublishRequestArtifactOriginUnclassified)?;
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT r.revision, {} AS attachment_revision, {} AS stage_revision FROM registry_publish_requests r WHERE r.id = {mark}", current_attachment_revision_sql("r"), current_publication_stage_revision_sql(origin,"r")),
        vec![request_id.to_string().into()],
    )).await.map_err(store_error)?.ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
    let attachment_revision = row
        .try_get::<Option<i64>>("", "attachment_revision")
        .map_err(store_error)?
        .ok_or(ModuleGovernanceError::PublishRequestArtifactAttachmentUnproven)?;
    let stage_revision = row
        .try_get::<Option<i64>>("", "stage_revision")
        .map_err(store_error)?
        .ok_or(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract)?;
    Ok(PublicationStageWitness {
        attachment_revision,
        stage_revision,
        request_revision: required_column(&row, "revision")?,
    })
}

/// Avoid INSERT OR REPLACE/ON CONFLICT side effects for an existing stage
/// receipt. A fresh staging command must use the currently locked revision.
pub(crate) async fn stage_receipt_already_exists(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    origin: ModulePublicationArtifactOrigin,
    request_id: &str,
    idempotency_key: uuid::Uuid,
    expected_revision: i64,
    current_revision: i64,
) -> Result<bool, ModuleGovernanceError> {
    let table = publication_stage_table(origin);
    let exists = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT id FROM {table} WHERE request_id = {} AND idempotency_key = {}",
                backend.placeholder(1),
                backend.placeholder(2)
            ),
            vec![
                request_id.to_string().into(),
                backend.uuid_value(idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?
        .is_some();
    if !exists && expected_revision != current_revision {
        return Err(ModuleGovernanceError::PublishRequestRevisionConflict {
            expected: expected_revision,
            current: current_revision,
        });
    }
    Ok(exists)
}

/// Fresh staging and a stage retry must both belong to the current
/// attachment generation, including identical-byte resubmissions.
pub(crate) fn require_current_attachment_for_stage(
    request: &sea_orm::QueryResult,
    expected_revision: i64,
    current_revision: i64,
) -> Result<i64, ModuleGovernanceError> {
    let generation = optional_column::<i64>(request, "attachment_revision")?
        .ok_or(ModuleGovernanceError::PublishRequestArtifactAttachmentUnproven)?;
    if expected_revision < generation || expected_revision > current_revision {
        return Err(ModuleGovernanceError::PublishRequestRevisionConflict {
            expected: expected_revision,
            current: current_revision,
        });
    }
    Ok(generation)
}

pub(crate) async fn require_current_publication_stage(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    origin: ModulePublicationArtifactOrigin,
    stage_id: &str,
    expected_revision: i64,
    current_revision: i64,
) -> Result<(), ModuleGovernanceError> {
    let table = publication_stage_table(origin);
    let predicate = current_publication_stage_sql(origin, "stage", "r");
    let current = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT 1 FROM {table} stage JOIN registry_publish_requests r ON r.id = stage.request_id WHERE stage.id = {} AND ({predicate})", backend.placeholder(1)),
        vec![stage_id.to_string().into()],
    )).await.map_err(store_error)?.is_some();
    if !current {
        return Err(ModuleGovernanceError::PublishRequestRevisionConflict {
            expected: expected_revision,
            current: current_revision,
        });
    }
    Ok(())
}

pub(crate) struct PublishArtifactReceipt<'a> {
    pub(crate) command: &'a ModulePublishArtifactAttachCommand,
}

pub(crate) async fn publish_artifact_replay(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    receipt: &PublishArtifactReceipt<'_>,
) -> Result<Option<ModulePublishArtifactAttachResult>, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let existing = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT expected_revision, CAST(actor_id AS TEXT) AS actor_id, trace_id, \
                 CAST(correlation_id AS TEXT) AS correlation_id, \
                 CAST(actor_principal AS TEXT) AS actor_principal, actor_can_manage_modules, \
                 checksum_sha256, artifact_size, content_type, artifact_storage_key, \
                 previous_storage_key, reuploaded_after_changes_requested \
                 FROM registry_publish_artifact_operations \
                 WHERE request_id = {} AND idempotency_key = {}",
                mark(1),
                mark(2),
            ),
            vec![
                receipt.command.request_id.clone().into(),
                backend.uuid_value(receipt.command.context.idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    let Some(existing) = existing else {
        return Ok(None);
    };
    let stored_actor: serde_json::Value = serde_json::from_str(
        &existing
            .try_get::<String>("", "actor_principal")
            .map_err(store_error)?,
    )
    .map_err(store_error)?;
    if existing
        .try_get::<i64>("", "expected_revision")
        .map_err(store_error)?
        != receipt.command.expected_revision
        || existing
            .try_get::<String>("", "actor_id")
            .map_err(store_error)?
            != receipt.command.context.actor_id.to_string()
        || stored_actor != receipt.command.actor_principal
        || existing
            .try_get::<bool>("", "actor_can_manage_modules")
            .map_err(store_error)?
            != receipt.command.actor_can_manage_modules
        || existing
            .try_get::<String>("", "checksum_sha256")
            .map_err(store_error)?
            != receipt.command.checksum_sha256
        || existing
            .try_get::<i64>("", "artifact_size")
            .map_err(store_error)?
            != receipt.command.artifact_size
        || existing
            .try_get::<String>("", "content_type")
            .map_err(store_error)?
            != receipt.command.content_type
    {
        return Err(ModuleGovernanceError::PublishRequestArtifactIdempotencyConflict);
    }
    Ok(Some(ModulePublishArtifactAttachResult {
        request_id: receipt.command.request_id.clone(),
        attachment_revision: receipt.command.expected_revision + 1,
        artifact_storage_key: existing
            .try_get("", "artifact_storage_key")
            .map_err(store_error)?,
        previous_storage_key: existing
            .try_get("", "previous_storage_key")
            .map_err(store_error)?,
        reuploaded_after_changes_requested: existing
            .try_get("", "reuploaded_after_changes_requested")
            .map_err(store_error)?,
    }))
}

pub(crate) async fn record_publish_artifact_receipt(
    infrastructure: &ControlPlaneInfrastructure,
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    now: &str,
    receipt: &PublishArtifactReceipt<'_>,
    result: &ModulePublishArtifactAttachResult,
) -> Result<(), ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let command = receipt.command;
    tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "INSERT INTO registry_publish_artifact_operations \
             (operation_id, request_id, idempotency_key, expected_revision, actor_id, trace_id, \
              correlation_id, actor_principal, actor_can_manage_modules, checksum_sha256, \
              artifact_size, content_type, artifact_storage_key, previous_storage_key, \
              reuploaded_after_changes_requested, committed_at) \
             VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {now})",
            mark(1),
            mark(2),
            mark(3),
            mark(4),
            mark(5),
            mark(6),
            mark(7),
            mark(8),
            mark(9),
            mark(10),
            mark(11),
            mark(12),
            mark(13),
            mark(14),
            mark(15),
        ),
        vec![
            backend.uuid_value(infrastructure.new_id()),
            command.request_id.clone().into(),
            backend.uuid_value(command.context.idempotency_key),
            command.expected_revision.into(),
            backend.uuid_value(command.context.actor_id),
            command.context.trace_id.clone().into(),
            backend.uuid_value(command.context.correlation_id),
            Value::Json(Some(Box::new(command.actor_principal.clone()))),
            command.actor_can_manage_modules.into(),
            command.checksum_sha256.clone().into(),
            command.artifact_size.into(),
            command.content_type.clone().into(),
            result.artifact_storage_key.clone().into(),
            result.previous_storage_key.clone().into(),
            result.reuploaded_after_changes_requested.into(),
        ],
    ))
    .await
    .map_err(store_error)?;
    Ok(())
}

pub(crate) async fn validation_job_enqueue_replay(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    command: &ModuleValidationJobEnqueueCommand,
) -> Result<Option<ModuleValidationJobEnqueueResult>, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let Some(row) = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT o.expected_revision, CAST(o.actor_id AS TEXT) AS actor_id, CAST(o.actor_principal AS TEXT) AS actor_principal, o.allow_rejected_retry, o.request_status, o.queued, o.validation_job_id, o.resulting_request_revision, r.revision AS current_revision, r.status AS current_status, j.request_id AS job_request_id, (SELECT COUNT(*) FROM registry_validation_job_enqueue_operations q WHERE q.queued AND q.validation_job_id=o.validation_job_id) AS job_receipt_count FROM registry_validation_job_enqueue_operations o INNER JOIN registry_publish_requests r ON r.id=o.request_id LEFT JOIN registry_validation_jobs j ON j.id=o.validation_job_id WHERE o.request_id = {} AND o.idempotency_key = {}", mark(1), mark(2)),
        vec![command.request_id.clone().into(), backend.uuid_value(command.context.idempotency_key)],
    )).await.map_err(store_error)? else { return Ok(None); };
    let actor: serde_json::Value = serde_json::from_str(
        &row.try_get::<String>("", "actor_principal")
            .map_err(store_error)?,
    )
    .map_err(store_error)?;
    if row
        .try_get::<i64>("", "expected_revision")
        .map_err(store_error)?
        != command.expected_revision
        || row.try_get::<String>("", "actor_id").map_err(store_error)?
            != command.context.actor_id.to_string()
        || actor != command.actor_principal
        || row
            .try_get::<bool>("", "allow_rejected_retry")
            .map_err(store_error)?
            != command.allow_rejected_retry
    {
        return Err(ModuleGovernanceError::ValidationJobEnqueueIdempotencyConflict);
    }
    let request_status: String = required_column(&row, "request_status")?;
    let queued = backend.bool_from_row(&row, "queued").map_err(store_error)?;
    let validation_job_id: Option<String> = optional_column(&row, "validation_job_id")?;
    let resulting_request_revision: Option<i64> =
        optional_column(&row, "resulting_request_revision")?;
    let current_revision: i64 = required_column(&row, "current_revision")?;
    let current_status: String = required_column(&row, "current_status")?;
    let job_request_id: Option<String> = optional_column(&row, "job_request_id")?;
    if validation_job_id.as_ref().is_none_or(|id| id.is_empty())
        || job_request_id.as_deref() != Some(command.request_id.as_str())
        || current_revision < command.expected_revision
        || (queued
            && (request_status != "validating"
                || required_column::<i64>(&row, "job_receipt_count")? != 1))
        || (!queued
            && !matches!(
                request_status.as_str(),
                "submitted" | "artifact_uploaded" | "validating" | "rejected"
            ))
        || (!queued && request_status == "rejected" && !command.allow_rejected_retry)
        || resulting_request_revision.is_some_and(|revision| {
            revision != command.expected_revision + if queued { 1 } else { 0 }
                || current_revision < revision
                || (current_revision == revision && current_status != request_status)
        })
    {
        return Err(ModuleGovernanceError::Store(
            "registry enqueue receipt has invalid or ambiguous outcome".into(),
        ));
    }
    Ok(Some(ModuleValidationJobEnqueueResult {
        request_id: command.request_id.clone(),
        request_status,
        queued,
        validation_job_id,
        resulting_request_revision,
    }))
}

pub(crate) async fn record_validation_job_enqueue_receipt(
    infrastructure: &ControlPlaneInfrastructure,
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    now: &str,
    command: &ModuleValidationJobEnqueueCommand,
    result: &ModuleValidationJobEnqueueResult,
) -> Result<(), ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("INSERT INTO registry_validation_job_enqueue_operations (operation_id, request_id, idempotency_key, expected_revision, actor_id, trace_id, correlation_id, actor_principal, allow_rejected_retry, request_status, queued, validation_job_id, resulting_request_revision, committed_at) VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6), mark(7), mark(8), mark(9), mark(10), mark(11), mark(12), mark(13)),
        vec![backend.uuid_value(infrastructure.new_id()), command.request_id.clone().into(), backend.uuid_value(command.context.idempotency_key), command.expected_revision.into(), backend.uuid_value(command.context.actor_id), command.context.trace_id.clone().into(), backend.uuid_value(command.context.correlation_id), Value::Json(Some(Box::new(command.actor_principal.clone()))), command.allow_rejected_retry.into(), result.request_status.clone().into(), result.queued.into(), result.validation_job_id.clone().into(), result.resulting_request_revision.into()],
    )).await.map_err(store_error)?;
    if result.resulting_request_revision.is_none()
        || validation_job_enqueue_replay(tx, backend, command)
            .await?
            .as_ref()
            != Some(result)
    {
        return Err(ModuleGovernanceError::Store(
            "registry enqueue receipt changed during settlement".into(),
        ));
    }
    let current = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT revision, status FROM registry_publish_requests WHERE id = {}",
                mark(1)
            ),
            [command.request_id.clone().into()],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
    if Some(required_column::<i64>(&current, "revision")?) != result.resulting_request_revision
        || required_column::<String>(&current, "status")? != result.request_status
    {
        return Err(ModuleGovernanceError::Store(
            "registry enqueue effect changed during settlement".into(),
        ));
    }
    Ok(())
}

pub(crate) struct ValidationStageReportReceipt<'a> {
    pub(crate) request_id: &'a str,
    pub(crate) expected_revision: i64,
    pub(crate) context: &'a ModuleCommandContext,
    pub(crate) actor_principal: &'a serde_json::Value,
    pub(crate) stage_key: &'a str,
    pub(crate) status: &'a str,
    pub(crate) reason_code: Option<&'a str>,
    pub(crate) requeue: bool,
}

pub(crate) async fn validation_stage_report_replay(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    receipt: &ValidationStageReportReceipt<'_>,
) -> Result<Option<ModuleValidationStageReportResult>, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let existing = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT o.expected_revision, CAST(o.actor_id AS TEXT) AS actor_id, o.trace_id,
                        CAST(o.correlation_id AS TEXT) AS correlation_id,
                        CAST(o.actor_principal AS TEXT) AS actor_principal, o.stage_key, o.status,
                        o.reason_code, o.requeue, o.stage_id, o.resulting_request_revision,
                        r.slug, r.version, r.revision AS current_revision,
                        s.request_id AS stage_request_id, s.stage_key AS current_stage_key,
                        s.status AS current_stage_status,
                        (SELECT COUNT(*) FROM registry_validation_stage_report_operations a
                         WHERE a.request_id=o.request_id AND a.resulting_request_revision=o.resulting_request_revision) AS receipt_count
                 FROM registry_validation_stage_report_operations o
                 INNER JOIN registry_publish_requests r ON r.id=o.request_id
                 LEFT JOIN registry_validation_stages s ON s.id=o.stage_id
                 WHERE o.request_id = {} AND o.idempotency_key = {}",
                mark(1),
                mark(2),
            ),
            vec![
                receipt.request_id.to_string().into(),
                backend.uuid_value(receipt.context.idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    let Some(existing) = existing else {
        return Ok(None);
    };
    let stored_actor: serde_json::Value = serde_json::from_str(
        &existing
            .try_get::<String>("", "actor_principal")
            .map_err(store_error)?,
    )
    .map_err(store_error)?;
    let stored_reason_code: Option<String> =
        existing.try_get("", "reason_code").map_err(store_error)?;
    if existing
        .try_get::<i64>("", "expected_revision")
        .map_err(store_error)?
        != receipt.expected_revision
        || existing
            .try_get::<String>("", "actor_id")
            .map_err(store_error)?
            != receipt.context.actor_id.to_string()
        || stored_actor != *receipt.actor_principal
        || existing
            .try_get::<String>("", "stage_key")
            .map_err(store_error)?
            != receipt.stage_key
        || existing
            .try_get::<String>("", "status")
            .map_err(store_error)?
            != receipt.status
        || stored_reason_code.as_deref() != receipt.reason_code
        || existing
            .try_get::<bool>("", "requeue")
            .map_err(store_error)?
            != receipt.requeue
    {
        return Err(ModuleGovernanceError::ValidationStageReportIdempotencyConflict);
    }
    let revision: i64 = required_column(&existing, "resulting_request_revision")?;
    let current_revision: i64 = required_column(&existing, "current_revision")?;
    if receipt.expected_revision.checked_add(1) != Some(revision)
        || current_revision < revision
        || required_column::<i64>(&existing, "receipt_count")? != 1
        || optional_column::<String>(&existing, "stage_request_id")?.as_deref()
            != Some(receipt.request_id)
        || optional_column::<String>(&existing, "current_stage_key")?.as_deref()
            != Some(receipt.stage_key)
        || (current_revision == revision
            && optional_column::<String>(&existing, "current_stage_status")?.as_deref()
                != Some(receipt.status))
    {
        return Err(ModuleGovernanceError::Store(
            "registry stage report receipt has invalid or ambiguous outcome".into(),
        ));
    }
    Ok(Some(ModuleValidationStageReportResult {
        request_id: receipt.request_id.to_owned(),
        slug: required_column(&existing, "slug")?,
        version: required_column(&existing, "version")?,
        stage_id: required_column(&existing, "stage_id")?,
        stage_key: receipt.stage_key.to_owned(),
        status: receipt.status.to_owned(),
        resulting_request_revision: revision,
    }))
}

pub(crate) async fn record_validation_stage_report_receipt(
    infrastructure: &ControlPlaneInfrastructure,
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    now: &str,
    receipt: &ValidationStageReportReceipt<'_>,
    stage_id: &str,
    resulting_request_revision: i64,
) -> Result<ModuleValidationStageReportResult, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "INSERT INTO registry_validation_stage_report_operations
             (operation_id, request_id, idempotency_key, expected_revision, actor_id, trace_id,
              correlation_id, actor_principal, stage_key, status, reason_code, requeue, stage_id,
              resulting_request_revision, committed_at)
             VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {now})",
            mark(1),
            mark(2),
            mark(3),
            mark(4),
            mark(5),
            mark(6),
            mark(7),
            mark(8),
            mark(9),
            mark(10),
            mark(11),
            mark(12),
            mark(13),
            mark(14),
        ),
        vec![
            backend.uuid_value(infrastructure.new_id()),
            receipt.request_id.to_string().into(),
            backend.uuid_value(receipt.context.idempotency_key),
            receipt.expected_revision.into(),
            backend.uuid_value(receipt.context.actor_id),
            receipt.context.trace_id.clone().into(),
            backend.uuid_value(receipt.context.correlation_id),
            Value::Json(Some(Box::new(receipt.actor_principal.clone()))),
            receipt.stage_key.to_string().into(),
            receipt.status.to_string().into(),
            receipt.reason_code.map(ToString::to_string).into(),
            receipt.requeue.into(),
            stage_id.to_string().into(),
            resulting_request_revision.into(),
        ],
    ))
    .await
    .map_err(store_error)?;
    let result = validation_stage_report_replay(tx, backend, receipt)
        .await?
        .ok_or_else(|| {
            ModuleGovernanceError::Store("registry stage report receipt was not recorded".into())
        })?;
    let request = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT revision FROM registry_publish_requests WHERE id = {}",
                mark(1)
            ),
            [receipt.request_id.to_owned().into()],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
    if result.stage_id != stage_id
        || result.resulting_request_revision != resulting_request_revision
        || required_column::<i64>(&request, "revision")? != resulting_request_revision
    {
        return Err(ModuleGovernanceError::Store(
            "registry stage report changed during settlement".into(),
        ));
    }
    Ok(result)
}
