use sea_orm::{ConnectionTrait, Statement, TransactionTrait, Value as SqlValue};
use serde::Serialize;
use uuid::Uuid;

use rustok_events::DomainEvent;

use crate::backend::SupportedBackend;
use crate::trust::{sha256_digest, valid_digest};
use crate::{
    AdmissionReverificationPolicyRevision, ModuleArtifactDescriptor, TransitionCheckpointStore,
};

use super::super::commands::{
    ArtifactAdmissionReverificationCandidate, ArtifactAdmissionReverificationCommand,
    ArtifactAdmissionReverificationPage,
};
use super::super::error::ModuleInstallationError;
use super::super::helpers::{
    admission_scope_predicate, configure_rls_scope, installation_scope_predicate,
    optional_uuid_from_row, positive_revision, required_uuid_from_row,
    scope_kind_and_optional_tenant, valid_media_type_for,
};
use super::super::locks::acquire_artifact_serving_locks;
use super::super::types::{
    ArtifactAdmissionStatus, ArtifactVerificationEvidence, ModuleInstallationScope,
    OciArtifactReference,
};
use super::SeaOrmArtifactInstallationStore;

/// Bounds one stale-admission candidate batch for the reverification
/// maintenance worker.
const MAX_ADMISSION_REVERIFICATION_CANDIDATES: u32 = 256;
/// Bounds how many admission rows one stale-candidate scan examines while
/// looking past fresh evidence; the worker repeats the scan per pass.
const MAX_ADMISSION_REVERIFICATION_SCAN_ROWS: u32 = 8_192;

#[derive(Clone, Debug)]
pub(in super::super) struct StoredAdmissionReverificationTarget {
    pub reference: OciArtifactReference,
    pub descriptor: ModuleArtifactDescriptor,
    pub payload_digest: String,
    pub media_type: String,
}

#[derive(Debug)]
struct AdmissionReverificationReceipt {
    request_digest: String,
    installation_id: Uuid,
    expected_revision: u64,
    resulting_revision: u64,
}

