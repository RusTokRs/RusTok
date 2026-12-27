//! External prebuilt artifact staging and security stage reconciliation.

use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement, Value};

use super::helpers::*;
use super::receipts::{
    current_attachment_revision_sql, current_publication_stage_sql,
    require_current_attachment_for_stage, require_current_publication_stage,
};
use super::receipts_reviews::lock_publish_request;
use super::validation_evidence::*;
use super::*;

impl SeaOrmModuleGovernanceService {
    /// Stages an externally built payload only after the owner has recorded
    /// its provenance-policy decision, source-evidence classification, and a
    /// separate quarantine review. This is intentionally distinct from the
    /// platform build path: it never manufactures a build-worker attestation.
    pub async fn stage_external_prebuilt(
        &self,
        command: ModuleExternalPrebuiltStageCommand,
    ) -> Result<ModuleExternalPrebuiltStageResult, ModuleGovernanceError> {
        command.validate()?;
        if !command.actor_can_manage_modules
            || command.actor_principal != command.quarantine_approved_by_principal
        {
            return Err(ModuleGovernanceError::PublishRequestExternalPrebuiltStagingUnauthorized);
        }
        let (source_evidence_kind, source_reference, source_digest, source_absence_reason) =
            match &command.source_evidence {
                ModuleExternalSourceEvidence::Reproducible { reference, digest } => (
                    "reproducible",
                    Some(reference.clone()),
                    Some(digest.clone()),
                    None,
                ),
                ModuleExternalSourceEvidence::Unavailable { reason_code } => {
                    ("unavailable", None, None, Some(reason_code.clone()))
                }
            };
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.now_sql();
        // Acquire the aggregate lock in its own statement. On PostgreSQL a
        // SELECT ... FOR UPDATE that waits can see the updated row but an
        // older snapshot of correlated receipt rows in the same statement.
        lock_publish_request(&tx, backend, &command.request_id).await?;

        let request = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT slug, revision, status, artifact_origin, artifact_checksum_sha256, {attachment} AS attachment_revision \
                     FROM registry_publish_requests r WHERE r.id = {}",
                    mark(1), attachment = current_attachment_revision_sql("r"),
                ),
                vec![command.request_id.clone().into()],
            ))
            .await
            .map_err(store_error)?
            .ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
        let slug: String = request.try_get("", "slug").map_err(store_error)?;
        let status: String = request.try_get("", "status").map_err(store_error)?;
        let request_revision: i64 = request.try_get("", "revision").map_err(store_error)?;
        let artifact_origin: String = request
            .try_get("", "artifact_origin")
            .map_err(store_error)?;
        let checksum: Option<String> = request
            .try_get("", "artifact_checksum_sha256")
            .map_err(store_error)?;
        if artifact_origin != ModulePublicationArtifactOrigin::ExternalPrebuilt.as_str()
            || !(matches!(status.as_str(), "submitted" | "validating" | "approved")
                || (status == "rejected"
                    && rejected_request_retry_allowed(&tx, backend, &command.request_id).await?))
            || checksum.as_deref() != receipt_digest_sha256(&command.artifact_digest).ok()
        {
            return Err(ModuleGovernanceError::InvalidExternalPrebuiltStageCommand);
        }

        let attachment_revision = require_current_attachment_for_stage(
            &request,
            command.expected_revision,
            request_revision,
        )?;

        let staging_id = self.infrastructure.prefixed_id("rpes");
        let existing_receipt = super::receipts::stage_receipt_already_exists(
            &tx,
            backend,
            ModulePublicationArtifactOrigin::ExternalPrebuilt,
            &command.request_id,
            command.context.idempotency_key,
            command.expected_revision,
            request_revision,
        )
        .await?;
        let inserted = if existing_receipt {
            false
        } else {
            tx
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO registry_publish_external_staging \
                     (id, request_id, expected_revision, artifact_digest, source_evidence_kind, source_reference, \
                      source_digest, source_absence_reason, provenance_reference, provenance_digest, \
                      provenance_policy_revision, quarantine_review_reference, quarantine_policy_revision, \
                      quarantine_approved_by_principal, staged_by_principal, actor_id, trace_id, correlation_id, \
                      actor_can_manage_modules, idempotency_key, artifact_registry, artifact_repository, \
                      artifact_manifest_digest, payload_digest, descriptor_digest, staged_at) \
                     VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {now}) \
                     ON CONFLICT (request_id, idempotency_key) DO NOTHING",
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
                    mark(17),
                    mark(18),
                    mark(19),
                    mark(20), mark(21), mark(22), mark(23), mark(24), mark(25),
                ),
                vec![
                    staging_id.clone().into(),
                    command.request_id.clone().into(),
                    command.expected_revision.into(),
                    command.artifact_digest.clone().into(),
                    source_evidence_kind.into(),
                    source_reference.clone().into(),
                    source_digest.clone().into(),
                    source_absence_reason.clone().into(),
                    command.provenance_reference.clone().into(),
                    command.provenance_digest.clone().into(),
                    command.provenance_policy_revision.clone().into(),
                    command.quarantine_review_reference.clone().into(),
                    command.quarantine_policy_revision.clone().into(),
                    Value::Json(Some(Box::new(
                        command.quarantine_approved_by_principal.clone(),
                    ))),
                    Value::Json(Some(Box::new(command.actor_principal.clone()))),
                    backend.uuid_value(command.context.actor_id),
                    command.context.trace_id.clone().into(),
                    backend.uuid_value(command.context.correlation_id),
                    Value::Bool(Some(command.actor_can_manage_modules)),
                    backend.uuid_value(command.context.idempotency_key),
                    command.external_artifact.reference.registry.clone().into(),
                    command.external_artifact.reference.repository.clone().into(),
                    command.external_artifact.reference.digest.clone().into(),
                    command.external_artifact.payload_digest.clone().into(),
                    command.external_artifact.descriptor_digest.clone().into(),
                ],
            ))
            .await
            .map_err(store_error)?.rows_affected() == 1
        };
        if !inserted {
            let existing = tx
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT id, expected_revision, artifact_digest, source_evidence_kind, source_reference, source_digest, \
                         source_absence_reason, provenance_reference, provenance_digest, \
                         provenance_policy_revision, quarantine_review_reference, \
                         quarantine_policy_revision, \
                         CAST(quarantine_approved_by_principal AS TEXT) AS quarantine_approved_by_principal, \
                         CAST(staged_by_principal AS TEXT) AS staged_by_principal, \
                         CAST(actor_id AS TEXT) AS actor_id, trace_id, \
                         CAST(correlation_id AS TEXT) AS correlation_id, actor_can_manage_modules, artifact_registry, artifact_repository, \
                         artifact_manifest_digest, payload_digest, descriptor_digest \
                         FROM registry_publish_external_staging \
                         WHERE request_id = {} AND idempotency_key = {}",
                        mark(1),
                        mark(2),
                    ),
                    vec![
                        command.request_id.clone().into(),
                        backend.uuid_value(command.context.idempotency_key),
                    ],
                ))
                .await
                .map_err(store_error)?
                .ok_or_else(|| {
                    ModuleGovernanceError::Store("external-stage conflict lost its row".to_string())
                })?;
            let existing_id: String = existing.try_get("", "id").map_err(store_error)?;
            let existing_expected_revision: i64 = existing
                .try_get("", "expected_revision")
                .map_err(store_error)?;
            let existing_artifact_digest: String = existing
                .try_get("", "artifact_digest")
                .map_err(store_error)?;
            let existing_source_evidence_kind: String = existing
                .try_get("", "source_evidence_kind")
                .map_err(store_error)?;
            let existing_source_reference: Option<String> = existing
                .try_get("", "source_reference")
                .map_err(store_error)?;
            let existing_source_digest: Option<String> =
                existing.try_get("", "source_digest").map_err(store_error)?;
            let existing_source_absence_reason: Option<String> = existing
                .try_get("", "source_absence_reason")
                .map_err(store_error)?;
            let existing_provenance_reference: String = existing
                .try_get("", "provenance_reference")
                .map_err(store_error)?;
            let existing_provenance_digest: String = existing
                .try_get("", "provenance_digest")
                .map_err(store_error)?;
            let existing_policy_revision: String = existing
                .try_get("", "provenance_policy_revision")
                .map_err(store_error)?;
            let existing_quarantine_reference: String = existing
                .try_get("", "quarantine_review_reference")
                .map_err(store_error)?;
            let existing_quarantine_policy_revision: String = existing
                .try_get("", "quarantine_policy_revision")
                .map_err(store_error)?;
            let existing_quarantine_approver: serde_json::Value = serde_json::from_str(
                &existing
                    .try_get::<String>("", "quarantine_approved_by_principal")
                    .map_err(store_error)?,
            )
            .map_err(store_error)?;
            let existing_actor: serde_json::Value = serde_json::from_str(
                &existing
                    .try_get::<String>("", "staged_by_principal")
                    .map_err(store_error)?,
            )
            .map_err(store_error)?;
            let existing_actor_id: String =
                existing.try_get("", "actor_id").map_err(store_error)?;
            let existing_actor_can_manage_modules: bool = existing
                .try_get("", "actor_can_manage_modules")
                .map_err(store_error)?;
            if existing_expected_revision != command.expected_revision
                || existing_artifact_digest != command.artifact_digest
                || external_identity_from_row(&existing).ok().as_ref()
                    != Some(&command.external_artifact)
                || existing_source_evidence_kind != source_evidence_kind
                || existing_source_reference != source_reference
                || existing_source_digest != source_digest
                || existing_source_absence_reason != source_absence_reason
                || existing_provenance_reference != command.provenance_reference
                || existing_provenance_digest != command.provenance_digest
                || existing_policy_revision != command.provenance_policy_revision
                || existing_quarantine_reference != command.quarantine_review_reference
                || existing_quarantine_policy_revision != command.quarantine_policy_revision
                || existing_quarantine_approver != command.quarantine_approved_by_principal
                || existing_actor != command.actor_principal
                || existing_actor_id != command.context.actor_id.to_string()
                || existing_actor_can_manage_modules != command.actor_can_manage_modules
            {
                return Err(ModuleGovernanceError::ExternalPrebuiltStageIdempotencyConflict);
            }
            // Exact replay is observational; it must not advance a later
            // validation attempt without the current aggregate revision CAS.
            require_current_publication_stage(
                &tx,
                backend,
                ModulePublicationArtifactOrigin::ExternalPrebuilt,
                &existing_id,
                command.expected_revision,
                request_revision,
            )
            .await?;
            tx.commit().await.map_err(store_error)?;
            return Ok(ModuleExternalPrebuiltStageResult {
                staging_id: existing_id,
                created: false,
                attachment_revision,
                stage_revision: command.expected_revision + 1,
                request_revision,
            });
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
                vec![
                    command.request_id.clone().into(),
                    command.expected_revision.into(),
                ],
            ))
            .await
            .map_err(store_error)?;
        if request_updated.rows_affected() != 1 {
            return Err(publish_request_revision_conflict(
                &tx,
                backend,
                &command.request_id,
                command.expected_revision,
            )
            .await?);
        }
        require_current_publication_stage(
            &tx,
            backend,
            ModulePublicationArtifactOrigin::ExternalPrebuilt,
            &staging_id,
            command.expected_revision,
            request_revision + 1,
        )
        .await?;

        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO registry_governance_events \
                 (id, slug, request_id, release_id, event_type, actor_principal, \
                  publisher_principal, details, created_at) \
                 VALUES ({}, {}, {}, NULL, 'external_prebuilt_staged', {}, NULL, {}, {now})",
                mark(1),
                mark(2),
                mark(3),
                mark(4),
                mark(5),
            ),
            vec![
                self.infrastructure.prefixed_id("rge").into(),
                slug.clone().into(),
                command.request_id.clone().into(),
                Value::Json(Some(Box::new(command.actor_principal.clone()))),
                Value::Json(Some(Box::new(serde_json::json!({
                     "staging_id": staging_id,
                    "attachment_revision": attachment_revision,
                    "stage_revision": command.expected_revision + 1,
                    "artifact_digest": command.artifact_digest.clone(),
                    "external_artifact": command.external_artifact.clone(),
                    "source_evidence_kind": source_evidence_kind,
                    "source_absence_reason": source_absence_reason,
                    "provenance_digest": command.provenance_digest.clone(),
                    "provenance_policy_revision": command.provenance_policy_revision.clone(),
                    "quarantine_policy_revision": command.quarantine_policy_revision.clone(),
                    "command_context": {
                        "scope": "platform",
                        "actor_id": command.context.actor_id,
                        "trace_id": command.context.trace_id,
                        "correlation_id": command.context.correlation_id,
                        "idempotency_key": command.context.idempotency_key,
                        "actor_can_manage_modules": command.actor_can_manage_modules,
                    },
                })))),
            ],
        ))
        .await
        .map_err(store_error)?;
        reconcile_external_prebuilt_security_stage(
            &self.infrastructure,
            &tx,
            backend,
            &command.request_id,
            &command.actor_principal,
        )
        .await?;
        tx.commit().await.map_err(store_error)?;
        Ok(ModuleExternalPrebuiltStageResult {
            staging_id,
            created: true,
            attachment_revision,
            stage_revision: command.expected_revision + 1,
            request_revision: request_revision + 1,
        })
    }
    /// Load the immutable source reviewed for a leased external-prebuilt job.
    pub async fn load_external_publication_source(
        &self,
        request_id: &str,
    ) -> Result<ModuleExternalPublicationSource, ModuleGovernanceError> {
        load_current_external_publication_source(&self.db, request_id).await
    }
}

