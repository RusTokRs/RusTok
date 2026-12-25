use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, Statement, TransactionTrait};
use std::collections::BTreeSet;
use uuid::Uuid;

use rustok_events::DomainEvent;

use crate::backend::SupportedBackend;

use super::super::blob_gc::{
    ARTIFACT_BLOB_PUBLICATION_RESERVATION_LEASE_SECONDS, ArtifactBlobGcCandidateState,
};
use super::super::commands::{ArtifactAdmissionCommand, ArtifactAdmissionReceiptRequest};
use super::super::error::ModuleInstallationError;
use super::super::helpers::{
    admission_insert_sql, admission_values, configure_rls_scope, installation_insert_sql,
    installation_values, optional_uuid_from_row, sandbox_policy_insert_sql, sandbox_policy_values,
    stored_admission_permission_facts, work_generation_insert_sql,
};
use super::super::traits::ArtifactAdmissionStore;
use super::super::types::{
    ArtifactAdmissionReplay, ArtifactAdmissionResult, ArtifactPermissionRegistrationStatus,
    ArtifactVerificationEvidence, InstalledModuleArtifact, ModuleInstallationScope,
    StagedArtifactBlob, initial_permission_registration_status,
};
use super::super::ui_resources::insert_artifact_ui_resources;
use super::SeaOrmArtifactInstallationStore;
use super::blob_gc::{
    delete_expired_blob_publication_reservations, fence_blob_gc_candidate_for_admission,
    load_blob_gc_candidate, lock_blob_gc_revision, validate_blob_publication_reservation,
};

impl SeaOrmArtifactInstallationStore {
    pub(crate) async fn find_admission_receipt_for_selection(
        &self,
        request: &ArtifactAdmissionReceiptRequest,
    ) -> Result<Option<ArtifactAdmissionReplay>, ModuleInstallationError> {
        request.validate()?;
        self.find_admission_receipt(
            &request.scope,
            &request.context,
            &request.request_digest,
            None,
            Some((&request.slug, &request.version)),
        )
        .await
    }

    async fn find_admission_receipt(
        &self,
        scope: &ModuleInstallationScope,
        context: &crate::ModuleCommandContext,
        request_digest: &str,
        reference: Option<&crate::OciArtifactReference>,
        selection: Option<(&str, &str)>,
    ) -> Result<Option<ArtifactAdmissionReplay>, ModuleInstallationError> {
        let transaction = if self.initial_admission_authorizer.is_some() {
            crate::backend::begin_fenced_transaction(&self.db).await
        } else {
            self.db.begin().await
        }
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, scope).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let (scope_kind, scope_tenant_key) = admission_scope_key(scope);
        if let Some(authorizer) = &self.initial_admission_authorizer {
            authorizer
                .authorize_identity(&transaction, scope, context)
                .await?;
        }
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT request_digest, installation_id \
                     FROM module_artifact_admission_commands \
                     WHERE scope_kind = {} AND scope_tenant_key = {} \
                       AND actor_id = {} AND idempotency_key = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                ),
                vec![
                    scope_kind.into(),
                    scope_tenant_key.into(),
                    backend.uuid_value(context.actor_id),
                    backend.uuid_value(context.idempotency_key),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if let Some(authorizer) = &self.initial_admission_authorizer {
            authorizer
                .authorize_admission(&transaction, scope, context)
                .await?;
        }
        let Some(row) = row else {
            if let Some(authorizer) = &self.initial_admission_authorizer {
                authorizer
                    .ensure_authority_at_commit(&transaction, scope, context)
                    .await?;
            }
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            return Ok(None);
        };
        let stored_digest: String = row
            .try_get("", "request_digest")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if stored_digest != request_digest {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "admission idempotency key was already used for a different request".into(),
            ));
        }
        let installation_id = command_installation_id(&row, backend)?.ok_or_else(|| {
            ModuleInstallationError::Store(
                "committed admission command is missing its installation identity".into(),
            )
        })?;
        let facts =
            stored_admission_permission_facts(&transaction, backend, installation_id, scope)
                .await?
                .ok_or_else(|| {
                    ModuleInstallationError::Store(
                        "committed admission command is missing its scoped installation".into(),
                    )
                })?;
        if reference.is_some_and(|reference| {
            facts.registry != reference.registry
                || facts.repository != reference.repository
                || facts.manifest_digest != reference.digest
        }) {
            return Err(ModuleInstallationError::Store(
                "committed admission command is bound to a different artifact reference".into(),
            ));
        }
        if selection.is_some_and(|(slug, version)| {
            facts.descriptor.slug != slug || facts.descriptor.version != version
        }) {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "admission receipt release does not match confirmed selection".into(),
            ));
        }
        if let Some(authorizer) = &self.initial_admission_authorizer {
            authorizer
                .ensure_authority_at_commit(&transaction, scope, context)
                .await?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(Some(ArtifactAdmissionReplay {
            result: ArtifactAdmissionResult {
                installation_id,
                created: false,
                permission_registration: facts.permission_registration,
            },
            descriptor: facts.descriptor,
        }))
    }
}