impl SeaOrmArtifactInstallationStore {
    /// Returns a previously committed reverification result before any
    /// verifier work is attempted. A retry therefore remains available even
    /// when the isolated verifier is temporarily unavailable.
    pub(in super::super) async fn find_admission_reverification_replay(
        &self,
        request: &ArtifactAdmissionReverificationCommand,
        request_digest: &str,
        resulting_revision: u64,
    ) -> Result<Option<u64>, ModuleInstallationError> {
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &request.scope).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let (scope_kind, scope_tenant_key) = admission_reverification_scope(&request.scope)?;
        let Some(existing) = find_admission_reverification_receipt(
            &transaction,
            backend,
            scope_kind,
            &scope_tenant_key,
            request.context.actor_id,
            request.context.idempotency_key,
        )
        .await?
        else {
            return Ok(None);
        };
        replay_admission_reverification(existing, request, request_digest, resulting_revision)
            .map(Some)
    }

    /// Loads the only artifact identity a reverification may evaluate. The
    /// caller supplies an installation id and revision, never a substitute
    /// reference, descriptor, media type, or evidence object.
    pub(in super::super) async fn load_admission_reverification_target(
        &self,
        request: &ArtifactAdmissionReverificationCommand,
    ) -> Result<StoredAdmissionReverificationTarget, ModuleInstallationError> {
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &request.scope).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&request.scope);
        let scope_predicate = installation_scope_predicate(backend, 2, 3);
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT installation.registry, installation.repository, \
                     installation.manifest_digest, installation.slug, installation.version, \
                     installation.payload_digest AS installation_payload_digest, \
                     CAST(installation.descriptor AS TEXT) AS descriptor, \
                     admission.payload_digest AS admission_payload_digest, \
                     admission.media_type, admission.status, admission.revision \
                     FROM module_artifact_installations installation \
                     JOIN module_artifact_admissions admission \
                       ON admission.installation_id = installation.installation_id \
                     WHERE installation.installation_id = {} AND {scope_predicate} \
                       AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                                       WHERE uninstall.installation_id = installation.installation_id)",
                    backend.placeholder(1),
                ),
                vec![
                    backend.uuid_value(request.installation_id),
                    scope_kind.into(),
                    backend.optional_uuid_value(tenant_id),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
            .ok_or_else(|| {
                ModuleInstallationError::AdmissionRevisionConflict(
                    "installation is absent, uninstalled, or outside the requested scope".into(),
                )
            })?;

        let reference = OciArtifactReference {
            registry: row
                .try_get("", "registry")
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
            repository: row
                .try_get("", "repository")
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
            digest: row
                .try_get("", "manifest_digest")
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        };
        reference.validate()?;
        let stored_slug: String = row
            .try_get("", "slug")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let stored_version: String = row
            .try_get("", "version")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let installation_payload_digest: String = row
            .try_get("", "installation_payload_digest")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let descriptor: ModuleArtifactDescriptor = serde_json::from_str(
            &row.try_get::<String>("", "descriptor")
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        )
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        descriptor
            .validate()
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let admission_payload_digest: String = row
            .try_get("", "admission_payload_digest")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let media_type: String = row
            .try_get("", "media_type")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let status: String = row
            .try_get("", "status")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let revision: i64 = row
            .try_get("", "revision")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let revision = positive_revision(revision, "admission reverification")?;

        if descriptor.slug != stored_slug
            || descriptor.version != stored_version
            || descriptor.artifact_digest != installation_payload_digest
            || descriptor.artifact_digest != admission_payload_digest
            || !valid_digest(&admission_payload_digest)
            || !valid_media_type_for(descriptor.payload_kind, &media_type)
        {
            return Err(ModuleInstallationError::Store(
                "stored admission identity does not match its immutable installation descriptor"
                    .into(),
            ));
        }
        if revision != request.expected_revision {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "admission reverification expected revision is stale".into(),
            ));
        }
        if !admission_reverification_status_allowed(&status) {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(format!(
                "admission in status '{status}' cannot be reverified"
            )));
        }
        ensure_no_active_transition_for_reverification(
            &transaction,
            &request.scope,
            &descriptor.slug,
        )
        .await?;
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;

        Ok(StoredAdmissionReverificationTarget {
            reference,
            descriptor,
            payload_digest: admission_payload_digest,
            media_type,
        })
    }

    /// Persists evidence derived by [`ArtifactAdmissionReverificationService`]
    /// from a current-policy verifier decision. This storage operation is not
    /// a public evidence-submission boundary.
    pub(in super::super) async fn persist_admission_reverification(
        &self,
        request: &ArtifactAdmissionReverificationCommand,
        target: &StoredAdmissionReverificationTarget,
        evidence: &ArtifactVerificationEvidence,
        admitted: bool,
        request_digest: &str,
    ) -> Result<u64, ModuleInstallationError> {
        if evidence.manifest_digest != target.reference.digest
            || evidence.payload_digest != target.payload_digest
            || evidence.payload_digest != target.descriptor.artifact_digest
            || evidence.media_type != target.media_type
        {
            return Err(ModuleInstallationError::Store(
                "owner-derived reverification evidence does not match the stored admission identity"
                    .into(),
            ));
        }
        let expected_revision = i64::try_from(request.expected_revision).map_err(|_| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "expected revision exceeds database integer range".into(),
            )
        })?;
        let resulting_revision = request.expected_revision.checked_add(1).ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "resulting revision exceeds database integer range".into(),
            )
        })?;
        let resulting_revision_i64 = i64::try_from(resulting_revision).map_err(|_| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "resulting revision exceeds database integer range".into(),
            )
        })?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &request.scope).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let (scope_kind, scope_tenant_key) = admission_reverification_scope(&request.scope)?;
        if let Some(existing) = find_admission_reverification_receipt(
            &transaction,
            backend,
            scope_kind,
            &scope_tenant_key,
            request.context.actor_id,
            request.context.idempotency_key,
        )
        .await?
        {
            return replay_admission_reverification(
                existing,
                request,
                request_digest,
                resulting_revision,
            );
        }
        acquire_artifact_serving_locks(&transaction, &request.scope, &target.descriptor.slug)
            .await?;
        ensure_no_active_transition_for_reverification(
            &transaction,
            &request.scope,
            &target.descriptor.slug,
        )
        .await?;
        let receipt_inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                admission_reverification_receipt_insert_sql(backend),
                vec![
                    scope_kind.into(),
                    scope_tenant_key.clone().into(),
                    backend.uuid_value(request.context.actor_id),
                    backend.uuid_value(request.context.idempotency_key),
                    request.context.trace_id.clone().into(),
                    backend.uuid_value(request.context.correlation_id),
                    request_digest.to_owned().into(),
                    backend.uuid_value(request.installation_id),
                    expected_revision.into(),
                    resulting_revision_i64.into(),
                    backend.datetime_value(self.infrastructure.now()),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if receipt_inserted.rows_affected() != 1 {
            let existing = find_admission_reverification_receipt(
                &transaction,
                backend,
                scope_kind,
                &scope_tenant_key,
                request.context.actor_id,
                request.context.idempotency_key,
            )
            .await?
            .ok_or_else(|| {
                ModuleInstallationError::Store(
                    "admission reverification receipt disappeared after an idempotency conflict"
                        .into(),
                )
            })?;
            return replay_admission_reverification(
                existing,
                request,
                request_digest,
                resulting_revision,
            );
        }
        let evidence = serde_json::to_value(evidence)
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let status = if admitted {
            ArtifactAdmissionStatus::Admitted
        } else {
            ArtifactAdmissionStatus::Failed
        };
        let (scope_predicate, scope_values) = admission_scope_predicate(&request.scope, backend);
        let sql = format!(
            "UPDATE module_artifact_admissions \
             SET verification_evidence = {}, status = {}, revision = revision + 1 \
             WHERE installation_id = {} AND revision = {} \
               AND payload_digest = {} AND media_type = {} \
               AND status IN ('admitted', 'installed', 'inactive', 'failed') \
               AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                               WHERE uninstall.installation_id = module_artifact_admissions.installation_id)",
            backend.placeholder(1),
            backend.placeholder(2),
            backend.placeholder(3),
            backend.placeholder(4),
            backend.placeholder(5),
            backend.placeholder(6),
        ) + scope_predicate.as_str();
        let mut values = vec![
            SqlValue::Json(Some(Box::new(evidence))),
            status.as_str().into(),
            backend.uuid_value(request.installation_id),
            expected_revision.into(),
            target.payload_digest.clone().into(),
            target.media_type.clone().into(),
        ];
        values.extend(scope_values);
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                sql,
                values,
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if updated.rows_affected() != 1 {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "admission is missing, stale, uninstalled, or no longer eligible for reverification"
                    .into(),
            ));
        }
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &request.context,
                    DomainEvent::ModuleArtifactReverified {
                        installation_id: request.installation_id,
                        status: status.as_str().to_string(),
                        revision: resulting_revision,
                    },
                ),
            )
            .await
            .map_err(|error| ModuleInstallationError::Outbox(error.to_string()))?;
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(resulting_revision)
    }

    /// Finds the first bounded page of stale admissions. Maintenance workers
    /// should use `list_stale_admission_reverification_candidates_after` to
    /// retain the exclusive cursor across passes.
    pub async fn list_stale_admission_reverification_candidates(
        &self,
        trust_policy: &AdmissionReverificationPolicyRevision,
        limit: u32,
    ) -> Result<Vec<ArtifactAdmissionReverificationCandidate>, ModuleInstallationError> {
        Ok(self
            .list_stale_admission_reverification_candidates_after(trust_policy, None, limit)
            .await?
            .candidates)
    }

    /// Scans for stale admissions after an exclusive installation-ID cursor.
    ///
    /// The scan is platform-scoped, excludes terminal uninstall receipts, and
    /// keyset-paginates by installation ID.
    /// It returns the last row examined even when that row's evidence is fresh,
    /// allowing the caller to continue beyond a fresh prefix and the bounded
    /// `MAX_ADMISSION_REVERIFICATION_SCAN_ROWS` budget. `has_more` is
    /// conservative: when a candidate or scan budget stops a full page, the
    /// caller should continue from `next_cursor`; an empty or exhausted page
    /// signals that the caller can wrap to `None`. Invalid persisted scope or
    /// revision values fail the page loudly instead of being skipped.
    pub async fn list_stale_admission_reverification_candidates_after(
        &self,
        trust_policy: &AdmissionReverificationPolicyRevision,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<ArtifactAdmissionReverificationPage, ModuleInstallationError> {
        if limit == 0 || limit > MAX_ADMISSION_REVERIFICATION_CANDIDATES {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "admission reverification candidate limit is outside the supported range".into(),
            ));
        }
        if after.is_some_and(|cursor| cursor.is_nil()) {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "admission reverification cursor must be non-nil".into(),
            ));
        }
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        super::require_complete_admission_visibility(&transaction, backend).await?;
        let candidate_limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let mut candidates = Vec::new();
        let mut scanned: u32 = 0;
        let mut cursor = after;
        let mut has_more = false;
        let mut exhausted = false;
        while candidates.len() < candidate_limit && scanned < MAX_ADMISSION_REVERIFICATION_SCAN_ROWS
        {
            let remaining_scan = (MAX_ADMISSION_REVERIFICATION_SCAN_ROWS - scanned).min(512);
            let (sql, values) = match cursor {
                None => (
                    format!(
                        "SELECT admission.installation_id AS installation_id, \
                         admission.revision AS revision, \
                         CAST(admission.verification_evidence AS TEXT) AS verification_evidence, \
                         installation.scope_kind AS scope_kind, \
                         installation.tenant_id AS tenant_id \
                         FROM module_artifact_admissions admission \
                         JOIN module_artifact_installations installation \
                           ON installation.installation_id = admission.installation_id \
                         WHERE admission.status IN ('admitted', 'installed', 'inactive', 'failed') \
                           AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                                           WHERE uninstall.installation_id = installation.installation_id) \
                         ORDER BY admission.installation_id \
                         LIMIT {}",
                        backend.placeholder(1),
                    ),
                    vec![i64::from(remaining_scan).into()],
                ),
                Some(cursor_id) => (
                    format!(
                        "SELECT admission.installation_id AS installation_id, \
                         admission.revision AS revision, \
                         CAST(admission.verification_evidence AS TEXT) AS verification_evidence, \
                         installation.scope_kind AS scope_kind, \
                         installation.tenant_id AS tenant_id \
                         FROM module_artifact_admissions admission \
                         JOIN module_artifact_installations installation \
                           ON installation.installation_id = admission.installation_id \
                         WHERE admission.status IN ('admitted', 'installed', 'inactive', 'failed') \
                           AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                                           WHERE uninstall.installation_id = installation.installation_id) \
                           AND admission.installation_id > {} \
                         ORDER BY admission.installation_id \
                         LIMIT {}",
                        backend.placeholder(1),
                        backend.placeholder(2),
                    ),
                    vec![
                        backend.uuid_value(cursor_id),
                        i64::from(remaining_scan).into(),
                    ],
                ),
            };
            let rows = transaction
                .query_all_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    sql,
                    values,
                ))
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            if rows.is_empty() {
                exhausted = true;
                break;
            }
            let page_len = rows.len();
            let page_limit = usize::try_from(remaining_scan).unwrap_or(usize::MAX);
            let mut reached_candidate_limit = false;
            for (row_index, row) in rows.into_iter().enumerate() {
                scanned = scanned.saturating_add(1);
                let installation_id = required_uuid_from_row(&row, "installation_id", backend)?;
                cursor = Some(installation_id);
                let candidate_opt =
                    parse_stale_reverification_row(&row, backend, installation_id, trust_policy)?;
                if let Some(candidate) = candidate_opt {
                    candidates.push(candidate);
                    if candidates.len() >= candidate_limit {
                        reached_candidate_limit = true;
                        has_more = row_index + 1 < page_len || page_len == page_limit;
                        break;
                    }
                }
            }
            if reached_candidate_limit {
                exhausted = !has_more;
                break;
            }
            if page_len < page_limit {
                exhausted = true;
                break;
            }
        }
        if !exhausted && scanned >= MAX_ADMISSION_REVERIFICATION_SCAN_ROWS {
            has_more = true;
        }
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(ArtifactAdmissionReverificationPage {
            candidates,
            next_cursor: cursor,
            has_more,
        })
    }
}

