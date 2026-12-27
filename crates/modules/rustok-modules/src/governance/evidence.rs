//! Author signature evidence, build attestations, and platform admission recording.

use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement, Value};

use super::admissions::*;
use super::helpers::*;
use super::mapping::*;
use super::receipts::*;
use super::receipts_reviews::lock_publish_request;
use super::staging_alloy::*;
use super::staging_external::*;
use super::validation_results::{
    ClaimedEvidenceRevision, require_claimed_result_revision, require_live_validation_job_lease,
    require_validation_job_claim,
};
use super::validation_work_items::*;
use super::*;

impl SeaOrmModuleGovernanceService {
    /// Records one operator-supplied author signature for the exact artifact
    /// currently attached to a publish request. The signed subject is loaded
    /// under the owner request lock rather than trusted from the transport.
    pub async fn record_author_signature_evidence(
        &self,
        command: ModuleAuthorSignatureEvidenceCommand,
    ) -> Result<ModulePublicationEvidenceResult, ModuleGovernanceError> {
        command.validate()?;
        self.record_publication_evidence_inner(
            ModulePublicationEvidenceCommand {
                request_id: command.request_id.clone(),
                expected_revision: command.expected_revision,
                authority: ModulePublicationEvidenceAuthority::AuthorSignature,
                subject_digest_sha256: "0".repeat(64),
                evidence_reference: command.evidence_reference.clone(),
                issuer_identity: command.signer_identity.clone(),
                policy_revision: command.policy_revision.clone(),
                signature_digest_sha256: None,
                actor_principal: command.actor_principal.clone(),
            },
            None,
            Some(&command),
            None,
        )
        .await
    }

    /// Records a build-service attestation only after the receipt's OCI
    /// identities and declared signature authority have been validated.
    pub async fn record_build_service_attestation(
        &self,
        command: ModuleBuildServiceAttestationCommand,
    ) -> Result<ModulePublicationEvidenceResult, ModuleGovernanceError> {
        command.validate()?;
        self.record_publication_evidence_inner(
            command.publication_evidence()?,
            None,
            None,
            Some(&command),
        )
        .await
    }