#[async_trait]
impl ArtifactAdmissionStore for SeaOrmArtifactInstallationStore {
    async fn find_admission_replay(
        &self,
        command: &ArtifactAdmissionCommand,
        request_digest: &str,
    ) -> Result<Option<ArtifactAdmissionReplay>, ModuleInstallationError> {
        self.find_admission_receipt(
            &command.scope,
            &command.context,
            request_digest,
            Some(&command.reference),
            None,
        )
        .await
    }

    async fn mark_permission_registration_complete(
        &self,
        installation_id: Uuid,
        scope: &ModuleInstallationScope,
    ) -> Result<(), ModuleInstallationError> {
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, scope).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let facts =
            stored_admission_permission_facts(&transaction, backend, installation_id, scope)
                .await?
                .ok_or_else(|| {
                    ModuleInstallationError::Store(
                        "permission registration completion is missing its scoped installation"
                            .into(),
                    )
                })?;
        match facts.permission_registration {
            ArtifactPermissionRegistrationStatus::Registered => {}
            ArtifactPermissionRegistrationStatus::Pending
            | ArtifactPermissionRegistrationStatus::NotRequired => {
                if facts.permission_registration
                    == ArtifactPermissionRegistrationStatus::NotRequired
                    && !facts.descriptor.permissions.is_empty()
                {
                    return Err(ModuleInstallationError::Store(
                        "permission-bearing artifact has an invalid not_required registration state".into(),
                    ));
                }
                let updated = transaction
                    .execute_raw(Statement::from_sql_and_values(
                        backend.db_backend(),
                        format!(
                            "UPDATE module_artifact_admissions \
                             SET permission_registration_status = {} \
                             WHERE installation_id = {} \
                               AND permission_registration_status = {}",
                            backend.placeholder(1),
                            backend.placeholder(2),
                            backend.placeholder(3),
                        ),
                        vec![
                            ArtifactPermissionRegistrationStatus::Registered
                                .as_str()
                                .into(),
                            backend.uuid_value(installation_id),
                            facts.permission_registration.as_str().into(),
                        ],
                    ))
                    .await
                    .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
                if updated.rows_affected() != 1 {
                    // A concurrent exact replay may have committed the same
                    // acknowledgement. Accept only the same scoped descriptor.
                    let current = stored_admission_permission_facts(
                        &transaction,
                        backend,
                        installation_id,
                        scope,
                    )
                    .await?;
                    if !current.is_some_and(|current| {
                        current.permission_registration
                            == ArtifactPermissionRegistrationStatus::Registered
                            && current.descriptor == facts.descriptor
                            && current.registry == facts.registry
                            && current.repository == facts.repository
                            && current.manifest_digest == facts.manifest_digest
                    }) {
                        return Err(ModuleInstallationError::Store(
                            "artifact permission registration state changed before completion"
                                .into(),
                        ));
                    }
                }
            }
        }
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))
    }

    async fn reserve_blob_publication(
        &self,
        staged: &StagedArtifactBlob,
        reserved_at: DateTime<Utc>,
    ) -> Result<(), ModuleInstallationError> {
        validate_blob_publication_reservation(staged)?;
        // Use the same timestamp precision as the generation owner's clock.
        let reserved_at = crate::backend::align_to_storage_precision(reserved_at);
        let expires_at = reserved_at
            .checked_add_signed(chrono::Duration::seconds(
                ARTIFACT_BLOB_PUBLICATION_RESERVATION_LEASE_SECONDS,
            ))
            .ok_or_else(|| {
                ModuleInstallationError::Store(
                    "artifact blob publication reservation lease exceeds the supported timestamp range"
                        .into(),
                )
            })?;
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        // A missing candidate row cannot be locked. Serialize reservation
        // admission with candidate birth and claim on the permanent digest
        // authority, then lock any existing candidate in the same order.
        lock_blob_gc_revision(&transaction, backend, &staged.digest).await?;
        if let Some(candidate) =
            load_blob_gc_candidate(&transaction, backend, &staged.digest, true).await?
            && candidate.state == ArtifactBlobGcCandidateState::Deleting
        {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "artifact blob collection is in progress; retry admission after collection so its bytes are republished"
                    .into(),
            ));
        }
        delete_expired_blob_publication_reservations(
            &transaction,
            backend,
            &staged.digest,
            reserved_at,
        )
        .await?;
        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_blob_publication_reservations \
                     (stage_id, digest, reserved_at, expires_at) VALUES ({}, {}, {}, {})",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                ),
                vec![
                    backend.uuid_value(staged.stage_id),
                    staged.digest.clone().into(),
                    backend.datetime_value(reserved_at),
                    backend.datetime_value(expires_at),
                ],
            ))
            .await
            .map_err(|error| {
                if backend.is_unique_violation(&error) {
                    ModuleInstallationError::AdmissionRevisionConflict(
                        "staged artifact blob already has a publication reservation".into(),
                    )
                } else {
                    ModuleInstallationError::Store(error.to_string())
                }
            })?;
        if inserted.rows_affected() != 1 {
            return Err(ModuleInstallationError::Store(format!(
                "artifact blob publication reservation insert affected {} rows",
                inserted.rows_affected()
            )));
        }
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(())
    }

    async fn release_blob_publication_reservation(
        &self,
        staged: &StagedArtifactBlob,
    ) -> Result<bool, ModuleInstallationError> {
        validate_blob_publication_reservation(staged)?;
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        lock_blob_gc_revision(&transaction, backend, &staged.digest).await?;
        let deleted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "DELETE FROM module_artifact_blob_publication_reservations \
                     WHERE stage_id = {} AND digest = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![
                    backend.uuid_value(staged.stage_id),
                    staged.digest.clone().into(),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if deleted.rows_affected() > 1 {
            return Err(ModuleInstallationError::Store(
                "artifact blob publication reservation release affected multiple rows".into(),
            ));
        }
        let released = deleted.rows_affected() == 1;
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(released)
    }

    async fn commit_admission(
        &self,
        artifact: &InstalledModuleArtifact,
        staged: &StagedArtifactBlob,
        evidence: &ArtifactVerificationEvidence,
        command: &ArtifactAdmissionCommand,
        request_digest: &str,
    ) -> Result<ArtifactAdmissionResult, ModuleInstallationError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &artifact.scope).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if let Some(authorizer) = &self.initial_admission_authorizer {
            authorizer
                .authorize_identity(&transaction, &command.scope, &command.context)
                .await?;
        }
        let committed_at = self.infrastructure.now();
        let (scope_kind, scope_tenant_key) = admission_command_scope(command);
        let reservation = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                admission_command_insert_sql(backend),
                vec![
                    scope_kind.into(),
                    scope_tenant_key.clone().into(),
                    backend.uuid_value(command.context.actor_id),
                    backend.uuid_value(command.context.idempotency_key),
                    command.context.trace_id.clone().into(),
                    backend.uuid_value(command.context.correlation_id),
                    request_digest.into(),
                    backend.datetime_value(committed_at),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if reservation.rows_affected() != 1 {
            if let Some(authorizer) = &self.initial_admission_authorizer {
                authorizer
                    .authorize_admission(&transaction, &command.scope, &command.context)
                    .await?;
            }
            let result = replay_committed_admission(
                &transaction,
                backend,
                command,
                artifact,
                staged,
                request_digest,
                committed_at,
            )
            .await?;
            if let Some(authorizer) = &self.initial_admission_authorizer {
                authorizer
                    .ensure_authority_at_commit(&transaction, &command.scope, &command.context)
                    .await?;
            }
            transaction
                .commit()
                .await
                .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
            return Ok(result);
        }
        super::dependency_resolution::require_reviewed_dependencies_on(
            &transaction,
            command,
            artifact,
            evidence,
        )
        .await?;
        if let Some(authorizer) = &self.initial_admission_authorizer {
            authorizer
                .authorize_admission(&transaction, &command.scope, &command.context)
                .await?;
        }
        fence_blob_gc_candidate_for_admission(&transaction, backend, staged, committed_at).await?;
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                installation_insert_sql(backend),
                installation_values(artifact, None, backend)?,
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        // Project the descriptor's collision-checked UI resources in the
        // same transaction, so activation never has to deserialize every
        // active descriptor to detect a route/slot conflict.
        insert_artifact_ui_resources(&transaction, backend, artifact).await?;
        // Every installation is born at work generation 1. The durable
        // generation row is the fence delivery admission checks: uninstall
        // advances and retires it, after which queued or delayed work for
        // the installation is never admitted again.
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                work_generation_insert_sql(backend),
                vec![
                    backend.uuid_value(artifact.installation_id),
                    backend.datetime_value(committed_at),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                sandbox_policy_insert_sql(backend),
                sandbox_policy_values(artifact, &command.sandbox_policy, backend, &committed_at)?,
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let bound = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                admission_command_bind_sql(backend),
                vec![
                    backend.uuid_value(artifact.installation_id),
                    scope_kind.into(),
                    scope_tenant_key.into(),
                    backend.uuid_value(command.context.actor_id),
                    backend.uuid_value(command.context.idempotency_key),
                    request_digest.into(),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        if bound.rows_affected() != 1 {
            return Err(ModuleInstallationError::Store(
                "admission command reservation became unavailable before installation binding"
                    .into(),
            ));
        }
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                admission_insert_sql(backend),
                admission_values(artifact, staged, evidence, backend, &committed_at)?,
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &command.context,
                    DomainEvent::ModuleArtifactAdmitted {
                        installation_id: artifact.installation_id,
                        artifact_digest: artifact.descriptor.artifact_digest.clone(),
                        media_type: staged.media_type.clone(),
                        size_bytes: staged.size_bytes,
                    },
                ),
            )
            .await
            .map_err(|error| ModuleInstallationError::Outbox(error.to_string()))?;
        if let Some(authorizer) = &self.initial_admission_authorizer {
            authorizer
                .ensure_authority_at_commit(&transaction, &command.scope, &command.context)
                .await?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(ArtifactAdmissionResult {
            installation_id: artifact.installation_id,
            created: true,
            permission_registration: initial_permission_registration_status(&artifact.descriptor),
        })
    }

    async fn referenced_blob_digests(&self) -> Result<BTreeSet<String>, ModuleInstallationError> {
        let (transaction, backend) = self.begin_platform_blob_gc_transaction().await?;
        super::require_complete_admission_visibility(&transaction, backend).await?;
        let rows = transaction
            .query_all_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT admission.payload_digest FROM module_artifact_admissions admission \
                 WHERE NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                 WHERE uninstall.installation_id = admission.installation_id)"
                    .to_string(),
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let referenced = rows
            .into_iter()
            .map(|row| {
                row.try_get("", "payload_digest")
                    .map_err(|error| ModuleInstallationError::Store(error.to_string()))
            })
            .collect::<Result<BTreeSet<String>, ModuleInstallationError>>()?;
        transaction
            .commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(referenced)
    }
}