fn parse_stale_reverification_row(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
    installation_id: Uuid,
    trust_policy: &AdmissionReverificationPolicyRevision,
) -> Result<Option<ArtifactAdmissionReverificationCandidate>, ModuleInstallationError> {
    let revision: i64 = row
        .try_get("", "revision")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let expected_revision = positive_revision(revision, "admission")?;
    let scope_kind: String = row
        .try_get("", "scope_kind")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let stored_tenant_id = optional_uuid_from_row(row, "tenant_id", backend)?;
    let scope = match (scope_kind.as_str(), stored_tenant_id) {
        ("platform", None) => ModuleInstallationScope::Platform,
        ("tenant", Some(tenant_id)) if !tenant_id.is_nil() => {
            ModuleInstallationScope::Tenant { tenant_id }
        }
        _ => {
            return Err(ModuleInstallationError::Store(format!(
                "installation {installation_id} carries an invalid persisted scope"
            )));
        }
    };
    let evidence_json: String = row
        .try_get("", "verification_evidence")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let is_stale = match serde_json::from_str::<ArtifactVerificationEvidence>(&evidence_json) {
        Ok(evidence) => {
            evidence.trust_policy_revision != trust_policy.trust_policy_revision
                || evidence.capability_policy_revision != trust_policy.capability_policy_revision
        }
        Err(_) => true,
    };
    Ok(
        is_stale.then_some(ArtifactAdmissionReverificationCandidate {
            installation_id,
            scope,
            expected_revision,
        }),
    )
}

