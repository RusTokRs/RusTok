//! Publication execution and transactional release activation.

use super::mapping::{governance_actor_can_approve_publication, governance_principal_user_id};
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement, Value};

use super::admissions::*;
use super::helpers::*;
use super::publication_verification::*;
use super::*;

impl SeaOrmModuleGovernanceService {
    /// Publishes an approved request as one durable governance transition.
    ///
    /// The host performs authorization and assembles any override evidence;
    /// this owner transaction persists the complete release projection, owner
    /// binding, request finalization, and immutable audit facts together.
    pub async fn publish_request(
        &self,
        command: ModulePublishRequestPublicationCommand,
    ) -> Result<ModulePublishRequestDecisionResult, ModuleGovernanceError> {
        let command = command.normalized()?;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.now_sql();
        let request_lock = if backend == SupportedBackend::Postgres {
            " FOR UPDATE"
        } else {
            ""
        };
        // Discover the immutable slug/version without locking the request row
        // first. Reserve the platform and release-witness fences before the
        // request row, then re-read and validate both values under that lock.
        let slug_query = |lock: &str| {
            Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT slug, version FROM registry_publish_requests WHERE id = {}{lock}",
                    mark(1)
                ),
                vec![command.request_id.clone().into()],
            )
        };
        let row = tx
            .query_one_raw(slug_query(""))
            .await
            .map_err(store_error)?
            .ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
        let fenced_slug: String = required_column(&row, "slug")?;
        let fenced_version: String = required_column(&row, "version")?;
        crate::installation::acquire_artifact_activation_lock(
            &tx,
            &crate::ModuleInstallationScope::Platform,
            &fenced_slug,
        )
        .await
        .map_err(store_error)?;
        crate::installation::acquire_registry_release_authority_fence(
            &tx,
            &fenced_slug,
            &fenced_version,
        )
        .await
        .map_err(store_error)?;
        let row = tx
            .query_one_raw(slug_query(request_lock))
            .await
            .map_err(store_error)?
            .ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
        if required_column::<String>(&row, "slug")? != fenced_slug
            || required_column::<String>(&row, "version")? != fenced_version
        {
            return Err(ModuleGovernanceError::Store(
                "registry publication slug/version changed during fence acquisition".into(),
            ));
        }
        if let Some(result) = read_publication_decision_receipt(
            &tx,
            backend,
            &command,
            &fenced_slug,
            &fenced_version,
            false,
        )
        .await?
        {
            tx.rollback().await.map_err(store_error)?;
            return Ok(result);
        }

        let verified = match verify_publish_request_prerequisites(&tx, backend, &command).await {
            Ok(v) => v,
            Err(e) => {
                if let Err(rollback_err) = tx.rollback().await {
                    tracing::warn!(%rollback_err, "failed to rollback module publication transaction");
                }
                return Err(e);
            }
        };
        let slug = verified.slug;
        let version = verified.version;
        let crate_name = verified.crate_name;
        let default_locale = verified.default_locale;
        let ownership = verified.ownership;
        let trust_level = verified.trust_level;
        let license = verified.license;
        let entry_type = verified.entry_type;
        let marketplace = verified.marketplace;
        let ui_packages = verified.ui_packages;
        let artifact_storage_key = verified.artifact_storage_key;
        let checksum_sha256 = verified.checksum_sha256;
        let artifact_size = verified.artifact_size;
        let artifact_origin = verified.artifact_origin;
        let translations = verified.translations;

        let publisher_principal =
            resolve_publication_publisher(&tx, backend, &command, &slug).await?;
        let approval_override =
            resolve_approval_override(&tx, backend, &command, artifact_origin).await?;
        let command_approval_override = approval_override
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(store_error)?;
        let witness =
            super::receipts::require_publication_stage_witness(&tx, backend, &command.request_id)
                .await?;
        let approval_evidence_digest = record_atomic_marketplace_approval(
            &self.infrastructure,
            &tx,
            backend,
            &command,
            &slug,
            &checksum_sha256,
            witness,
        )
        .await?;

        if let Some(override_evidence) = &approval_override {
            tx.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO registry_governance_events \
                     (id, slug, request_id, release_id, event_type, actor_principal, \
                      publisher_principal, details, created_at) \
                     VALUES ({}, {}, {}, NULL, 'publish_approval_override', {}, {}, {}, {now})",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4),
                    mark(5),
                    mark(6),
                ),
                vec![
                    self.infrastructure.prefixed_id("rge").into(),
                    slug.clone().into(),
                    command.request_id.clone().into(),
                    Value::Json(Some(Box::new(command.actor_principal.clone()))),
                    Value::Json(Some(Box::new(publisher_principal.clone()))),
                    Value::Json(Some(Box::new(serde_json::json!({
                        "version": version,
                        "reason": override_evidence.reason,
                        "reason_code": override_evidence.reason_code,
                        "validation_stages": override_evidence.validation_stages,
                        "attachment_revision": witness.attachment_revision,
                        "stage_revision": witness.stage_revision,
                    })))),
                ],
            ))
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        }

        let (artifact_contract, artifact_descriptor, artifact_lineage) =
            canonical_marketplace_artifact_contract(
                &tx,
                backend,
                &command.request_id,
                &slug,
                &version,
                artifact_origin,
                (&checksum_sha256, &approval_evidence_digest),
            )
            .await?;

        let existing_release = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT id FROM registry_module_releases WHERE slug = {} AND version = {}",
                    mark(1),
                    mark(2),
                ),
                vec![slug.clone().into(), version.clone().into()],
            ))
            .await
            .map_err(store_error)?;
        if existing_release.is_some() {
            return Err(ModuleGovernanceError::PublishRequestReleaseAlreadyExists {
                slug,
                version,
            });
        }
        let release_id = self.infrastructure.prefixed_id("rrel");
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO registry_module_releases \
                 (id, request_id, slug, version, crate_name, default_locale, ownership, trust_level, \
                  license, entry_type, artifact_origin, marketplace, ui_packages, status, publisher_principal, \
                  artifact_storage_key, checksum_sha256, artifact_size, yanked_reason, \
                  yanked_by_principal, yanked_at, published_at, created_at, updated_at) \
                 VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, 'active', {}, {}, {}, {}, \
                         NULL, NULL, NULL, {now}, {now}, {now})",
                mark(1), mark(2), mark(3), mark(4), mark(5), mark(6), mark(7), mark(8),
                mark(9), mark(10), mark(11), mark(12), mark(13), mark(14), mark(15), mark(16), mark(17),
            ),
            vec![
                release_id.clone().into(), command.request_id.clone().into(), slug.clone().into(),
                version.clone().into(), crate_name.into(), default_locale.into(), ownership.into(),
                trust_level.into(), license.into(), entry_type.into(),
                artifact_origin.as_str().into(), Value::Json(Some(Box::new(marketplace))), Value::Json(Some(Box::new(ui_packages))),
                Value::Json(Some(Box::new(publisher_principal.clone()))),
                artifact_storage_key.into(), checksum_sha256.clone().into(), artifact_size.into(),
            ],
        ))
        .await
        .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;

        persist_published_artifact_contract(
            &tx,
            backend,
            &release_id,
            &command.request_id,
            &artifact_contract,
            &artifact_descriptor,
            &artifact_lineage,
        )
        .await?;

        for (locale, name, description) in translations {
            tx.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO registry_module_release_translations \
                     (release_id, locale, name, description, created_at, updated_at) \
                     VALUES ({}, {}, {}, {}, {now}, {now})",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4),
                ),
                vec![
                    release_id.clone().into(),
                    locale.into(),
                    name.into(),
                    description.into(),
                ],
            ))
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        }

        let existing_owner = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT CAST(owner_principal AS TEXT) AS owner_principal \
                     FROM registry_module_owners WHERE slug = {}",
                    mark(1)
                ),
                vec![slug.clone().into()],
            ))
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let owner_transition: Option<(&str, Option<serde_json::Value>)> = if let Some(
            existing_owner,
        ) = existing_owner
        {
            let previous_owner: serde_json::Value = serde_json::from_str(
                &existing_owner
                    .try_get::<String>("", "owner_principal")
                    .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?,
            )
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            if previous_owner == publisher_principal {
                tx.execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "UPDATE registry_module_owners SET bound_by_principal = {}, updated_at = {now} \
                         WHERE slug = {}",
                        mark(1), mark(2),
                    ),
                    vec![
                        Value::Json(Some(Box::new(command.actor_principal.clone()))),
                        slug.clone().into(),
                    ],
                ))
                .await
                .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
                None
            } else {
                // The effective publisher was derived from the locked owner
                // binding. Publication is not an owner-transfer operation.
                return Err(ModuleGovernanceError::OwnerAlreadyBound);
            }
        } else {
            tx.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO registry_module_owners \
                     (slug, owner_principal, bound_by_principal, bound_at, updated_at) \
                     VALUES ({}, {}, {}, {now}, {now})",
                    mark(1),
                    mark(2),
                    mark(3),
                ),
                vec![
                    slug.clone().into(),
                    Value::Json(Some(Box::new(publisher_principal.clone()))),
                    Value::Json(Some(Box::new(command.actor_principal.clone()))),
                ],
            ))
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
            Some(("initial", None))
        };
        if let Some((mode, previous_owner)) = owner_transition {
            tx.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO registry_governance_events \
                     (id, slug, request_id, release_id, event_type, actor_principal, \
                      publisher_principal, details, created_at) \
                     VALUES ({}, {}, {}, {}, 'owner_bound', {}, {}, {}, {now})",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4),
                    mark(5),
                    mark(6),
                    mark(7),
                ),
                vec![
                    self.infrastructure.prefixed_id("rge").into(),
                    slug.clone().into(),
                    command.request_id.clone().into(),
                    release_id.clone().into(),
                    Value::Json(Some(Box::new(command.actor_principal.clone()))),
                    Value::Json(Some(Box::new(publisher_principal.clone()))),
                    Value::Json(Some(Box::new(serde_json::json!({
                        "owner_transition": {
                            "previous_owner": previous_owner,
                            "new_owner": publisher_principal,
                            "bound_by": command.actor_principal,
                        },
                        "mode": mode,
                    })))),
                ],
            ))
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        }

        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO registry_publication_operations \
                 (operation_id, request_id, idempotency_key, expected_revision, actor_id, trace_id, correlation_id, \
                  actor_principal, publisher_principal, allow_owner_rebind, approval_override, \
                  release_id, committed_at) \
                 VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {now})",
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
            ),
            vec![
                backend.uuid_value(self.infrastructure.new_id()),
                command.request_id.clone().into(),
                backend.uuid_value(command.context.idempotency_key),
                command.expected_revision.into(),
                backend.uuid_value(command.context.actor_id),
                command.context.trace_id.clone().into(),
                backend.uuid_value(command.context.correlation_id),
                Value::Json(Some(Box::new(command.actor_principal.clone()))),
                Value::Json(Some(Box::new(publisher_principal.clone()))),
                command.actor_can_manage_modules.into(),
                Value::Json(command_approval_override.clone().map(Box::new)),
                release_id.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?;

        let request_updated = tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE registry_publish_requests SET status = 'published', approved_by_principal = {}, \
                 approved_at = {now}, published_at = {now}, revision = revision + 1, updated_at = {now} \
                 WHERE id = {} AND revision = {}",
                mark(1), mark(2), mark(3),
            ),
            vec![
                Value::Json(Some(Box::new(command.actor_principal.clone()))),
                command.request_id.clone().into(),
                command.expected_revision.into(),
            ],
        ))
        .await
        .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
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
                 VALUES ({}, {}, {}, {}, 'release_published', {}, {}, {}, {now})",
                mark(1),
                mark(2),
                mark(3),
                mark(4),
                mark(5),
                mark(6),
                mark(7),
            ),
            vec![
                self.infrastructure.prefixed_id("rge").into(),
                slug.into(),
                command.request_id.clone().into(),
                release_id.into(),
                Value::Json(Some(Box::new(command.actor_principal.clone()))),
                Value::Json(Some(Box::new(publisher_principal))),
                Value::Json(Some(Box::new(serde_json::json!({
                    "version": version,
                    "status": "published",
                    "artifact_origin": artifact_origin.as_str(),
                    "checksum_sha256": checksum_sha256,
                    "release_status": "active",
                    "attachment_revision": witness.attachment_revision,
                    "stage_revision": witness.stage_revision,
                    "approval_evidence_digest": approval_evidence_digest,
                })))),
            ],
        ))
        .await
        .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let result = read_publication_decision_receipt(
            &tx,
            backend,
            &command,
            &fenced_slug,
            &fenced_version,
            true,
        )
        .await?
        .ok_or(ModuleGovernanceError::PublishedRequestMissingRelease)?;
        tx.commit()
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        Ok(result)
    }
}