fn external_identity_from_row(
    row: &sea_orm::QueryResult,
) -> Result<ModuleExternalArtifactIdentity, ModuleGovernanceError> {
    let artifact = ModuleExternalArtifactIdentity {
        reference: crate::OciArtifactReference {
            registry: required_column(row, "artifact_registry")?,
            repository: required_column(row, "artifact_repository")?,
            digest: required_column(row, "artifact_manifest_digest")?,
        },
        payload_digest: required_column(row, "payload_digest")?,
        descriptor_digest: required_column(row, "descriptor_digest")?,
    };
    artifact.validate()?;
    Ok(artifact)
}

pub(crate) async fn load_current_external_publication_source<C: ConnectionTrait>(
    connection: &C,
    request_id: &str,
) -> Result<ModuleExternalPublicationSource, ModuleGovernanceError> {
    if request_id.trim().is_empty() || request_id.len() > MAX_PUBLICATION_REQUEST_ID_BYTES {
        return Err(ModuleGovernanceError::ExternalPublicationEvidenceSourceUnavailable);
    }
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let current = super::receipts::current_publication_stage_sql(
        ModulePublicationArtifactOrigin::ExternalPrebuilt,
        "stage",
        "request",
    );
    let row = connection.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT request.slug, request.version, request.revision, CAST(stage.expected_revision + 1 AS BIGINT) AS stage_revision, stage.artifact_registry, stage.artifact_repository, stage.artifact_manifest_digest, stage.payload_digest, stage.descriptor_digest, stage.provenance_reference, stage.provenance_digest, stage.provenance_policy_revision
            FROM registry_publish_requests request JOIN registry_publish_external_staging stage ON stage.request_id=request.id
            WHERE request.id={} AND request.status IN ('submitted','validating','approved','rejected','published') AND request.artifact_checksum_sha256 IS NOT NULL
              AND stage.artifact_digest=('sha256:' || request.artifact_checksum_sha256) AND stage.source_evidence_kind='reproducible'
              AND stage.source_reference IS NOT NULL AND stage.source_digest IS NOT NULL AND ({current})", backend.placeholder(1)),
        vec![request_id.to_string().into()],
    )).await.map_err(store_error)?.ok_or(ModuleGovernanceError::ExternalPublicationEvidenceSourceUnavailable)?;
    let artifact = external_identity_from_row(&row)
        .map_err(|_| ModuleGovernanceError::ExternalPublicationEvidenceSourceUnavailable)?;
    Ok(ModuleExternalPublicationSource {
        request_id: request_id.to_string(),
        request_revision: required_column(&row, "revision")?,
        stage_revision: required_column(&row, "stage_revision")?,
        slug: required_column(&row, "slug")?,
        version: required_column(&row, "version")?,
        artifact,
        provenance_reference: required_column(&row, "provenance_reference")?,
        provenance_digest: required_column(&row, "provenance_digest")?,
        provenance_policy_revision: required_column(&row, "provenance_policy_revision")?,
    })
}