fn admission_reverification_status_allowed(status: &str) -> bool {
    matches!(status, "admitted" | "installed" | "inactive" | "failed")
}

pub(in super::super) async fn ensure_no_active_transition_for_reverification<C: ConnectionTrait>(
    connection: &C,
    scope: &ModuleInstallationScope,
    slug: &str,
) -> Result<(), ModuleInstallationError> {
    let active_checkpoints = match scope {
        ModuleInstallationScope::Platform => {
            TransitionCheckpointStore::list_active_checkpoints_for_slug(connection, slug).await
        }
        ModuleInstallationScope::Tenant { tenant_id } => {
            TransitionCheckpointStore::list_active_checkpoints_for_slug_and_tenant_or_platform(
                connection, slug, *tenant_id,
            )
            .await
        }
    }
    .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    // The store already returns only unresolved checkpoints. In particular,
    // InterventionRequired is terminal for automatic actors but must still
    // fence reverification until an operator resolves it.
    if let Some(active_checkpoint) = active_checkpoints
        .into_iter()
        .find(|checkpoint| checkpoint.module_slug == slug)
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(format!(
            "admission reverification locked: active release transition is in progress for '{slug}' (state: {})",
            active_checkpoint.state.name(),
        )));
    }
    Ok(())
}

pub(in super::super) fn validate_admission_reverification(
    request: &ArtifactAdmissionReverificationCommand,
    trust_policy: &AdmissionReverificationPolicyRevision,
) -> Result<(), ModuleInstallationError> {
    let scope_tenant_id = match &request.scope {
        ModuleInstallationScope::Platform => None,
        ModuleInstallationScope::Tenant { tenant_id } if !tenant_id.is_nil() => Some(*tenant_id),
        ModuleInstallationScope::Tenant { .. } => {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "admission reverification requires a valid scope and matching command context"
                    .into(),
            ));
        }
    };
    if trust_policy.trust_policy_revision == 0 || trust_policy.capability_policy_revision == 0 {
        return Err(ModuleInstallationError::VerificationMismatch(
            "current trust and capability policy revisions must be positive".into(),
        ));
    }
    if request.installation_id.is_nil()
        || request.expected_revision == 0
        || request.expected_revision >= i64::MAX as u64
        || request.context.tenant_id != scope_tenant_id
        || request.context.validate().is_err()
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "admission reverification requires a validated command context, a matching scope, and a positive revision".into(),
        ));
    }
    Ok(())
}