async fn read_publication_decision_receipt(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    command: &ModulePublishRequestPublicationCommand,
    fenced_slug: &str,
    fenced_version: &str,
    require_current: bool,
) -> Result<Option<ModulePublishRequestDecisionResult>, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let request_lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let existing_operation = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT expected_revision, CAST(actor_principal AS TEXT) AS actor_principal, \
                     CAST(publisher_principal AS TEXT) AS publisher_principal, \
                     CAST(allow_owner_rebind AS TEXT) AS allow_owner_rebind, \
                     CAST(approval_override AS TEXT) AS approval_override, \
                     CAST(actor_id AS TEXT) AS actor_id, trace_id, \
                     CAST(correlation_id AS TEXT) AS correlation_id, release_id, \
                     (SELECT COUNT(*) FROM registry_publication_operations same_request WHERE same_request.request_id = o.request_id) AS receipt_count \
                     FROM registry_publication_operations o \
                     WHERE o.request_id = {} AND o.idempotency_key = {}{request_lock}",
                mark(1),
                mark(2),
            ),
            vec![
                command.request_id.clone().into(),
                backend.uuid_value(command.context.idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    if let Some(operation) = existing_operation {
        let stored_actor: serde_json::Value = serde_json::from_str(
            &operation
                .try_get::<String>("", "actor_principal")
                .map_err(store_error)?,
        )
        .map_err(store_error)?;
        let stored_publisher: serde_json::Value = serde_json::from_str(
            &operation
                .try_get::<String>("", "publisher_principal")
                .map_err(store_error)?,
        )
        .map_err(store_error)?;
        let stored_override: Option<ModulePublishApprovalOverride> = operation
            .try_get::<Option<String>>("", "approval_override")
            .map_err(store_error)?
            .map(|value| serde_json::from_str::<ModulePublishApprovalOverride>(&value))
            .transpose()
            .map_err(store_error)?;
        let stored_allow_owner_rebind = operation
            .try_get::<String>("", "allow_owner_rebind")
            .map_err(store_error)?;
        let stored_actor_id = operation
            .try_get::<String>("", "actor_id")
            .map_err(store_error)?;
        let expected_allow_owner_rebind = if backend == SupportedBackend::Postgres {
            if command.actor_can_manage_modules {
                "true"
            } else {
                "false"
            }
        } else if command.actor_can_manage_modules {
            "1"
        } else {
            "0"
        };
        let stored_expected_revision: Option<i64> = operation
            .try_get("", "expected_revision")
            .map_err(store_error)?;
        if stored_expected_revision != Some(command.expected_revision)
            || !governance_principal_user_id(&stored_publisher)
                .is_some_and(|id| id.eq_ignore_ascii_case(&command.expected_publisher_id))
            || stored_actor != command.actor_principal
            || stored_allow_owner_rebind != expected_allow_owner_rebind
            || stored_override.as_ref().map(|value| &value.reason) != command.reason.as_ref()
            || stored_override.as_ref().map(|value| &value.reason_code)
                != command.reason_code.as_ref()
            || stored_actor_id != command.context.actor_id.to_string()
        {
            return Err(ModuleGovernanceError::PublicationIdempotencyConflict);
        }
        if required_column::<i64>(&operation, "receipt_count")? != 1 {
            return Err(ModuleGovernanceError::Store(
                "registry publication receipt is ambiguous".into(),
            ));
        }
        let release_id: String = operation.try_get("", "release_id").map_err(store_error)?;
        let release_exists = tx
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT release.id, release.checksum_sha256, CAST(release.publisher_principal AS TEXT) AS publisher_principal, CAST(artifact.artifact AS TEXT) AS artifact \
                         FROM registry_module_releases AS release \
                         INNER JOIN registry_module_release_artifacts AS artifact \
                           ON artifact.release_id = release.id \
                         WHERE release.id = {} AND release.request_id = {} \
                         AND artifact.request_id = release.request_id AND release.slug = {} AND release.version = {} LIMIT 1",
                        mark(1), mark(2), mark(3), mark(4)
                    ),
                    vec![release_id.into(), command.request_id.clone().into(), fenced_slug.to_owned().into(), fenced_version.to_owned().into()],
                ))
                .await
                .map_err(store_error)?;
        let release =
            release_exists.ok_or(ModuleGovernanceError::PublishedRequestMissingRelease)?;
        if required_json_text(&release, "publisher_principal")? != stored_publisher {
            return Err(ModuleGovernanceError::PublishedRequestMissingRelease);
        }
        // Read-only redelivery is not a substitute for current authority,
        // nor proof that the original exact approval still exists.
        resolve_publication_publisher(tx, backend, command, fenced_slug).await?;
        require_marketplace_approval_replay(tx, backend, command, &release).await?;
        let settled = command
            .expected_revision
            .checked_add(1)
            .ok_or(ModuleGovernanceError::InvalidPublishRequestPublicationCommand)?;
        let request = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT status, revision FROM registry_publish_requests WHERE id = {}",
                    mark(1)
                ),
                [command.request_id.clone().into()],
            ))
            .await
            .map_err(store_error)?
            .ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
        let current_revision: i64 = required_column(&request, "revision")?;
        if required_column::<String>(&request, "status")? != "published"
            || current_revision < settled
            || (require_current && current_revision != settled)
        {
            return Err(ModuleGovernanceError::PublishedRequestMissingRelease);
        }
        return Ok(Some(ModulePublishRequestDecisionResult {
            request_id: command.request_id.clone(),
            slug: fenced_slug.to_owned(),
            version: fenced_version.to_owned(),
            resulting_status: "published".into(),
            resulting_revision: settled,
        }));
    }

    Ok(None)
}