pub(crate) async fn external_prebuilt_supply_chain_evidence(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    request_id: &str,
) -> Result<Option<(String, String)>, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let Some(row) = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT request.slug, request.version, request.status, request.artifact_origin, \
                 EXISTS (SELECT 1 FROM registry_publish_external_staging AS stage \
                    WHERE stage.request_id = request.id \
                      AND stage.artifact_digest = ('sha256:' || request.artifact_checksum_sha256) \
                      AND ({current_stage})) AS staging_current, \
                 EXISTS (SELECT 1 FROM registry_publication_evidence AS author \
                    WHERE author.request_id = request.id \
                      AND author.authority = 'author_signature' \
                      AND author.subject_digest_sha256 = request.artifact_checksum_sha256 \
                      AND author.signature_digest_sha256 IS NOT NULL \
                      AND ({current_author})) AS author_signature_current, \
                 EXISTS (SELECT 1 FROM registry_publication_evidence AS admission \
                    WHERE admission.request_id = request.id \
                      AND admission.authority = 'platform_admission' \
                      AND ({current_admission})) AS platform_admission_current \
                 FROM registry_publish_requests AS request WHERE request.id = {} \
                   AND request.submitted_at IS NOT NULL \
                   AND request.artifact_checksum_sha256 IS NOT NULL",
                mark(1),
                current_stage = current_publication_stage_sql(
                    ModulePublicationArtifactOrigin::ExternalPrebuilt,
                    "stage",
                    "request"
                ),
                current_author = super::receipts::current_author_signature_sql("author", "request"),
                current_admission = super::receipts::current_platform_admission_sql(
                    ModulePublicationArtifactOrigin::ExternalPrebuilt,
                    "admission",
                    "request"
                ),
            ),
            vec![request_id.to_string().into()],
        ))
        .await
        .map_err(store_error)?
    else {
        return Ok(None);
    };
    let artifact_origin: String = row.try_get("", "artifact_origin").map_err(store_error)?;
    let status: String = row.try_get("", "status").map_err(store_error)?;
    let staging_current: bool = row.try_get("", "staging_current").map_err(store_error)?;
    let author_signature_current: bool = row
        .try_get("", "author_signature_current")
        .map_err(store_error)?;
    let platform_admission_current: bool = row
        .try_get("", "platform_admission_current")
        .map_err(store_error)?;
    if artifact_origin != ModulePublicationArtifactOrigin::ExternalPrebuilt.as_str()
        || !matches!(status.as_str(), "approved" | "published")
        || !staging_current
        || !author_signature_current
        || !platform_admission_current
    {
        return Ok(None);
    }
    Ok(Some((
        row.try_get("", "slug").map_err(store_error)?,
        row.try_get("", "version").map_err(store_error)?,
    )))
}

pub(crate) async fn reconcile_external_prebuilt_security_stage(
    infrastructure: &ControlPlaneInfrastructure,
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    request_id: &str,
    actor_principal: &serde_json::Value,
) -> Result<(), ModuleGovernanceError> {
    let Some((slug, version)) =
        external_prebuilt_supply_chain_evidence(tx, backend, request_id).await?
    else {
        return Ok(());
    };
    pass_owner_evidence_validation_stage(
        infrastructure,
        tx,
        backend,
        OwnerEvidenceStage {
            request_id,
            slug: &slug,
            version: &version,
            stage_key: "security_policy_review",
            actor_principal,
            detail: "External provenance, quarantine, author-signature, and admitted signature/SBOM/SLSA/vulnerability evidence satisfied the security policy stage.",
            reason_code: ModulePublicationArtifactOrigin::ExternalPrebuilt.owner_evidence_pass_reason_code(),
        },
    )
    .await
}