    /// Records an admitted platform trust decision only after its exact OCI
    /// manifest, verified payload, policy revisions, and mandatory verification
    /// outcomes are bound to one immutable evidence fingerprint.
    pub async fn record_platform_admission(
        &self,
        command: ModulePlatformAdmissionCommand,
    ) -> Result<ModulePublicationEvidenceResult, ModuleGovernanceError> {
        command.validate()?;
        let backend = SupportedBackend::new(self.db.get_database_backend()).map_err(store_error)?;
        let artifact_origin = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT artifact_origin FROM registry_publish_requests WHERE id = {}",
                    backend.placeholder(1),
                ),
                vec![command.request_id.clone().into()],
            ))
            .await
            .map_err(store_error)?
            .ok_or(ModuleGovernanceError::PublishRequestNotFound)?
            .try_get::<String>("", "artifact_origin")
            .map_err(store_error)?;
        let artifact_origin = ModulePublicationArtifactOrigin::parse(&artifact_origin)
            .ok_or(ModuleGovernanceError::PublishRequestArtifactOriginUnclassified)?;
        let evidence = command.publication_evidence(artifact_origin)?;
        self.record_publication_evidence_inner(evidence, Some(&command), None, None)
            .await
    }

    async fn record_publication_evidence_inner(
        &self,
        mut command: ModulePublicationEvidenceCommand,
        platform_admission: Option<&ModulePlatformAdmissionCommand>,
        author_signature: Option<&ModuleAuthorSignatureEvidenceCommand>,
        build_attestation: Option<&ModuleBuildServiceAttestationCommand>,
    ) -> Result<ModulePublicationEvidenceResult, ModuleGovernanceError> {
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.now_sql();
        lock_publish_request(&tx, backend, &command.request_id).await?;
        let request = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT slug, version, revision, status, artifact_origin, artifact_checksum_sha256, \
                            CAST(requested_by_principal AS TEXT) AS requested_by_principal, \
                            CAST(publisher_principal AS TEXT) AS publisher_principal, \
                            {attachment} AS attachment_revision \
                     FROM registry_publish_requests r WHERE r.id = {}",
                    mark(1), attachment = current_attachment_revision_sql("r"),
                ),
                vec![command.request_id.clone().into()],
            ))
            .await
            .map_err(store_error)?
            .ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
        let slug: String = request.try_get("", "slug").map_err(store_error)?;
        let version: String = request.try_get("", "version").map_err(store_error)?;
        let request_revision: i64 = request.try_get("", "revision").map_err(store_error)?;
        let status: String = request.try_get("", "status").map_err(store_error)?;
        let artifact_origin: String = request
            .try_get("", "artifact_origin")
            .map_err(store_error)?;
        let validation_claim = build_attestation
            .and_then(|build| build.validation_claim.as_ref())
            .or_else(|| {
                platform_admission.and_then(|admission| admission.validation_claim.as_ref())
            });
        if let Some(claim) = validation_claim {
            let job_lock = validation_child_lock(backend, ValidationRequestLocator::JobId);
            let job = tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT j.claim_token, j.claim_actor, j.claim_request_revision FROM registry_validation_jobs j WHERE j.id={} AND j.request_id={} AND j.status='running'{job_lock}",mark(1),mark(2)),
                vec![claim.validation_job_id.clone().into(),command.request_id.clone().into()],
            )).await.map_err(store_error)?.ok_or(ModuleGovernanceError::ValidationJobNotFound)?;
            let claimed =
                require_validation_job_claim(&job, &claim.claim_token, &command.actor_principal)?;
            if status != "validating" || command.expected_revision != request_revision {
                return Err(ModuleGovernanceError::ValidationJobRequestStateMismatch(
                    status,
                ));
            }
            require_live_validation_job_lease(&tx, backend, &claim.validation_job_id).await?;
            require_claimed_result_revision(
                &tx,
                backend,
                ClaimedEvidenceRevision {
                    request_id: &command.request_id,
                    origin: ModulePublicationArtifactOrigin::parse(&artifact_origin)
                        .ok_or(ModuleGovernanceError::PublishRequestArtifactOriginUnclassified)?,
                    claimed,
                    expected: request_revision,
                    job_id: &claim.validation_job_id,
                    actor: &command.actor_principal,
                },
            )
            .await?;
        }
        if let Some(author_signature) = author_signature {
            let requested_by_principal = required_json_text(&request, "requested_by_principal")?;
            let publisher_principal = optional_json_text(&request, "publisher_principal")?;
            let owner_principal = if author_signature.actor_can_manage_modules {
                None
            } else {
                governance_owner_principal_for_slug(&tx, backend, &slug, true).await?
            };
            if !governance_actor_can_manage_request_principals(
                &requested_by_principal,
                publisher_principal.as_ref(),
                owner_principal.as_ref(),
                &author_signature.actor_principal,
                author_signature.actor_can_manage_modules,
            ) {
                return Err(ModuleGovernanceError::PublishRequestAuthorSignatureUnauthorized);
            }
        }
        let attachment_revision = if author_signature.is_some()
            || build_attestation.is_some()
            || platform_admission.is_some()
        {
            Some(
                request
                    .try_get::<Option<i64>>("", "attachment_revision")
                    .map_err(store_error)?
                    .ok_or(ModuleGovernanceError::PublishRequestArtifactAttachmentUnproven)?,
            )
        } else {
            None
        };
        let author_signature_receipt = if let Some(author_signature) = author_signature {
            let subject_digest_sha256: Option<String> = request
                .try_get("", "artifact_checksum_sha256")
                .map_err(store_error)?;
            let subject_digest_sha256 = subject_digest_sha256
                .filter(|digest| is_sha256_hex(digest))
                .ok_or(ModuleGovernanceError::PublishRequestMissingArtifactChecksum)?;
            command = author_signature.publication_evidence(subject_digest_sha256.clone());
            let receipt = AuthorSignatureEvidenceReceipt {
                command: author_signature,
                subject_digest_sha256,
                attachment_revision: attachment_revision
                    .ok_or(ModuleGovernanceError::PublishRequestArtifactAttachmentUnproven)?,
            };
            if let Some(result) = author_signature_evidence_replay(&tx, backend, &receipt).await? {
                tx.commit().await.map_err(store_error)?;
                return Ok(result);
            }
            Some(receipt)
        } else {
            None
        };
        if author_signature.is_some() && command.expected_revision != request_revision {
            return Err(publish_request_revision_conflict(
                &tx,
                backend,
                &command.request_id,
                command.expected_revision,
            )
            .await?);
        }
        if status == "rejected"
            || (author_signature.is_some()
                && !matches!(status.as_str(), "submitted" | "validating" | "approved"))
        {
            return Err(
                ModuleGovernanceError::PublishRequestCannotRecordPublicationEvidence(status),
            );
        }
        let stage_revision = if let Some(build) = build_attestation {
            // Re-read the latest stage *after* acquiring the aggregate lock.
            // A duplicate fact may only replay inside that exact occurrence.
            let valid = tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM registry_publish_build_staging stage WHERE stage.request_id = {} AND stage.expected_revision = {} AND stage.artifact_manifest_digest = {} AND stage.signature_manifest_digest = {} AND ({current_stage})",
                    mark(1), mark(2), mark(3), mark(4),
                    current_stage = current_publication_stage_exists_sql(ModulePublicationArtifactOrigin::PlatformBuilt, "stage")),
                vec![command.request_id.clone().into(), (build.stage_revision - 1).into(), build.receipt.artifact.digest.clone().into(), build.receipt.signature_manifest.digest.clone().into()],
            )).await.map_err(store_error)?.is_some();
            if !valid {
                return Err(ModuleGovernanceError::PlatformPublicationEvidenceSourceUnavailable);
            }
            Some(build.stage_revision)
        } else if let Some(admission) = platform_admission {
            let origin = ModulePublicationArtifactOrigin::parse(&artifact_origin)
                .ok_or(ModuleGovernanceError::PublishRequestArtifactOriginUnclassified)?;
            // Resolve the authority from the locked request, not the earlier host read.
            command = admission.publication_evidence(origin)?;
            let table = publication_stage_table(origin);
            let current_stage = current_publication_stage_exists_sql(origin, "stage");
            let identity = match origin {
                ModulePublicationArtifactOrigin::PlatformBuilt => format!(
                    "stage.artifact_manifest_digest = {} AND stage.component_digest = {}",
                    mark(3),
                    mark(4)
                ),
                ModulePublicationArtifactOrigin::ExternalPrebuilt => format!(
                    "stage.artifact_manifest_digest = {} AND stage.payload_digest = {}",
                    mark(3),
                    mark(4)
                ),
                ModulePublicationArtifactOrigin::AlloyAuthored => {
                    format!("stage.artifact_digest = {}", mark(3))
                }
            };
            let mut values = vec![
                command.request_id.clone().into(),
                (admission.stage_revision - 1).into(),
            ];
            if origin != ModulePublicationArtifactOrigin::AlloyAuthored {
                values.push(admission.reference.digest.clone().into());
            }
            values.push(admission.evidence.payload_digest.clone().into());
            if tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM {table} stage WHERE stage.request_id = {} AND stage.expected_revision = {} AND ({identity}) AND ({current_stage})", mark(1), mark(2)),
                values,
            )).await.map_err(store_error)?.is_none() {
                return Err(ModuleGovernanceError::InvalidPlatformAdmissionCommand);
            }
            Some(admission.stage_revision)
        } else {
            None
        };
        if let Some(platform_admission) = platform_admission {
            if platform_admission.descriptor.slug != slug
                || platform_admission.descriptor.version != version
            {
                return Err(ModuleGovernanceError::InvalidPlatformAdmissionCommand);
            }
            match artifact_origin.as_str() {
                origin if origin == ModulePublicationArtifactOrigin::AlloyAuthored.as_str() => {
                    let checksum = request
                        .try_get::<Option<String>>("", "artifact_checksum_sha256")
                        .map_err(store_error)?
                        .filter(|checksum| is_sha256_hex(checksum))
                        .ok_or(ModuleGovernanceError::PublishRequestMissingArtifactChecksum)?;
                    let artifact_digest = format!("sha256:{checksum}");
                    if platform_admission.evidence.payload_digest != artifact_digest
                        || platform_admission.descriptor.artifact_digest != artifact_digest
                        || platform_admission.evidence.media_type
                            != rustok_sandbox::RHAI_WORKSPACE_MEDIA_TYPE
                    {
                        return Err(ModuleGovernanceError::InvalidPlatformAdmissionCommand);
                    }
                    let staged_descriptor = alloy_descriptor_for_validation_work_item(
                        &tx,
                        backend,
                        &command.request_id,
                        &slug,
                        &version,
                        &artifact_digest,
                    )
                    .await?;
                    if staged_descriptor != platform_admission.descriptor {
                        return Err(ModuleGovernanceError::InvalidPlatformAdmissionCommand);
                    }
                }
                origin if origin == ModulePublicationArtifactOrigin::ExternalPrebuilt.as_str() => {
                    let source = super::staging_external::load_current_external_publication_source(
                        &tx,
                        &command.request_id,
                    )
                    .await?;
                    let provenance_matches =
                        platform_admission.evidence.evidence.iter().any(|evidence| {
                            evidence.kind == crate::TrustEvidenceKind::Provenance
                                && evidence.reference == source.provenance_reference
                                && evidence.digest == source.provenance_digest
                        });
                    if platform_admission.validation_claim.is_none()
                        || source.stage_revision != platform_admission.stage_revision
                        || source.request_revision != request_revision
                        || source.artifact.reference != platform_admission.reference
                        || source.artifact.payload_digest
                            != platform_admission.evidence.payload_digest
                        || source.artifact.descriptor_digest
                            != crate::canonical_artifact_descriptor_digest(
                                &platform_admission.descriptor,
                            )
                        || source.provenance_policy_revision
                            != super::helpers::platform_admission_policy_revision(
                                &platform_admission.evidence,
                            )
                        || !provenance_matches
                    {
                        return Err(ModuleGovernanceError::InvalidPlatformAdmissionCommand);
                    }
                }
                origin if origin == ModulePublicationArtifactOrigin::PlatformBuilt.as_str() => {}
                _ => return Err(ModuleGovernanceError::PublishRequestArtifactOriginUnclassified),
            }
        }

        let authority = command.authority.as_str();
        let evidence_digest_sha256 = match (attachment_revision, stage_revision) {
            (Some(generation), Some(stage)) => {
                staged_publication_evidence_digest_sha256(&command, generation, stage)
            }
            (Some(generation), None) => {
                author_signature_evidence_digest_sha256(&command, generation)
            }
            (None, None) => publication_evidence_digest_sha256(&command),
            (None, Some(_)) => {
                return Err(ModuleGovernanceError::PublishRequestArtifactAttachmentUnproven);
            }
        };
        let evidence_id = self.infrastructure.prefixed_id("rpe");
        // Bound evidence is immutable even against SQLite INSERT OR REPLACE.
        // Deduplicate under the request lock without repairing lost contracts.
        let existing_bound_fact = if attachment_revision.is_some() {
            tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT id FROM registry_publication_evidence WHERE request_id = {} AND evidence_digest_sha256 = {}", mark(1), mark(2)),
                vec![command.request_id.clone().into(), evidence_digest_sha256.clone().into()],
            )).await.map_err(store_error)?.is_some()
        } else {
            false
        };
        let inserted = if existing_bound_fact {
            false
        } else {
            if stage_revision.is_some() {
                if !matches!(status.as_str(), "submitted" | "validating" | "approved") {
                    return Err(
                        ModuleGovernanceError::PublishRequestCannotRecordPublicationEvidence(
                            status,
                        ),
                    );
                }
                if command.expected_revision != request_revision {
                    return Err(publish_request_revision_conflict(
                        &tx,
                        backend,
                        &command.request_id,
                        command.expected_revision,
                    )
                    .await?);
                }
            }
            tx
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO registry_publication_evidence \
                 (id, request_id, authority, subject_digest_sha256, evidence_reference, \
                  issuer_identity, policy_revision, signature_digest_sha256, evidence_digest_sha256, \
                  recorded_by_principal, attachment_revision, stage_revision, recorded_request_revision, validation_job_id, created_at) \
                 VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {now}) \
                 ON CONFLICT (request_id, evidence_digest_sha256) DO NOTHING",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4),
                    mark(5),
                    mark(6),
                    mark(7),
                    mark(8),
                    mark(9),
                    mark(10), mark(11), mark(12), mark(13), mark(14),
                ),
                vec![
                    evidence_id.clone().into(),
                    command.request_id.clone().into(),
                    authority.into(),
                    command.subject_digest_sha256.clone().into(),
                    command.evidence_reference.clone().into(),
                    command.issuer_identity.clone().into(),
                    command.policy_revision.clone().into(),
                    command.signature_digest_sha256.clone().into(),
                    evidence_digest_sha256.clone().into(),
                    Value::Json(Some(Box::new(command.actor_principal.clone()))),
                    attachment_revision.into(),
                    stage_revision.into(),
                    stage_revision.map(|_| command.expected_revision + 1).into(),
                    validation_claim.map(|claim| claim.validation_job_id.clone()).into(),
                ],
            ))
            .await
            .map_err(store_error)?.rows_affected() == 1
        };
        if let Some(platform_admission) = platform_admission {
            if platform_admission.descriptor.slug != slug
                || platform_admission.descriptor.version != version
            {
                return Err(ModuleGovernanceError::InvalidPlatformAdmissionCommand);
            }
            persist_platform_admission_contract(
                &tx,
                backend,
                platform_admission,
                &command.evidence_reference,
                &evidence_digest_sha256,
                attachment_revision
                    .ok_or(ModuleGovernanceError::PublishRequestArtifactAttachmentUnproven)?,
                inserted,
            )
            .await?;
        }
        if !inserted {
            let existing = tx
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT id, recorded_request_revision, attachment_revision, stage_revision, validation_job_id FROM registry_publication_evidence \
                         WHERE request_id = {} AND evidence_digest_sha256 = {}",
                        mark(1),
                        mark(2),
                    ),
                    vec![
                        command.request_id.clone().into(),
                        evidence_digest_sha256.into(),
                    ],
                ))
                .await
                .map_err(store_error)?
                .ok_or_else(|| {
                    ModuleGovernanceError::Store(
                        "publication evidence conflict did not expose its existing record"
                            .to_string(),
                    )
                })?;
            // An external admission is not a job-independent success receipt.
            // Even an identical verifier fingerprint cannot be replayed by a
            // successor claim; the stage must be explicitly re-reviewed.
            if artifact_origin == ModulePublicationArtifactOrigin::ExternalPrebuilt.as_str()
                && platform_admission.is_some()
                && optional_column::<String>(&existing, "validation_job_id")?.as_ref()
                    != validation_claim.map(|claim| &claim.validation_job_id)
            {
                return Err(ModuleGovernanceError::PublishRequestMissingExternalPrebuiltStage);
            }
            let evidence_id: String = existing.try_get("", "id").map_err(store_error)?;
            // A staged duplicate may return only the reviewed current
            // revision or the original settled revision. It must never
            // give a stale verifier authority over intervening mutations.
            let request_revision = if let Some(stage) = stage_revision {
                let recorded = existing
                    .try_get::<Option<i64>>("", "recorded_request_revision")
                    .map_err(store_error)?
                    .filter(|revision| *revision > stage && *revision <= request_revision)
                    .ok_or(ModuleGovernanceError::PublicationIdempotencyConflict)?;
                if existing
                    .try_get::<Option<i64>>("", "stage_revision")
                    .map_err(store_error)?
                    != Some(stage)
                    || existing
                        .try_get::<Option<i64>>("", "attachment_revision")
                        .map_err(store_error)?
                        != attachment_revision
                {
                    return Err(ModuleGovernanceError::PublicationIdempotencyConflict);
                }
                if command.expected_revision == request_revision {
                    request_revision
                } else if command.expected_revision == recorded - 1 {
                    recorded
                } else {
                    return Err(publish_request_revision_conflict(
                        &tx,
                        backend,
                        &command.request_id,
                        command.expected_revision,
                    )
                    .await?);
                }
            } else {
                request_revision
            };
            let result = ModulePublicationEvidenceResult {
                evidence_id,
                recorded: false,
                attachment_revision,
                stage_revision,
                request_revision,
            };
            if let Some(receipt) = author_signature_receipt.as_ref() {
                record_author_signature_evidence_receipt(
                    &self.infrastructure,
                    &tx,
                    backend,
                    now,
                    receipt,
                    &result,
                )
                .await?;
            }
            if let Some(claim) = validation_claim {
                require_live_validation_job_lease(&tx, backend, &claim.validation_job_id).await?;
            }
            tx.commit().await.map_err(store_error)?;
            return Ok(result);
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
                self.infrastructure.prefixed_id("rge").into(),
                slug.into(),
                command.request_id.clone().into(),
                "publication_evidence_recorded".into(),
                Value::Json(Some(Box::new(command.actor_principal.clone()))),
                Value::Json(Some(Box::new(serde_json::json!({
                    "evidence_id": evidence_id.clone(),
                    "authority": authority,
                    "subject_digest_sha256": command.subject_digest_sha256.clone(),
                    "policy_revision": command.policy_revision.clone(),
                    "attachment_revision": attachment_revision,
                    "stage_revision": stage_revision,
                })))),
            ],
        ))
        .await
        .map_err(store_error)?;
        if artifact_origin == ModulePublicationArtifactOrigin::ExternalPrebuilt.as_str() {
            reconcile_external_prebuilt_security_stage(
                &self.infrastructure,
                &tx,
                backend,
                &command.request_id,
                &command.actor_principal,
            )
            .await?;
        } else if artifact_origin == ModulePublicationArtifactOrigin::AlloyAuthored.as_str() {
            reconcile_alloy_authored_security_stage(
                &self.infrastructure,
                &tx,
                backend,
                &command.request_id,
                &command.actor_principal,
            )
            .await?;
        }
        let result = ModulePublicationEvidenceResult {
            evidence_id,
            recorded: true,
            attachment_revision,
            stage_revision,
            request_revision: request_revision + 1,
        };
        if let Some(receipt) = author_signature_receipt.as_ref() {
            record_author_signature_evidence_receipt(
                &self.infrastructure,
                &tx,
                backend,
                now,
                receipt,
                &result,
            )
            .await?;
        }
        if let Some(claim) = validation_claim {
            require_live_validation_job_lease(&tx, backend, &claim.validation_job_id).await?;
        }
        tx.commit().await.map_err(store_error)?;
        Ok(result)
    }
}