/// Resolve publisher and independent platform reviewer from the current locked
/// aggregate, never from host-supplied publisher or a prior evidence receipt.
async fn resolve_publication_publisher(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    command: &ModulePublishRequestPublicationCommand,
    slug: &str,
) -> Result<serde_json::Value, ModuleGovernanceError> {
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT CAST(requested_by_principal AS TEXT) AS requested_by_principal, CAST(publisher_principal AS TEXT) AS publisher_principal FROM registry_publish_requests WHERE id = {}", backend.placeholder(1)),
        vec![command.request_id.clone().into()],
    )).await.map_err(store_error)?.ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
    let requested = required_json_text(&row, "requested_by_principal")?;
    let publisher = optional_json_text(&row, "publisher_principal")?;
    let owner = governance_owner_principal_for_slug(tx, backend, slug, true).await?;
    let effective = owner
        .or_else(|| publisher.clone())
        .unwrap_or_else(|| requested.clone());
    if !governance_actor_can_approve_publication(
        &requested,
        publisher.as_ref(),
        Some(&effective),
        &command.actor_principal,
        command.actor_can_manage_modules,
    ) {
        return Err(ModuleGovernanceError::PublishRequestMarketplaceApprovalUnauthorized);
    }
    if !governance_principal_user_id(&effective)
        .is_some_and(|id| id.eq_ignore_ascii_case(&command.expected_publisher_id))
    {
        return Err(ModuleGovernanceError::PublishRequestPublisherConflict);
    }
    Ok(effective)
}