async fn replay_committed_admission(
    transaction: &sea_orm::DatabaseTransaction,
    backend: SupportedBackend,
    command: &ArtifactAdmissionCommand,
    artifact: &InstalledModuleArtifact,
    staged: &StagedArtifactBlob,
    request_digest: &str,
    committed_at: DateTime<Utc>,
) -> Result<ArtifactAdmissionResult, ModuleInstallationError> {
    let (scope_kind, scope_tenant_key) = admission_command_scope(command);
    let existing = existing_admission_command(
        transaction,
        backend,
        scope_kind,
        &scope_tenant_key,
        command.context.actor_id,
        command.context.idempotency_key,
    )
    .await?
    .ok_or_else(|| {
        ModuleInstallationError::Store(
            "admission command reservation disappeared after a conflict".into(),
        )
    })?;
    if existing.0 != request_digest {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "admission idempotency key was already used for a different request".into(),
        ));
    }
    let installation_id = existing.1.ok_or_else(|| {
        ModuleInstallationError::Store(
            "admission command is still incomplete after its transaction committed".into(),
        )
    })?;
    let facts =
        stored_admission_permission_facts(transaction, backend, installation_id, &command.scope)
            .await?
            .ok_or_else(|| {
                ModuleInstallationError::Store(
                    "committed admission command is missing its scoped installation".into(),
                )
            })?;
    // Unlike the pre-fetch replay, this branch still carries a newly fetched
    // descriptor. A conflicting provider response must not be passed to the
    // caller's permission-registration step for an already committed install.
    if facts.registry != command.reference.registry
        || facts.repository != command.reference.repository
        || facts.manifest_digest != command.reference.digest
        || facts.descriptor != artifact.descriptor
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "concurrent admission replay does not match the committed artifact identity".into(),
        ));
    }
    fence_blob_gc_candidate_for_admission(transaction, backend, staged, committed_at).await?;
    Ok(ArtifactAdmissionResult {
        installation_id,
        created: false,
        permission_registration: facts.permission_registration,
    })
}