/// Semantic identity for durable reverification replay. Trace and correlation
/// metadata are audit facts from the first committed attempt, not inputs to
/// the owner decision, so changing them on retry cannot manufacture a
/// conflict. The current policy revisions are semantic inputs: asking for a
/// reverification under different revisions is a different command.
pub(in super::super) fn admission_reverification_request_digest(
    request: &ArtifactAdmissionReverificationCommand,
    trust_policy: &AdmissionReverificationPolicyRevision,
) -> Result<String, ModuleInstallationError> {
    #[derive(Serialize)]
    struct Fingerprint<'a> {
        installation_id: Uuid,
        scope: &'a ModuleInstallationScope,
        expected_revision: u64,
        actor_id: Uuid,
        trust_policy_revision: u64,
        capability_policy_revision: u64,
    }

    let bytes = serde_json::to_vec(&Fingerprint {
        installation_id: request.installation_id,
        scope: &request.scope,
        expected_revision: request.expected_revision,
        actor_id: request.context.actor_id,
        trust_policy_revision: trust_policy.trust_policy_revision,
        capability_policy_revision: trust_policy.capability_policy_revision,
    })
    .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(sha256_digest(&bytes))
}

fn admission_reverification_scope(
    scope: &ModuleInstallationScope,
) -> Result<(&'static str, String), ModuleInstallationError> {
    match scope {
        ModuleInstallationScope::Platform => Ok(("platform", "platform".to_string())),
        ModuleInstallationScope::Tenant { tenant_id } if !tenant_id.is_nil() => {
            Ok(("tenant", tenant_id.to_string()))
        }
        ModuleInstallationScope::Tenant { .. } => {
            Err(ModuleInstallationError::AdmissionRevisionConflict(
                "admission reverification requires a valid tenant scope".into(),
            ))
        }
    }
}