fn marketplace_approval_evidence_command(
    command: &ModulePublishRequestPublicationCommand,
    checksum: &str,
) -> ModulePublicationEvidenceCommand {
    ModulePublicationEvidenceCommand {
        request_id: command.request_id.clone(),
        expected_revision: command.expected_revision,
        authority: ModulePublicationEvidenceAuthority::MarketplaceApproval,
        subject_digest_sha256: checksum.to_string(),
        evidence_reference: format!(
            "registry://publish-requests/{}/marketplace-approval/{checksum}/revision/{}",
            command.request_id, command.expected_revision
        ),
        issuer_identity: format!("user:{}", command.context.actor_id),
        policy_revision: MARKETPLACE_APPROVAL_POLICY_REVISION.to_string(),
        signature_digest_sha256: None,
        actor_principal: command.actor_principal.clone(),
    }
}

async fn require_marketplace_approval_replay(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    command: &ModulePublishRequestPublicationCommand,
    release: &sea_orm::QueryResult,
) -> Result<(), ModuleGovernanceError> {
    let checksum: String = required_column(release, "checksum_sha256")?;
    let artifact: crate::ModuleMarketplaceArtifactRelease =
        serde_json::from_str(&required_column::<String>(release, "artifact")?)
            .map_err(store_error)?;
    artifact
        .validate()
        .map_err(|_| ModuleGovernanceError::PublishRequestMissingCanonicalArtifactContract)?;
    let witness =
        super::receipts::require_publication_stage_witness(tx, backend, &command.request_id)
            .await?;
    let settled = command.expected_revision + 1;
    if witness.request_revision < settled || witness.stage_revision > command.expected_revision {
        return Err(ModuleGovernanceError::PublishRequestMissingMarketplaceApproval);
    }
    let evidence = marketplace_approval_evidence_command(command, &checksum);
    let digest = staged_publication_evidence_digest_sha256(
        &evidence,
        witness.attachment_revision,
        witness.stage_revision,
    );
    if !artifact.evidence.iter().any(|e| {
        e.kind == crate::ModuleMarketplaceEvidenceKind::MarketplaceApproval
            && e.reference == evidence.evidence_reference
            && e.digest == format!("sha256:{digest}")
    }) {
        return Err(ModuleGovernanceError::PublishRequestMissingMarketplaceApproval);
    }
    let mark = |n| backend.placeholder(n);
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT CAST(recorded_by_principal AS TEXT) AS recorded_by_principal FROM registry_publication_evidence WHERE request_id={} AND authority='marketplace_approval' AND evidence_digest_sha256={} AND subject_digest_sha256={} AND evidence_reference={} AND issuer_identity={} AND policy_revision={} AND attachment_revision={} AND stage_revision={} AND recorded_request_revision={}", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6), mark(7), mark(8), mark(9)),
        vec![command.request_id.clone().into(), digest.into(), checksum.into(), evidence.evidence_reference.into(), evidence.issuer_identity.into(), evidence.policy_revision.into(), witness.attachment_revision.into(), witness.stage_revision.into(), settled.into()],
    )).await.map_err(store_error)?.ok_or(ModuleGovernanceError::PublishRequestMissingMarketplaceApproval)?;
    if required_json_text(&row, "recorded_by_principal")? != command.actor_principal {
        return Err(ModuleGovernanceError::PublishRequestMissingMarketplaceApproval);
    }
    Ok(())
}