fn admission_command_scope(command: &ArtifactAdmissionCommand) -> (&'static str, String) {
    admission_scope_key(&command.scope)
}

fn admission_scope_key(scope: &ModuleInstallationScope) -> (&'static str, String) {
    match scope {
        ModuleInstallationScope::Platform => ("platform", "platform".to_string()),
        ModuleInstallationScope::Tenant { tenant_id } => ("tenant", tenant_id.to_string()),
    }
}

fn admission_command_insert_sql(backend: SupportedBackend) -> String {
    let placeholders = (1..=8)
        .map(|index| backend.placeholder(index))
        .collect::<Vec<_>>();
    format!(
        "INSERT INTO module_artifact_admission_commands (\
            scope_kind, scope_tenant_key, actor_id, idempotency_key, trace_id, correlation_id, request_digest, committed_at\
         ) VALUES ({}) ON CONFLICT DO NOTHING",
        placeholders.join(", "),
    )
}

fn admission_command_bind_sql(backend: SupportedBackend) -> String {
    format!(
        "UPDATE module_artifact_admission_commands SET installation_id = {} \
         WHERE scope_kind = {} AND scope_tenant_key = {} AND actor_id = {} \
           AND idempotency_key = {} AND request_digest = {} AND installation_id IS NULL",
        backend.placeholder(1),
        backend.placeholder(2),
        backend.placeholder(3),
        backend.placeholder(4),
        backend.placeholder(5),
        backend.placeholder(6),
    )
}

async fn existing_admission_command<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    scope_kind: &str,
    scope_tenant_key: &str,
    actor_id: Uuid,
    idempotency_key: Uuid,
) -> Result<Option<(String, Option<Uuid>)>, ModuleInstallationError> {
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT request_digest, installation_id \
                 FROM module_artifact_admission_commands \
                 WHERE scope_kind = {} AND scope_tenant_key = {} \
                   AND actor_id = {} AND idempotency_key = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
            ),
            vec![
                scope_kind.into(),
                scope_tenant_key.into(),
                backend.uuid_value(actor_id),
                backend.uuid_value(idempotency_key),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    row.map(|row| {
        let request_digest = row
            .try_get("", "request_digest")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok((request_digest, command_installation_id(&row, backend)?))
    })
    .transpose()
}

fn command_installation_id(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
) -> Result<Option<Uuid>, ModuleInstallationError> {
    optional_uuid_from_row(row, "installation_id", backend)
}