async fn find_admission_reverification_receipt<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    scope_kind: &str,
    scope_tenant_key: &str,
    actor_id: Uuid,
    idempotency_key: Uuid,
) -> Result<Option<AdmissionReverificationReceipt>, ModuleInstallationError> {
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT request_digest, installation_id, expected_revision, resulting_revision \
                 FROM module_artifact_admission_reverification_operations \
                 WHERE scope_kind = {} AND scope_tenant_key = {} AND actor_id = {} AND idempotency_key = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
            ),
            vec![
                scope_kind.into(),
                scope_tenant_key.to_owned().into(),
                backend.uuid_value(actor_id),
                backend.uuid_value(idempotency_key),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    row.map(|row| {
        let expected_revision: i64 = row
            .try_get("", "expected_revision")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let resulting_revision: i64 = row
            .try_get("", "resulting_revision")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(AdmissionReverificationReceipt {
            request_digest: row
                .try_get("", "request_digest")
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
            installation_id: required_uuid_from_row(&row, "installation_id", backend)?,
            expected_revision: u64::try_from(expected_revision).map_err(|_| {
                ModuleInstallationError::Store(
                    "admission reverification receipt expected revision is invalid".into(),
                )
            })?,
            resulting_revision: u64::try_from(resulting_revision).map_err(|_| {
                ModuleInstallationError::Store(
                    "admission reverification receipt resulting revision is invalid".into(),
                )
            })?,
        })
    })
    .transpose()
}

fn replay_admission_reverification(
    receipt: AdmissionReverificationReceipt,
    request: &ArtifactAdmissionReverificationCommand,
    request_digest: &str,
    resulting_revision: u64,
) -> Result<u64, ModuleInstallationError> {
    if receipt.request_digest != request_digest
        || receipt.installation_id != request.installation_id
        || receipt.expected_revision != request.expected_revision
        || receipt.resulting_revision != resulting_revision
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "admission reverification idempotency key was already used for a different request"
                .into(),
        ));
    }
    Ok(receipt.resulting_revision)
}

fn admission_reverification_receipt_insert_sql(backend: SupportedBackend) -> String {
    let placeholders = (1..=11)
        .map(|index| backend.placeholder(index))
        .collect::<Vec<_>>();
    format!(
        "INSERT INTO module_artifact_admission_reverification_operations \
         (scope_kind, scope_tenant_key, actor_id, idempotency_key, trace_id, correlation_id, request_digest, installation_id, expected_revision, resulting_revision, committed_at) \
         VALUES ({}) ON CONFLICT DO NOTHING",
        placeholders.join(", "),
    )
}