/// The approval row, its audit fact and the final publication CAS commit or
/// roll back together. The reviewed revision advances only once.
async fn record_atomic_marketplace_approval(
    infrastructure: &crate::ControlPlaneInfrastructure,
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    command: &ModulePublishRequestPublicationCommand,
    slug: &str,
    checksum: &str,
    witness: super::receipts::PublicationStageWitness,
) -> Result<String, ModuleGovernanceError> {
    let evidence = marketplace_approval_evidence_command(command, checksum);
    if witness.request_revision != command.expected_revision {
        return Err(ModuleGovernanceError::PublishRequestRevisionConflict {
            expected: command.expected_revision,
            current: witness.request_revision,
        });
    }
    let digest = staged_publication_evidence_digest_sha256(
        &evidence,
        witness.attachment_revision,
        witness.stage_revision,
    );
    let evidence_id = infrastructure.prefixed_id("rpe");
    let mark = |n| backend.placeholder(n);
    let now = backend.now_sql();
    let inserted = tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("INSERT INTO registry_publication_evidence (id, request_id, authority, subject_digest_sha256, evidence_reference, issuer_identity, policy_revision, signature_digest_sha256, evidence_digest_sha256, recorded_by_principal, attachment_revision, stage_revision, recorded_request_revision, created_at) VALUES ({}, {}, 'marketplace_approval', {}, {}, {}, {}, NULL, {}, {}, {}, {}, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6), mark(7), mark(8), mark(9), mark(10), mark(11)),
        vec![evidence_id.clone().into(), command.request_id.clone().into(), checksum.to_string().into(), evidence.evidence_reference.into(), evidence.issuer_identity.into(), evidence.policy_revision.into(), digest.clone().into(), Value::Json(Some(Box::new(command.actor_principal.clone()))), witness.attachment_revision.into(), witness.stage_revision.into(), (command.expected_revision + 1).into()],
    )).await.map_err(store_error)?;
    if inserted.rows_affected() != 1 {
        return Err(ModuleGovernanceError::PublishRequestMissingMarketplaceApproval);
    }
    tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("INSERT INTO registry_governance_events (id, slug, request_id, release_id, event_type, actor_principal, publisher_principal, details, created_at) VALUES ({}, {}, {}, NULL, 'marketplace_approval_recorded', {}, NULL, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5)),
        vec![infrastructure.prefixed_id("rge").into(), slug.to_string().into(), command.request_id.clone().into(), Value::Json(Some(Box::new(command.actor_principal.clone()))), Value::Json(Some(Box::new(serde_json::json!({"evidence_id": evidence_id, "authority": "marketplace_approval", "subject_digest_sha256": checksum, "policy_revision": MARKETPLACE_APPROVAL_POLICY_REVISION, "reviewed_revision": command.expected_revision, "attachment_revision": witness.attachment_revision, "stage_revision": witness.stage_revision, "recorded_request_revision": command.expected_revision + 1}))))],
    )).await.map_err(store_error)?;
    Ok(digest)
}