pub(crate) async fn load_publication_evidence_contract(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request_id: &str,
    authority: ModulePublicationEvidenceAuthority,
    subject_digest_sha256: &str,
) -> Result<(String, String), ModuleGovernanceError> {
    let mark = |position| backend.placeholder(position);
    let current = match authority {
        ModulePublicationEvidenceAuthority::AuthorSignature => {
            current_author_signature_exists_sql("e")
        }
        ModulePublicationEvidenceAuthority::BuildServiceAttestation => {
            current_build_attestation_exists_sql("e")
        }
        _ => return Err(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract),
    };
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT evidence_reference, evidence_digest_sha256 \
                 FROM registry_publication_evidence e \
                 WHERE request_id = {} AND authority = {} AND subject_digest_sha256 = {} \
                   AND ({current}) \
                 ORDER BY created_at DESC, id DESC LIMIT 1",
                mark(1),
                mark(2),
                mark(3),
            ),
            vec![
                request_id.to_string().into(),
                authority.as_str().into(),
                subject_digest_sha256.to_string().into(),
            ],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract)?;
    let reference = row
        .try_get::<String>("", "evidence_reference")
        .map_err(store_error)?;
    let digest = row
        .try_get::<String>("", "evidence_digest_sha256")
        .map_err(store_error)?;
    if !is_sha256_hex(&digest) {
        return Err(ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract);
    }
    Ok((reference, format!("sha256:{digest}")))
}
