//! Durable RBAC vocabulary for permissions declared by admitted artifacts.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use async_trait::async_trait;
use hex::ToHex;
use rustok_api::{
    ArtifactPermissionContinuityReceipt, ArtifactPermissionDiff, ArtifactPermissionRegistration,
    ArtifactPermissionRegistrationPort, ArtifactPermissionScope,
    PermissionContinuityEvaluationRequest, PortError, ReleasePermissionAdmissionRequest,
    ScopedPermissionProjectionRequest, compute_canonical_authorization_fingerprint,
    normalize_locale_tag,
};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, IsolationLevel, Statement,
    TransactionTrait,
};
use uuid::Uuid;

use crate::invalidation_generation::{
    lock_permission_invalidation_generation_for_commit, read_permission_invalidation_generation,
};

const MAX_PERMISSION_KEY_LENGTH: usize = 256;

/// RBAC-owned durable adapter for admitted artifact permission vocabulary.
///
/// It intentionally writes neither `roles` nor `role_permissions`: registration
/// makes a permission available for later policy assignment, never grants it.
/// Language-neutral identity is persisted once and localized copy is stored in
/// the owner translations table.
#[derive(Clone)]
pub struct RbacArtifactPermissionCatalog {
    db: DatabaseConnection,
}

impl RbacArtifactPermissionCatalog {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Revalidate an approved preview against the exact trusted request on the
    /// caller's owner transaction. Call at the SQL-only commit tail, after all
    /// earlier selection, role, grant and receipt fences. The transaction must
    /// roll back on every error and acquire no new earlier-ranked identity
    /// afterwards. This freezes the committed generation, not a grant set;
    /// it does not authorize or perform transfer of installation-scoped grants.
    pub async fn revalidate_permission_continuity_for_commit_on(
        transaction: &DatabaseTransaction,
        request: &PermissionContinuityEvaluationRequest,
        receipt: &ArtifactPermissionContinuityReceipt,
    ) -> Result<(), PortError> {
        validate_continuity_identity(request)?;
        if !receipt.approved || receipt.rbac_epoch != request.expected_rbac_epoch {
            return Err(continuity_receipt_conflict());
        }
        let pred_keys = continuity_keys(&request.predecessor_permissions)?;
        let cand_keys = continuity_keys(&request.candidate_permissions)?;
        // Seal and vocabulary are immutable. Acquire their visibility locks
        // before taking the late generation fence.
        verify_continuity_vocabulary(transaction, request, &pred_keys, &cand_keys).await?;
        let epoch = lock_permission_invalidation_generation_for_commit(transaction)
            .await
            .map_err(storage_error)?;
        let current = build_continuity_receipt(request, &pred_keys, &cand_keys, epoch);
        if !current.approved || &current != receipt {
            return Err(continuity_receipt_conflict());
        }
        Ok(())
    }
}

#[async_trait]
impl ArtifactPermissionRegistrationPort for RbacArtifactPermissionCatalog {
    async fn admit_release_permissions(
        &self,
        request: ReleasePermissionAdmissionRequest,
    ) -> Result<(), PortError> {
        validate_admission_request(&request)?;
        let keys = continuity_keys(&request.permissions)?;
        let backend = self.db.get_database_backend();
        let transaction = match backend {
            DbBackend::Postgres => {
                self.db
                    .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
                    .await
            }
            DbBackend::Sqlite => self.db.begin().await,
            _ => return Err(unsupported_backend(backend)),
        }
        .map_err(storage_error)?;
        lock_release_admission(&transaction, &request.release_digest).await?;
        reserve_release_translation_write_mode(&transaction).await?;

        let existing = load_release_admission(&transaction, &request.release_digest).await?;
        let definitions =
            read_release_keys(&transaction, &request.release_digest, &request.module_slug).await?;
        if let Some((module, admitted_keys)) = &existing {
            if module != &request.module_slug || admitted_keys != &keys || definitions != keys {
                return Err(admission_conflict());
            }
        } else {
            // Legacy rows are not a completeness witness. An authenticated
            // manifest must exactly match all existing nonempty definitions
            // and every existing scoped projection before claiming the seal.
            if !definitions.is_empty() && definitions != keys {
                return Err(admission_conflict());
            }
            verify_legacy_projections(&transaction, &request, &keys).await?;
        }

        // Concurrent admissions of the same release may supply different input orders.
        // Acquire definition and localization unique keys in canonical order.
        let mut permissions: Vec<_> = request.permissions.iter().collect();
        permissions.sort_unstable_by(|left, right| left.key.cmp(&right.key));
        for permission in permissions {
            // A sealed replay never attempts INSERT, even with DO NOTHING.
            if !definitions.contains(&permission.key) {
                let inserted = transaction
                    .execute_raw(Statement::from_sql_and_values(
                        backend,
                        release_definition_insert_sql(backend)?,
                        vec![
                            rustok_core::generate_id().into(),
                            request.release_digest.clone().into(),
                            request.module_slug.clone().into(),
                            permission.key.clone().into(),
                        ],
                    ))
                    .await
                    .map_err(storage_error)?;
                if inserted.rows_affected() != 1 {
                    return Err(admission_conflict());
                }
            }

            let definition = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend,
                    release_definition_select_sql(backend)?,
                    vec![
                        request.release_digest.clone().into(),
                        permission.key.clone().into(),
                    ],
                ))
                .await
                .map_err(storage_error)?
                .ok_or_else(|| {
                    PortError::invariant_violation(
                        "rbac.artifact_release_permission_definition_missing",
                        "release permission definition disappeared during admission",
                    )
                })?;

            let persisted_id: Uuid = definition.try_get("", "id").map_err(storage_error)?;
            let persisted_module_slug: String = definition
                .try_get("", "module_slug")
                .map_err(storage_error)?;

            if persisted_module_slug != request.module_slug {
                return Err(PortError::conflict(
                    "rbac.artifact_permission_identity_conflict",
                    "release permission definition is already bound to different module slug",
                ));
            }

            let mut localizations: Vec<_> = permission.localizations.iter().collect();
            localizations.sort_by_cached_key(|item| normalize_locale_tag(&item.locale));
            for localization in localizations {
                let normalized_locale =
                    normalize_locale_tag(&localization.locale).ok_or_else(|| {
                        PortError::invariant_violation(
                            "rbac.artifact_permission_locale_not_normalized",
                            "validated artifact permission locale could not be normalized",
                        )
                    })?;
                let written = transaction
                    .execute_raw(Statement::from_sql_and_values(
                        backend,
                        release_translation_upsert_sql(backend)?,
                        vec![
                            rustok_core::generate_id().into(),
                            persisted_id.into(),
                            normalized_locale.clone().into(),
                            localization.label.clone().into(),
                            localization.description.clone().into(),
                        ],
                    ))
                    .await
                    .map_err(storage_error)?;
                if written.rows_affected() != 1 {
                    return Err(admission_conflict());
                }
                verify_translation_copy(
                    &transaction,
                    TranslationKind::Release,
                    persisted_id,
                    &normalized_locale,
                    &localization.label,
                    &localization.description,
                )
                .await?;
            }
        }

        if existing.is_none() {
            // Seal only after every definition and translation was persisted.
            let sql = match backend {
                DbBackend::Postgres => {
                    "INSERT INTO rbac_artifact_release_permission_admissions (release_digest, module_slug, permission_keys) VALUES ($1, $2, $3)"
                }
                DbBackend::Sqlite => {
                    "INSERT INTO rbac_artifact_release_permission_admissions (release_digest, module_slug, permission_keys) VALUES (?1, ?2, ?3)"
                }
                _ => return Err(unsupported_backend(backend)),
            };
            let encoded = serde_json::to_string(&keys).map_err(storage_error)?;
            let inserted = transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend,
                    sql,
                    vec![
                        request.release_digest.clone().into(),
                        request.module_slug.clone().into(),
                        encoded.into(),
                    ],
                ))
                .await
                .map_err(storage_error)?;
            if inserted.rows_affected() != 1 {
                return Err(admission_conflict());
            }
        }
        let (module, persisted) =
            require_sealed_release(&transaction, &request.release_digest).await?;
        if module != request.module_slug || persisted != keys {
            return Err(admission_conflict());
        }

        transaction.commit().await.map_err(storage_error)
    }

    async fn project_scoped_permissions(
        &self,
        request: ScopedPermissionProjectionRequest,
    ) -> Result<(), PortError> {
        validate_projection_request(&request)?;
        let scope_key = scope_key(&request.scope);
        let backend = self.db.get_database_backend();
        let transaction = match backend {
            DbBackend::Postgres => {
                self.db
                    .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
                    .await
            }
            DbBackend::Sqlite => self.db.begin().await,
            _ => return Err(unsupported_backend(backend)),
        }
        .map_err(storage_error)?;

        reserve_scoped_projection(&transaction, &request.release_digest).await?;
        let (module, keys) = require_sealed_release(&transaction, &request.release_digest).await?;
        if module != request.module_slug {
            return Err(admission_conflict());
        }

        // Do not create a scoped identity until its exact complete release
        // vocabulary has been admitted under the common release gate.
        ensure_installation_identity(
            &transaction,
            backend,
            &scope_key,
            request.installation_id,
            &request.module_slug,
            &request.release_digest,
        )
        .await?;

        // Query admitted release definitions
        let release_definitions = transaction
            .query_all_raw(Statement::from_sql_and_values(
                backend,
                release_definitions_by_release_sql(backend)?,
                vec![
                    request.release_digest.clone().into(),
                    request.module_slug.clone().into(),
                ],
            ))
            .await
            .map_err(storage_error)?;

        let projected_keys = release_definitions
            .iter()
            .map(|row| {
                row.try_get::<String>("", "permission_key")
                    .map_err(storage_error)
            })
            .collect::<Result<BTreeSet<_>, _>>()?;
        if projected_keys != keys {
            return Err(admission_conflict());
        }
        for row in release_definitions {
            let release_permission_id: Uuid = row.try_get("", "id").map_err(storage_error)?;
            let permission_key: String =
                row.try_get("", "permission_key").map_err(storage_error)?;

            let scoped_permission_id = rustok_core::generate_id();
            transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend,
                    definition_insert_sql(backend)?,
                    vec![
                        scoped_permission_id.into(),
                        scope_key.clone().into(),
                        request.installation_id.into(),
                        request.module_slug.clone().into(),
                        request.release_digest.clone().into(),
                        permission_key.clone().into(),
                    ],
                ))
                .await
                .map_err(storage_error)?;

            let definition = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend,
                    definition_select_sql(backend)?,
                    vec![
                        scope_key.clone().into(),
                        request.installation_id.into(),
                        permission_key.clone().into(),
                    ],
                ))
                .await
                .map_err(storage_error)?
                .ok_or_else(|| {
                    PortError::invariant_violation(
                        "rbac.artifact_permission_definition_missing",
                        "scoped artifact permission definition disappeared during projection",
                    )
                })?;

            let persisted_scoped_id: Uuid = definition.try_get("", "id").map_err(storage_error)?;
            let persisted_module: String = definition
                .try_get("", "module_slug")
                .map_err(storage_error)?;
            let persisted_release: String = definition
                .try_get("", "release_digest")
                .map_err(storage_error)?;
            if persisted_module != request.module_slug
                || persisted_release != request.release_digest
            {
                return Err(admission_conflict());
            }

            // Copy translations from release definition
            let translations = transaction
                .query_all_raw(Statement::from_sql_and_values(
                    backend,
                    release_translations_by_definition_sql(backend)?,
                    vec![release_permission_id.into()],
                ))
                .await
                .map_err(storage_error)?;

            for trans_row in translations {
                let locale: String = trans_row.try_get("", "locale").map_err(storage_error)?;
                let label: String = trans_row.try_get("", "label").map_err(storage_error)?;
                let description: String = trans_row
                    .try_get("", "description")
                    .map_err(storage_error)?;

                let written = transaction
                    .execute_raw(Statement::from_sql_and_values(
                        backend,
                        translation_upsert_sql(backend)?,
                        vec![
                            rustok_core::generate_id().into(),
                            persisted_scoped_id.into(),
                            locale.clone().into(),
                            label.clone().into(),
                            description.clone().into(),
                        ],
                    ))
                    .await
                    .map_err(storage_error)?;
                if written.rows_affected() != 1 {
                    return Err(admission_conflict());
                }
                verify_translation_copy(
                    &transaction,
                    TranslationKind::Scoped,
                    persisted_scoped_id,
                    &locale,
                    &label,
                    &description,
                )
                .await?;
            }
        }

        verify_scoped_projection(&transaction, &request, &scope_key, &keys).await?;
        transaction.commit().await.map_err(storage_error)
    }

    async fn evaluate_permission_continuity(
        &self,
        request: PermissionContinuityEvaluationRequest,
    ) -> Result<ArtifactPermissionContinuityReceipt, PortError> {
        validate_continuity_identity(&request)?;
        let pred_keys = continuity_keys(&request.predecessor_permissions)?;
        let cand_keys = continuity_keys(&request.candidate_permissions)?;

        // Observe vocabulary and watermark in one database snapshot. This is
        // preview evidence, not the conflict fence required by grant carry.
        let backend = self.db.get_database_backend();
        let transaction = match backend {
            DbBackend::Postgres => {
                self.db
                    .begin_with_config(Some(IsolationLevel::RepeatableRead), None)
                    .await
            }
            DbBackend::Sqlite => self.db.begin().await,
            _ => {
                return Err(PortError::validation(
                    "rbac.artifact_permission_backend_unsupported",
                    format!("artifact permission catalog does not support {backend:?}"),
                ));
            }
        }
        .map_err(storage_error)?;
        // Match the commit tail's relation-lock order: vocabulary before
        // the global watermark. Preview still uses one repeatable snapshot,
        // never a write fence or an authorization grant.
        ensure_release_visibility(&transaction).await?;
        reserve_preview_generation_visibility(&transaction).await?;
        let current_epoch = read_permission_invalidation_generation(&transaction)
            .await
            .map_err(storage_error)?;
        verify_continuity_vocabulary(&transaction, &request, &pred_keys, &cand_keys).await?;
        transaction.commit().await.map_err(storage_error)?;

        Ok(build_continuity_receipt(
            &request,
            &pred_keys,
            &cand_keys,
            current_epoch,
        ))
    }
}

fn continuity_receipt_conflict() -> PortError {
    PortError::conflict(
        "rbac.artifact_permission_continuity_receipt_conflict",
        "approved continuity receipt does not match the current exact release vocabulary and RBAC epoch",
    )
}

fn build_continuity_receipt(
    request: &PermissionContinuityEvaluationRequest,
    pred_keys: &BTreeSet<String>,
    cand_keys: &BTreeSet<String>,
    current_epoch: u64,
) -> ArtifactPermissionContinuityReceipt {
    let candidate_fingerprint =
        compute_canonical_authorization_fingerprint(&request.candidate_permissions);
    let predecessor_fingerprint =
        compute_canonical_authorization_fingerprint(&request.predecessor_permissions);

    let unchanged_keys: Vec<String> = pred_keys.intersection(cand_keys).cloned().collect();
    let added_keys: Vec<String> = cand_keys.difference(pred_keys).cloned().collect();
    let removed_dormant_keys: Vec<String> = pred_keys.difference(cand_keys).cloned().collect();
    let modified_keys = Vec::new();

    let diff = ArtifactPermissionDiff {
        unchanged_keys,
        modified_keys,
        added_keys: added_keys.clone(),
        removed_dormant_keys: removed_dormant_keys.clone(),
    };

    // Both releases now have explicit completeness witnesses, including
    // zero-key releases. An equal empty set carries no grants.
    let approved = (candidate_fingerprint == predecessor_fingerprint)
        && added_keys.is_empty()
        && removed_dormant_keys.is_empty()
        && (current_epoch == request.expected_rbac_epoch);

    let receipt_digest = compute_receipt_digest(
        &request.scope,
        &request.predecessor_release_digest,
        &request.candidate_release_digest,
        &candidate_fingerprint,
        current_epoch,
        approved,
        &diff,
    );

    ArtifactPermissionContinuityReceipt {
        scope: request.scope.clone(),
        predecessor_release_digest: request.predecessor_release_digest.clone(),
        candidate_release_digest: request.candidate_release_digest.clone(),
        authorization_fingerprint: candidate_fingerprint,
        rbac_epoch: current_epoch,
        diff,
        approved,
        receipt_digest,
    }
}

fn validate_continuity_identity(
    request: &PermissionContinuityEvaluationRequest,
) -> Result<(), PortError> {
    let invalid_digest = |digest: &str| {
        digest.is_empty() || digest.trim() != digest || digest.chars().any(char::is_control)
    };
    if matches!(&request.scope, ArtifactPermissionScope::Tenant { tenant_id } if tenant_id.is_nil())
        || invalid_digest(&request.predecessor_release_digest)
        || invalid_digest(&request.candidate_release_digest)
    {
        return Err(PortError::validation(
            "rbac.artifact_permission_continuity_invalid",
            "continuity requires an explicit valid scope and release identities",
        ));
    }
    Ok(())
}

fn continuity_keys(
    permissions: &[ArtifactPermissionRegistration],
) -> Result<BTreeSet<String>, PortError> {
    let mut keys = BTreeSet::new();
    for permission in permissions {
        let key = &permission.key;
        if key.is_empty()
            || key.len() > MAX_PERMISSION_KEY_LENGTH
            || key.trim() != key
            || key.chars().any(char::is_control)
            || !keys.insert(key.clone())
        {
            return Err(PortError::validation(
                "rbac.artifact_permission_continuity_invalid",
                "continuity permission keys must be nonempty, bounded and unique",
            ));
        }
    }
    Ok(keys)
}

fn unsupported_backend(backend: DbBackend) -> PortError {
    PortError::validation(
        "rbac.artifact_permission_backend_unsupported",
        format!("artifact permission catalog does not support {backend:?}"),
    )
}

fn admission_conflict() -> PortError {
    PortError::conflict(
        "rbac.artifact_permission_identity_conflict",
        "release admission does not match its immutable module or permission vocabulary",
    )
}

fn continuity_conflict() -> PortError {
    PortError::conflict(
        "rbac.artifact_permission_continuity_vocabulary_mismatch",
        "continuity requires exact sealed definitions of one admitted module",
    )
}

async fn lock_release_admission(
    transaction: &DatabaseTransaction,
    release_digest: &str,
) -> Result<(), PortError> {
    match transaction.get_database_backend() {
        DbBackend::Postgres => {
            let row = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT rbac_try_release_permission_admission($1) AS locked",
                    vec![release_digest.into()],
                ))
                .await
                .map_err(storage_error)?
                .ok_or_else(admission_conflict)?;
            if !row.try_get::<bool>("", "locked").map_err(storage_error)? {
                return Err(admission_conflict());
            }
        }
        DbBackend::Sqlite => {
            // Obtain the writer reservation before reading legacy state.
            transaction.execute_unprepared(
                "UPDATE rbac_artifact_release_permission_admissions SET module_slug = module_slug WHERE 0"
            ).await.map_err(storage_error)?;
        }
        backend => return Err(unsupported_backend(backend)),
    }
    Ok(())
}

/// The same release gate orders canonical localization writes and scoped
/// projections. Reserve eventual relation modes before any scoped identity
/// or definition is written; a late DDL lock must not introduce a wait.
async fn reserve_scoped_projection(
    transaction: &DatabaseTransaction,
    release_digest: &str,
) -> Result<(), PortError> {
    lock_release_admission(transaction, release_digest).await?;
    if transaction.get_database_backend() == DbBackend::Postgres {
        transaction.execute_unprepared(
            "LOCK TABLE rbac_artifact_release_permission_translations IN ACCESS SHARE MODE NOWAIT"
        ).await.map_err(storage_error)?;
        transaction.execute_unprepared(
            "LOCK TABLE rbac_artifact_permission_installations, rbac_artifact_permission_definitions, rbac_artifact_permission_translations IN ROW EXCLUSIVE MODE NOWAIT"
        ).await.map_err(storage_error)?;
        let row = transaction.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT row_security_active('rbac_artifact_release_permission_translations'::regclass) OR row_security_active('rbac_artifact_permission_installations'::regclass) OR row_security_active('rbac_artifact_permission_definitions'::regclass) OR row_security_active('rbac_artifact_permission_translations'::regclass) AS restricted",
        )).await.map_err(storage_error)?.ok_or_else(admission_conflict)?;
        if row
            .try_get::<bool>("", "restricted")
            .map_err(storage_error)?
        {
            return Err(PortError::unavailable(
                "rbac.artifact_permission_catalog",
                "scoped artifact permission projection visibility is incomplete",
            ));
        }
    }
    Ok(())
}

async fn reserve_release_translation_write_mode(
    transaction: &DatabaseTransaction,
) -> Result<(), PortError> {
    if transaction.get_database_backend() == DbBackend::Postgres {
        transaction.execute_unprepared(
            "LOCK TABLE rbac_artifact_release_permission_translations IN ROW EXCLUSIVE MODE NOWAIT"
        ).await.map_err(storage_error)?;
        let row = transaction.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT row_security_active('rbac_artifact_release_permission_translations'::regclass) AS restricted",
        )).await.map_err(storage_error)?.ok_or_else(admission_conflict)?;
        if row
            .try_get::<bool>("", "restricted")
            .map_err(storage_error)?
        {
            return Err(PortError::unavailable(
                "rbac.artifact_permission_catalog",
                "release permission translation visibility is incomplete",
            ));
        }
    }
    Ok(())
}

async fn ensure_release_visibility(transaction: &DatabaseTransaction) -> Result<(), PortError> {
    if transaction.get_database_backend() == DbBackend::Postgres {
        transaction.execute_unprepared(
            "LOCK TABLE rbac_artifact_release_permission_definitions, rbac_artifact_release_permission_admissions IN ACCESS SHARE MODE NOWAIT"
        ).await.map_err(storage_error)?;
        let row = transaction.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT row_security_active('rbac_artifact_release_permission_admissions'::regclass) OR row_security_active('rbac_artifact_release_permission_definitions'::regclass) AS restricted",
        )).await.map_err(storage_error)?.ok_or_else(admission_conflict)?;
        if row
            .try_get::<bool>("", "restricted")
            .map_err(storage_error)?
        {
            return Err(PortError::unavailable(
                "rbac.artifact_permission_catalog",
                "release permission admission visibility is incomplete",
            ));
        }
    }
    Ok(())
}

async fn reserve_preview_generation_visibility(
    transaction: &DatabaseTransaction,
) -> Result<(), PortError> {
    if transaction.get_database_backend() == DbBackend::Postgres {
        transaction
            .execute_unprepared("LOCK TABLE rbac_invalidation_state IN ACCESS SHARE MODE NOWAIT")
            .await
            .map_err(storage_error)?;
        let row = transaction
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT NOT row_security_active('rbac_invalidation_state'::regclass) AS complete",
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(admission_conflict)?;
        if !row.try_get::<bool>("", "complete").map_err(storage_error)? {
            return Err(PortError::unavailable(
                "rbac.artifact_permission_catalog",
                "continuity preview requires complete RBAC generation visibility",
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum TranslationKind {
    Release,
    Scoped,
}

// The upsert owns the affected translation row until commit. Check the
// actual copy, not just its row count (AFTER triggers may rewrite storage).
async fn verify_translation_copy(
    transaction: &DatabaseTransaction,
    kind: TranslationKind,
    definition_id: Uuid,
    locale: &str,
    label: &str,
    description: &str,
) -> Result<(), PortError> {
    let backend = transaction.get_database_backend();
    let sql = match (backend, kind) {
        (DbBackend::Postgres, TranslationKind::Release) => {
            "SELECT label, description FROM rbac_artifact_release_permission_translations WHERE release_permission_id = $1 AND locale = $2"
        }
        (DbBackend::Sqlite, TranslationKind::Release) => {
            "SELECT label, description FROM rbac_artifact_release_permission_translations WHERE release_permission_id = ?1 AND locale = ?2"
        }
        (DbBackend::Postgres, TranslationKind::Scoped) => {
            "SELECT label, description FROM rbac_artifact_permission_translations WHERE artifact_permission_id = $1 AND locale = $2"
        }
        (DbBackend::Sqlite, TranslationKind::Scoped) => {
            "SELECT label, description FROM rbac_artifact_permission_translations WHERE artifact_permission_id = ?1 AND locale = ?2"
        }
        _ => return Err(unsupported_backend(backend)),
    };
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![definition_id.into(), locale.into()],
        ))
        .await
        .map_err(storage_error)?
        .ok_or_else(admission_conflict)?;
    if row.try_get::<String>("", "label").map_err(storage_error)? != label
        || row
            .try_get::<String>("", "description")
            .map_err(storage_error)?
            != description
    {
        return Err(PortError::conflict(
            "rbac.artifact_permission_translation_mismatch",
            "artifact permission translation did not persist the requested copy",
        ));
    }
    Ok(())
}

async fn load_release_admission(
    transaction: &DatabaseTransaction,
    release_digest: &str,
) -> Result<Option<(String, BTreeSet<String>)>, PortError> {
    ensure_release_visibility(transaction).await?;
    let backend = transaction.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => {
            "SELECT module_slug, permission_keys FROM rbac_artifact_release_permission_admissions WHERE release_digest = $1"
        }
        DbBackend::Sqlite => {
            "SELECT module_slug, permission_keys FROM rbac_artifact_release_permission_admissions WHERE release_digest = ?1"
        }
        _ => return Err(unsupported_backend(backend)),
    };
    let Some(row) = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![release_digest.into()],
        ))
        .await
        .map_err(storage_error)?
    else {
        return Ok(None);
    };
    let module: String = row.try_get("", "module_slug").map_err(storage_error)?;
    let encoded: String = row.try_get("", "permission_keys").map_err(storage_error)?;
    let entries: Vec<String> = serde_json::from_str(&encoded).map_err(storage_error)?;
    let keys: BTreeSet<_> = entries.iter().cloned().collect();
    if keys.len() != entries.len()
        || !valid_identity(&module)
        || keys.iter().any(|key| !valid_module_key(&module, key))
    {
        return Err(admission_conflict());
    }
    Ok(Some((module, keys)))
}

async fn read_release_keys(
    transaction: &DatabaseTransaction,
    release_digest: &str,
    module_slug: &str,
) -> Result<BTreeSet<String>, PortError> {
    let backend = transaction.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => {
            "SELECT module_slug, permission_key FROM rbac_artifact_release_permission_definitions WHERE release_digest = $1"
        }
        DbBackend::Sqlite => {
            "SELECT module_slug, permission_key FROM rbac_artifact_release_permission_definitions WHERE release_digest = ?1"
        }
        _ => return Err(unsupported_backend(backend)),
    };
    let mut keys = BTreeSet::new();
    for row in transaction
        .query_all_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![release_digest.into()],
        ))
        .await
        .map_err(storage_error)?
    {
        let module: String = row.try_get("", "module_slug").map_err(storage_error)?;
        let key: String = row.try_get("", "permission_key").map_err(storage_error)?;
        if module != module_slug || !valid_module_key(module_slug, &key) || !keys.insert(key) {
            return Err(admission_conflict());
        }
    }
    Ok(keys)
}

async fn require_sealed_release(
    transaction: &DatabaseTransaction,
    release_digest: &str,
) -> Result<(String, BTreeSet<String>), PortError> {
    let Some((module, keys)) = load_release_admission(transaction, release_digest).await? else {
        return Err(PortError::conflict(
            "rbac.artifact_permission_release_unsealed",
            "release permission vocabulary has no complete admission witness",
        ));
    };
    if read_release_keys(transaction, release_digest, &module).await? != keys {
        return Err(admission_conflict());
    }
    Ok((module, keys))
}

async fn verify_legacy_projections(
    transaction: &DatabaseTransaction,
    request: &ReleasePermissionAdmissionRequest,
    expected: &BTreeSet<String>,
) -> Result<(), PortError> {
    let backend = transaction.get_database_backend();
    if backend == DbBackend::Postgres {
        transaction.execute_unprepared(
            "LOCK TABLE rbac_artifact_permission_installations, rbac_artifact_permission_definitions IN ACCESS SHARE MODE NOWAIT"
        ).await.map_err(storage_error)?;
        let row = transaction.query_one_raw(Statement::from_string(
            backend,
            "SELECT row_security_active('rbac_artifact_permission_installations'::regclass) OR row_security_active('rbac_artifact_permission_definitions'::regclass) AS restricted",
        )).await.map_err(storage_error)?.ok_or_else(admission_conflict)?;
        if row
            .try_get::<bool>("", "restricted")
            .map_err(storage_error)?
        {
            return Err(admission_conflict());
        }
    }
    let sql = match backend {
        DbBackend::Postgres => {
            "SELECT i.installation_id, i.module_slug, d.permission_key FROM rbac_artifact_permission_installations i LEFT JOIN rbac_artifact_permission_definitions d ON d.installation_id = i.installation_id WHERE i.release_digest = $1"
        }
        DbBackend::Sqlite => {
            "SELECT i.installation_id, i.module_slug, d.permission_key FROM rbac_artifact_permission_installations i LEFT JOIN rbac_artifact_permission_definitions d ON d.installation_id = i.installation_id WHERE i.release_digest = ?1"
        }
        _ => return Err(unsupported_backend(backend)),
    };
    let mut projections: BTreeMap<Uuid, BTreeSet<String>> = BTreeMap::new();
    for row in transaction
        .query_all_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![request.release_digest.clone().into()],
        ))
        .await
        .map_err(storage_error)?
    {
        let installation: Uuid = row.try_get("", "installation_id").map_err(storage_error)?;
        let module: String = row.try_get("", "module_slug").map_err(storage_error)?;
        if module != request.module_slug {
            return Err(admission_conflict());
        }
        let keys = projections.entry(installation).or_default();
        if let Some(key) = row
            .try_get::<Option<String>>("", "permission_key")
            .map_err(storage_error)?
        {
            if !keys.insert(key) {
                return Err(admission_conflict());
            }
        }
    }
    if projections.values().any(|keys| keys != expected) {
        return Err(admission_conflict());
    }
    Ok(())
}

async fn verify_scoped_projection(
    transaction: &DatabaseTransaction,
    request: &ScopedPermissionProjectionRequest,
    scope: &str,
    expected: &BTreeSet<String>,
) -> Result<(), PortError> {
    let backend = transaction.get_database_backend();
    if backend == DbBackend::Postgres {
        let row = transaction.query_one_raw(Statement::from_string(
            backend,
            "SELECT row_security_active('rbac_artifact_permission_definitions'::regclass) AS restricted",
        )).await.map_err(storage_error)?.ok_or_else(admission_conflict)?;
        if row
            .try_get::<bool>("", "restricted")
            .map_err(storage_error)?
        {
            return Err(admission_conflict());
        }
    }
    let sql = match backend {
        DbBackend::Postgres => {
            "SELECT scope_key, module_slug, release_digest, permission_key FROM rbac_artifact_permission_definitions WHERE installation_id = $1"
        }
        DbBackend::Sqlite => {
            "SELECT scope_key, module_slug, release_digest, permission_key FROM rbac_artifact_permission_definitions WHERE installation_id = ?1"
        }
        _ => return Err(unsupported_backend(backend)),
    };
    let mut keys = BTreeSet::new();
    for row in transaction
        .query_all_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![request.installation_id.into()],
        ))
        .await
        .map_err(storage_error)?
    {
        let stored_scope: String = row.try_get("", "scope_key").map_err(storage_error)?;
        let module: String = row.try_get("", "module_slug").map_err(storage_error)?;
        let release: String = row.try_get("", "release_digest").map_err(storage_error)?;
        let key: String = row.try_get("", "permission_key").map_err(storage_error)?;
        if stored_scope != scope
            || module != request.module_slug
            || release != request.release_digest
            || !keys.insert(key)
        {
            return Err(admission_conflict());
        }
    }
    if &keys != expected {
        return Err(admission_conflict());
    }
    Ok(())
}

async fn verify_continuity_vocabulary(
    transaction: &DatabaseTransaction,
    request: &PermissionContinuityEvaluationRequest,
    predecessor: &BTreeSet<String>,
    candidate: &BTreeSet<String>,
) -> Result<(), PortError> {
    // Preserve storage failures; only missing or contradictory evidence
    // produces a continuity conflict.
    let Some((pred_module, pred_keys)) =
        load_release_admission(transaction, &request.predecessor_release_digest).await?
    else {
        return Err(continuity_conflict());
    };
    let Some((cand_module, cand_keys)) =
        load_release_admission(transaction, &request.candidate_release_digest).await?
    else {
        return Err(continuity_conflict());
    };
    if pred_module != cand_module
        || &pred_keys != predecessor
        || &cand_keys != candidate
        || read_release_keys(
            transaction,
            &request.predecessor_release_digest,
            &pred_module,
        )
        .await?
            != pred_keys
        || read_release_keys(transaction, &request.candidate_release_digest, &cand_module).await?
            != cand_keys
    {
        return Err(continuity_conflict());
    }
    Ok(())
}

fn compute_receipt_digest(
    scope: &ArtifactPermissionScope,
    predecessor_release_digest: &str,
    candidate_release_digest: &str,
    authorization_fingerprint: &str,
    rbac_epoch: u64,
    approved: bool,
    diff: &ArtifactPermissionDiff,
) -> String {
    fn append_field(encoded: &mut Vec<u8>, field: &[u8]) {
        encoded.extend_from_slice(&(field.len() as u64).to_be_bytes());
        encoded.extend_from_slice(field);
    }

    // Domain separation, field lengths and list counts prevent concatenation
    // aliases across release identities, individual keys and diff buckets.
    let mut encoded = b"rustok.artifact-permission-continuity.v2".to_vec();
    let scope_str = scope_key(scope);
    for field in [
        scope_str.as_bytes(),
        predecessor_release_digest.as_bytes(),
        candidate_release_digest.as_bytes(),
        authorization_fingerprint.as_bytes(),
    ] {
        append_field(&mut encoded, field);
    }
    encoded.extend_from_slice(&rbac_epoch.to_be_bytes());
    encoded.push(u8::from(approved));
    for keys in [
        &diff.unchanged_keys,
        &diff.modified_keys,
        &diff.added_keys,
        &diff.removed_dormant_keys,
    ] {
        encoded.extend_from_slice(&(keys.len() as u64).to_be_bytes());
        for key in keys {
            append_field(&mut encoded, key.as_bytes());
        }
    }
    let digest = rustok_api::digest::sha256_digest(&[&encoded]);
    format!("sha256:{}", digest.encode_hex::<String>())
}

async fn ensure_installation_identity(
    transaction: &DatabaseTransaction,
    backend: DbBackend,
    scope_key: &str,
    installation_id: Uuid,
    module_slug: &str,
    release_digest: &str,
) -> Result<(), PortError> {
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend,
            installation_insert_sql(backend)?,
            vec![
                installation_id.into(),
                scope_key.into(),
                module_slug.into(),
                release_digest.into(),
            ],
        ))
        .await
        .map_err(storage_error)?;

    let installation = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            installation_select_sql(backend)?,
            vec![installation_id.into()],
        ))
        .await
        .map_err(storage_error)?
        .ok_or_else(|| {
            PortError::invariant_violation(
                "rbac.artifact_permission_installation_missing",
                "artifact permission installation identity disappeared during registration",
            )
        })?;

    let persisted_scope_key: String = installation
        .try_get("", "scope_key")
        .map_err(storage_error)?;
    let persisted_module_slug: String = installation
        .try_get("", "module_slug")
        .map_err(storage_error)?;
    let persisted_release_digest: String = installation
        .try_get("", "release_digest")
        .map_err(storage_error)?;

    if persisted_scope_key != scope_key
        || persisted_module_slug != module_slug
        || persisted_release_digest != release_digest
    {
        return Err(PortError::conflict(
            "rbac.artifact_permission_identity_conflict",
            "artifact installation identity is already bound to different admitted scope or metadata",
        ));
    }
    Ok(())
}

fn storage_error(error: impl std::fmt::Display) -> PortError {
    PortError::unavailable("rbac.artifact_permission_catalog", error.to_string())
}

fn valid_identity(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

fn valid_module_key(module_slug: &str, key: &str) -> bool {
    let prefix = format!("{module_slug}.");
    key.len() > prefix.len()
        && key.starts_with(&prefix)
        && key.len() <= MAX_PERMISSION_KEY_LENGTH
        && valid_identity(key)
}

fn validate_admission_request(
    request: &ReleasePermissionAdmissionRequest,
) -> Result<(), PortError> {
    if !valid_identity(&request.module_slug) || !valid_identity(&request.release_digest) {
        return Err(PortError::validation(
            "rbac.artifact_permission_registration_invalid",
            "release permission admission requires module slug and release digest",
        ));
    }
    validate_permissions(&request.module_slug, &request.permissions)
}

fn validate_projection_request(
    request: &ScopedPermissionProjectionRequest,
) -> Result<(), PortError> {
    if request.installation_id.is_nil()
        || matches!(
            &request.scope,
            ArtifactPermissionScope::Tenant { tenant_id } if tenant_id.is_nil()
        )
        || !valid_identity(&request.module_slug)
        || !valid_identity(&request.release_digest)
    {
        return Err(PortError::validation(
            "rbac.artifact_permission_registration_invalid",
            "scoped permission projection requires valid installation identity, scope, slug, and release digest",
        ));
    }
    Ok(())
}

fn validate_permissions(
    module_slug: &str,
    permissions: &[ArtifactPermissionRegistration],
) -> Result<(), PortError> {
    let mut permission_keys = HashSet::new();
    for permission in permissions {
        if !valid_module_key(module_slug, &permission.key)
            || !permission_keys.insert(permission.key.as_str())
            || permission.localizations.is_empty()
        {
            return Err(PortError::validation(
                "rbac.artifact_permission_registration_invalid",
                "artifact permissions must remain module-owned, bounded, unique and localized",
            ));
        }
        let mut normalized_locales = HashSet::new();
        for localization in &permission.localizations {
            let Some(normalized_locale) = normalize_locale_tag(&localization.locale) else {
                return Err(PortError::validation(
                    "rbac.artifact_permission_registration_invalid",
                    "artifact permission localizations must use valid canonical locale tags",
                ));
            };
            if localization.label.trim().is_empty()
                || localization.description.trim().is_empty()
                || !normalized_locales.insert(normalized_locale)
            {
                return Err(PortError::validation(
                    "rbac.artifact_permission_registration_invalid",
                    "artifact permission localizations must be non-empty and unique after locale normalization",
                ));
            }
        }
    }
    Ok(())
}

fn scope_key(scope: &ArtifactPermissionScope) -> String {
    match scope {
        ArtifactPermissionScope::Platform => "platform".to_string(),
        ArtifactPermissionScope::Tenant { tenant_id } => format!("tenant:{tenant_id}"),
    }
}

fn release_definition_insert_sql(backend: DbBackend) -> Result<&'static str, PortError> {
    match backend {
        DbBackend::Sqlite => Ok(
            "INSERT INTO rbac_artifact_release_permission_definitions (id, release_digest, module_slug, permission_key) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (release_digest, permission_key) DO NOTHING",
        ),
        DbBackend::Postgres => Ok(
            "INSERT INTO rbac_artifact_release_permission_definitions (id, release_digest, module_slug, permission_key) VALUES ($1, $2, $3, $4) ON CONFLICT (release_digest, permission_key) DO NOTHING",
        ),
        backend => Err(PortError::validation(
            "rbac.artifact_permission_backend_unsupported",
            format!("artifact permission catalog does not support {backend:?}"),
        )),
    }
}

fn release_definition_select_sql(backend: DbBackend) -> Result<&'static str, PortError> {
    match backend {
        DbBackend::Sqlite => Ok(
            "SELECT id, module_slug FROM rbac_artifact_release_permission_definitions WHERE release_digest = ?1 AND permission_key = ?2 LIMIT 1",
        ),
        DbBackend::Postgres => Ok(
            "SELECT id, module_slug FROM rbac_artifact_release_permission_definitions WHERE release_digest = $1 AND permission_key = $2 LIMIT 1",
        ),
        backend => Err(PortError::validation(
            "rbac.artifact_permission_backend_unsupported",
            format!("artifact permission catalog does not support {backend:?}"),
        )),
    }
}

fn release_translation_upsert_sql(backend: DbBackend) -> Result<&'static str, PortError> {
    match backend {
        DbBackend::Sqlite => Ok(
            "INSERT INTO rbac_artifact_release_permission_translations (id, release_permission_id, locale, label, description) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (release_permission_id, locale) DO UPDATE SET label = excluded.label, description = excluded.description",
        ),
        DbBackend::Postgres => Ok(
            "INSERT INTO rbac_artifact_release_permission_translations (id, release_permission_id, locale, label, description) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (release_permission_id, locale) DO UPDATE SET label = EXCLUDED.label, description = EXCLUDED.description",
        ),
        backend => Err(PortError::validation(
            "rbac.artifact_permission_backend_unsupported",
            format!("artifact permission catalog does not support {backend:?}"),
        )),
    }
}

fn release_definitions_by_release_sql(backend: DbBackend) -> Result<&'static str, PortError> {
    match backend {
        DbBackend::Sqlite => Ok(
            "SELECT id, permission_key FROM rbac_artifact_release_permission_definitions WHERE release_digest = ?1 AND module_slug = ?2 ORDER BY permission_key",
        ),
        DbBackend::Postgres => Ok(
            "SELECT id, permission_key FROM rbac_artifact_release_permission_definitions WHERE release_digest = $1 AND module_slug = $2 ORDER BY permission_key",
        ),
        backend => Err(PortError::validation(
            "rbac.artifact_permission_backend_unsupported",
            format!("artifact permission catalog does not support {backend:?}"),
        )),
    }
}

fn release_translations_by_definition_sql(backend: DbBackend) -> Result<&'static str, PortError> {
    match backend {
        DbBackend::Sqlite => Ok(
            "SELECT locale, label, description FROM rbac_artifact_release_permission_translations WHERE release_permission_id = ?1 ORDER BY locale",
        ),
        DbBackend::Postgres => Ok(
            "SELECT locale, label, description FROM rbac_artifact_release_permission_translations WHERE release_permission_id = $1 ORDER BY locale",
        ),
        backend => Err(PortError::validation(
            "rbac.artifact_permission_backend_unsupported",
            format!("artifact permission catalog does not support {backend:?}"),
        )),
    }
}

fn installation_insert_sql(backend: DbBackend) -> Result<&'static str, PortError> {
    match backend {
        DbBackend::Sqlite => Ok(
            "INSERT INTO rbac_artifact_permission_installations (installation_id, scope_key, module_slug, release_digest) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (installation_id) DO NOTHING",
        ),
        DbBackend::Postgres => Ok(
            "INSERT INTO rbac_artifact_permission_installations (installation_id, scope_key, module_slug, release_digest) VALUES ($1, $2, $3, $4) ON CONFLICT (installation_id) DO NOTHING",
        ),
        backend => Err(PortError::validation(
            "rbac.artifact_permission_backend_unsupported",
            format!("artifact permission catalog does not support {backend:?}"),
        )),
    }
}

fn installation_select_sql(backend: DbBackend) -> Result<&'static str, PortError> {
    match backend {
        DbBackend::Sqlite => Ok(
            "SELECT scope_key, module_slug, release_digest FROM rbac_artifact_permission_installations WHERE installation_id = ?1 LIMIT 1",
        ),
        DbBackend::Postgres => Ok(
            "SELECT scope_key, module_slug, release_digest FROM rbac_artifact_permission_installations WHERE installation_id = $1 LIMIT 1",
        ),
        backend => Err(PortError::validation(
            "rbac.artifact_permission_backend_unsupported",
            format!("artifact permission catalog does not support {backend:?}"),
        )),
    }
}

fn definition_insert_sql(backend: DbBackend) -> Result<&'static str, PortError> {
    match backend {
        DbBackend::Sqlite => Ok(
            "INSERT INTO rbac_artifact_permission_definitions (id, scope_key, installation_id, module_slug, release_digest, permission_key) VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (scope_key, installation_id, permission_key) DO NOTHING",
        ),
        DbBackend::Postgres => Ok(
            "INSERT INTO rbac_artifact_permission_definitions (id, scope_key, installation_id, module_slug, release_digest, permission_key) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (scope_key, installation_id, permission_key) DO NOTHING",
        ),
        backend => Err(PortError::validation(
            "rbac.artifact_permission_backend_unsupported",
            format!("artifact permission catalog does not support {backend:?}"),
        )),
    }
}

fn definition_select_sql(backend: DbBackend) -> Result<&'static str, PortError> {
    match backend {
        DbBackend::Sqlite => Ok(
            "SELECT id, module_slug, release_digest FROM rbac_artifact_permission_definitions WHERE scope_key = ?1 AND installation_id = ?2 AND permission_key = ?3 LIMIT 1",
        ),
        DbBackend::Postgres => Ok(
            "SELECT id, module_slug, release_digest FROM rbac_artifact_permission_definitions WHERE scope_key = $1 AND installation_id = $2 AND permission_key = $3 LIMIT 1",
        ),
        backend => Err(PortError::validation(
            "rbac.artifact_permission_backend_unsupported",
            format!("artifact permission catalog does not support {backend:?}"),
        )),
    }
}

fn translation_upsert_sql(backend: DbBackend) -> Result<&'static str, PortError> {
    match backend {
        DbBackend::Sqlite => Ok(
            "INSERT INTO rbac_artifact_permission_translations (id, artifact_permission_id, locale, label, description) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (artifact_permission_id, locale) DO UPDATE SET label = excluded.label, description = excluded.description",
        ),
        DbBackend::Postgres => Ok(
            "INSERT INTO rbac_artifact_permission_translations (id, artifact_permission_id, locale, label, description) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (artifact_permission_id, locale) DO UPDATE SET label = EXCLUDED.label, description = EXCLUDED.description",
        ),
        backend => Err(PortError::validation(
            "rbac.artifact_permission_backend_unsupported",
            format!("artifact permission catalog does not support {backend:?}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{ArtifactPermissionLocalization, ArtifactPermissionRegistration};
    use sea_orm::{ConnectionTrait, Database, DatabaseConnection};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};

    fn sample_permissions() -> Vec<ArtifactPermissionRegistration> {
        vec![ArtifactPermissionRegistration {
            key: "sample_module.events.handle".to_string(),
            localizations: vec![ArtifactPermissionLocalization {
                locale: "en".to_string(),
                label: "Handle event".to_string(),
                description: "Allows handling an admitted event".to_string(),
            }],
        }]
    }

    async fn migrate_catalog(database: &DatabaseConnection) {
        database
            .execute_unprepared("PRAGMA foreign_keys = ON")
            .await
            .expect("enable SQLite foreign keys");
        for statement in [
            "CREATE TABLE users (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL)",
            "CREATE TABLE roles (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL)",
        ] {
            database
                .execute_unprepared(statement)
                .await
                .expect("create RBAC catalog parent table");
        }
        let manager = SchemaManager::new(database);
        super::super::m20260714_900002_create_rbac_invalidation_state::Migration
            .up(&manager)
            .await
            .expect("apply invalidation state migration");
        super::super::m20260716_000001_artifact_permission_catalog::Migration
            .up(&manager)
            .await
            .expect("apply legacy catalog migration");
        super::super::m20260717_000001_artifact_role_permissions::Migration
            .up(&manager)
            .await
            .expect("apply legacy artifact grant migration");
        super::super::m20260803_000001_canonicalize_artifact_permissions::Migration
            .up(&manager)
            .await
            .expect("apply canonical artifact permission cutover");
        super::super::m20261201_000222_seal_artifact_release_vocabulary::Migration
            .up(&manager)
            .await
            .expect("apply complete release admission seal");
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_RBAC_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_scoped_projection_shares_admission_gate_and_reserves_relation_modes() {
        use std::time::Duration;

        async fn tx(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
            let tx = db
                .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
                .await
                .unwrap();
            tx.execute_unprepared(&format!(
                "SET LOCAL search_path TO {schema}; SET LOCAL statement_timeout = '8s'"
            ))
            .await
            .unwrap();
            tx
        }
        let db = Database::connect(std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("rbac_projection_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = tx(&db, &schema).await;
        setup.execute_unprepared(
            "CREATE TABLE rbac_artifact_release_permission_definitions
                (id UUID PRIMARY KEY, release_digest TEXT NOT NULL, module_slug TEXT NOT NULL,
                permission_key TEXT NOT NULL, UNIQUE(release_digest, permission_key));
             CREATE TABLE rbac_artifact_release_permission_translations (id UUID PRIMARY KEY);
             CREATE TABLE rbac_artifact_permission_installations (id UUID PRIMARY KEY);
             CREATE TABLE rbac_artifact_permission_definitions (id UUID PRIMARY KEY);
             CREATE TABLE rbac_artifact_permission_translations (id UUID PRIMARY KEY);
             CREATE TABLE rbac_invalidation_state (scope TEXT PRIMARY KEY, generation BIGINT NOT NULL)"
        ).await.unwrap();
        crate::m20261201_000222_seal_artifact_release_vocabulary::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .unwrap();
        setup.commit().await.unwrap();

        let admission = tx(&db, &schema).await;
        lock_release_admission(&admission, "one").await.unwrap();
        let projection = tx(&db, &schema).await;
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            reserve_scoped_projection(&projection, "one"),
        )
        .await
        .expect("same-release admission must not wait")
        .unwrap_err();
        assert!(format!("{error:?}").contains("RBAC release admission busy"));
        projection.rollback().await.unwrap();
        let independent = tx(&db, &schema).await;
        reserve_scoped_projection(&independent, "two")
            .await
            .unwrap();
        independent.rollback().await.unwrap();
        admission.rollback().await.unwrap();

        for table in [
            "rbac_artifact_release_permission_translations",
            "rbac_artifact_permission_installations",
            "rbac_artifact_permission_definitions",
            "rbac_artifact_permission_translations",
        ] {
            let holder = tx(&db, &schema).await;
            holder
                .execute_unprepared(&format!("LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE"))
                .await
                .unwrap();
            let projection = tx(&db, &schema).await;
            let error = tokio::time::timeout(
                Duration::from_secs(2),
                reserve_scoped_projection(&projection, "one"),
            )
            .await
            .expect("projection relation admission must not wait")
            .unwrap_err();
            assert!(format!("{error:?}").contains("could not obtain lock on relation"));
            projection.rollback().await.unwrap();
            holder.rollback().await.unwrap();
        }

        // Preview must refuse a late watermark table lock instead of
        // waiting while holding its earlier vocabulary relation locks.
        let preview = tx(&db, &schema).await;
        ensure_release_visibility(&preview).await.unwrap();
        let holder = tx(&db, &schema).await;
        holder
            .execute_unprepared("LOCK TABLE rbac_invalidation_state IN ACCESS EXCLUSIVE MODE")
            .await
            .unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            reserve_preview_generation_visibility(&preview),
        )
        .await
        .expect("late preview generation fence must not wait")
        .unwrap_err();
        assert!(format!("{error:?}").contains("could not obtain lock on relation"));
        preview.rollback().await.unwrap();
        holder.rollback().await.unwrap();

        let projection = tx(&db, &schema).await;
        reserve_scoped_projection(&projection, "one").await.unwrap();
        let holder = tx(&db, &schema).await;
        assert!(
            holder
                .execute_unprepared(
                    "LOCK TABLE rbac_artifact_permission_translations IN SHARE MODE NOWAIT"
                )
                .await
                .is_err()
        );
        holder.rollback().await.unwrap();
        projection.rollback().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn admission_and_scoped_projection_are_idempotent() {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database");
        migrate_catalog(&database).await;
        let catalog = RbacArtifactPermissionCatalog::new(database.clone());
        let release_digest = format!("sha256:{}", "a".repeat(64));

        let mut permissions = sample_permissions();
        permissions[0].localizations[0].locale = "EN_us".to_string();

        catalog
            .admit_release_permissions(ReleasePermissionAdmissionRequest {
                module_slug: "sample_module".to_string(),
                release_digest: release_digest.clone(),
                permissions: permissions.clone(),
            })
            .await
            .expect("initial admission");

        // Idempotent retry with normalized locale
        permissions[0].localizations[0].locale = "en-US".to_string();
        catalog
            .admit_release_permissions(ReleasePermissionAdmissionRequest {
                module_slug: "sample_module".to_string(),
                release_digest: release_digest.clone(),
                permissions,
            })
            .await
            .expect("idempotent admission retry");

        // Now project into scoped installation
        let installation_id = Uuid::new_v4();
        catalog
            .project_scoped_permissions(ScopedPermissionProjectionRequest {
                scope: ArtifactPermissionScope::Platform,
                installation_id,
                module_slug: "sample_module".to_string(),
                release_digest: release_digest.clone(),
            })
            .await
            .expect("initial projection");

        // Idempotent retry of projection
        catalog
            .project_scoped_permissions(ScopedPermissionProjectionRequest {
                scope: ArtifactPermissionScope::Platform,
                installation_id,
                module_slug: "sample_module".to_string(),
                release_digest: release_digest.clone(),
            })
            .await
            .expect("idempotent projection retry");

        for (table, expected) in [
            ("rbac_artifact_release_permission_definitions", 1_i64),
            ("rbac_artifact_release_permission_translations", 1_i64),
            ("rbac_artifact_permission_definitions", 1_i64),
            ("rbac_artifact_permission_translations", 1_i64),
        ] {
            let row = database
                .query_one_raw(Statement::from_string(
                    DbBackend::Sqlite,
                    format!("SELECT COUNT(*) AS count FROM {table}"),
                ))
                .await
                .expect("catalog query")
                .expect("catalog row");
            let count: i64 = row.try_get("", "count").expect("count");
            assert_eq!(count, expected);
        }
    }

    #[tokio::test]
    async fn projection_rejects_identity_rebinding() {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database");
        migrate_catalog(&database).await;
        let catalog = RbacArtifactPermissionCatalog::new(database);
        let installation_id = Uuid::new_v4();
        let release_digest = format!("sha256:{}", "a".repeat(64));

        catalog
            .admit_release_permissions(ReleasePermissionAdmissionRequest {
                module_slug: "sample_module".to_string(),
                release_digest: release_digest.clone(),
                permissions: sample_permissions(),
            })
            .await
            .expect("admission");

        catalog
            .project_scoped_permissions(ScopedPermissionProjectionRequest {
                scope: ArtifactPermissionScope::Platform,
                installation_id,
                module_slug: "sample_module".to_string(),
                release_digest: release_digest.clone(),
            })
            .await
            .expect("projection");

        let error = catalog
            .project_scoped_permissions(ScopedPermissionProjectionRequest {
                scope: ArtifactPermissionScope::Platform,
                installation_id,
                module_slug: "sample_module".to_string(),
                release_digest: format!("sha256:{}", "b".repeat(64)),
            })
            .await
            .expect_err("identity rebinding must fail closed");

        assert_eq!(error.code, "rbac.artifact_permission_identity_conflict");
    }

    #[tokio::test]
    async fn projection_rejects_installation_scope_rebinding() {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database");
        migrate_catalog(&database).await;
        let catalog = RbacArtifactPermissionCatalog::new(database);
        let installation_id = Uuid::new_v4();
        let release_digest = format!("sha256:{}", "a".repeat(64));

        catalog
            .admit_release_permissions(ReleasePermissionAdmissionRequest {
                module_slug: "sample_module".to_string(),
                release_digest: release_digest.clone(),
                permissions: sample_permissions(),
            })
            .await
            .expect("admission");

        catalog
            .project_scoped_permissions(ScopedPermissionProjectionRequest {
                scope: ArtifactPermissionScope::Platform,
                installation_id,
                module_slug: "sample_module".to_string(),
                release_digest: release_digest.clone(),
            })
            .await
            .expect("projection");

        let error = catalog
            .project_scoped_permissions(ScopedPermissionProjectionRequest {
                scope: ArtifactPermissionScope::Tenant {
                    tenant_id: Uuid::new_v4(),
                },
                installation_id,
                module_slug: "sample_module".to_string(),
                release_digest: release_digest.clone(),
            })
            .await
            .expect_err("scope rebinding must fail closed");

        assert_eq!(error.code, "rbac.artifact_permission_identity_conflict");
    }

    #[tokio::test]
    async fn continuity_evaluation_verifies_authorization_fingerprint_invariance() {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database");
        migrate_catalog(&database).await;
        let catalog = RbacArtifactPermissionCatalog::new(database);

        let pred_permissions = sample_permissions();
        let mut cand_permissions = sample_permissions();
        // Change ONLY display text/localizations in candidate
        cand_permissions[0].localizations[0].label = "Updated event label".to_string();
        cand_permissions[0].localizations[0].description = "New description".to_string();
        for (digest, permissions) in [("1", &pred_permissions), ("2", &cand_permissions)] {
            catalog
                .admit_release_permissions(ReleasePermissionAdmissionRequest {
                    module_slug: "sample_module".into(),
                    release_digest: format!("sha256:{}", digest.repeat(64)),
                    permissions: permissions.clone(),
                })
                .await
                .unwrap();
        }

        let receipt = catalog
            .evaluate_permission_continuity(PermissionContinuityEvaluationRequest {
                scope: ArtifactPermissionScope::Platform,
                predecessor_release_digest: format!("sha256:{}", "1".repeat(64)),
                candidate_release_digest: format!("sha256:{}", "2".repeat(64)),
                predecessor_permissions: pred_permissions,
                candidate_permissions: cand_permissions,
                expected_rbac_epoch: 0,
            })
            .await
            .expect("continuity evaluation");

        // Even though labels changed, authorization fingerprint is identical and approved is true!
        assert!(receipt.approved);
        assert_eq!(
            receipt.diff.unchanged_keys,
            vec!["sample_module.events.handle"]
        );
        assert!(receipt.diff.added_keys.is_empty());
        assert!(receipt.diff.removed_dormant_keys.is_empty());

        // Now add a new permission key in candidate
        let mut cand_permissions_modified = sample_permissions();
        cand_permissions_modified.push(ArtifactPermissionRegistration {
            key: "sample_module.admin.delete".to_string(),
            localizations: vec![ArtifactPermissionLocalization {
                locale: "en".to_string(),
                label: "Delete".to_string(),
                description: "Delete item".to_string(),
            }],
        });

        catalog
            .admit_release_permissions(ReleasePermissionAdmissionRequest {
                module_slug: "sample_module".into(),
                release_digest: format!("sha256:{}", "3".repeat(64)),
                permissions: cand_permissions_modified.clone(),
            })
            .await
            .unwrap();

        let receipt_modified = catalog
            .evaluate_permission_continuity(PermissionContinuityEvaluationRequest {
                scope: ArtifactPermissionScope::Platform,
                predecessor_release_digest: format!("sha256:{}", "1".repeat(64)),
                candidate_release_digest: format!("sha256:{}", "3".repeat(64)),
                predecessor_permissions: sample_permissions(),
                candidate_permissions: cand_permissions_modified,
                expected_rbac_epoch: 0,
            })
            .await
            .expect("continuity evaluation");

        // Key set changed -> approved must be false, requiring explicit operator approval!
        assert!(!receipt_modified.approved);
        assert_eq!(
            receipt_modified.diff.added_keys,
            vec!["sample_module.admin.delete"]
        );
    }

    #[test]
    fn continuity_receipt_digest_frames_fields_and_all_diff_buckets() {
        let digest = |pred: &str, cand: &str, diff: &ArtifactPermissionDiff| {
            compute_receipt_digest(
                &ArtifactPermissionScope::Platform,
                pred,
                cand,
                "fingerprint",
                7,
                false,
                diff,
            )
        };
        let empty = ArtifactPermissionDiff::default();
        assert_ne!(digest("a", "bc", &empty), digest("ab", "c", &empty));
        let split = ArtifactPermissionDiff {
            unchanged_keys: vec!["mod.a".into(), "mod.b".into()],
            ..Default::default()
        };
        let joined = ArtifactPermissionDiff {
            unchanged_keys: vec!["mod.amod.b".into()],
            ..Default::default()
        };
        assert_ne!(digest("a", "b", &split), digest("a", "b", &joined));
        let added = ArtifactPermissionDiff {
            added_keys: split.unchanged_keys.clone(),
            ..Default::default()
        };
        let modified = ArtifactPermissionDiff {
            modified_keys: split.unchanged_keys.clone(),
            ..Default::default()
        };
        assert_ne!(digest("a", "b", &split), digest("a", "b", &added));
        assert_ne!(digest("a", "b", &empty), digest("a", "b", &modified));
    }

    #[tokio::test]
    async fn continuity_rejects_unadmitted_or_incomplete_vocabulary() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        migrate_catalog(&database).await;
        let catalog = RbacArtifactPermissionCatalog::new(database);
        let request = PermissionContinuityEvaluationRequest {
            scope: ArtifactPermissionScope::Platform,
            predecessor_release_digest: format!("sha256:{}", "1".repeat(64)),
            candidate_release_digest: format!("sha256:{}", "2".repeat(64)),
            predecessor_permissions: sample_permissions(),
            candidate_permissions: sample_permissions(),
            expected_rbac_epoch: 0,
        };
        let error = catalog
            .evaluate_permission_continuity(request.clone())
            .await
            .unwrap_err();
        assert_eq!(
            error.code,
            "rbac.artifact_permission_continuity_vocabulary_mismatch"
        );

        let mut empty = request.clone();
        empty.predecessor_permissions.clear();
        empty.candidate_permissions.clear();
        assert!(
            catalog
                .evaluate_permission_continuity(empty.clone())
                .await
                .is_err()
        );

        for release_digest in [
            &request.predecessor_release_digest,
            &request.candidate_release_digest,
        ] {
            catalog
                .admit_release_permissions(ReleasePermissionAdmissionRequest {
                    module_slug: "sample_module".into(),
                    release_digest: release_digest.clone(),
                    permissions: sample_permissions(),
                })
                .await
                .unwrap();
        }
        assert!(
            catalog
                .evaluate_permission_continuity(request.clone())
                .await
                .unwrap()
                .approved
        );
        assert!(catalog.evaluate_permission_continuity(empty).await.is_err());

        let mut duplicate = request.clone();
        duplicate.candidate_permissions.extend(sample_permissions());
        assert_eq!(
            catalog
                .evaluate_permission_continuity(duplicate)
                .await
                .unwrap_err()
                .code,
            "rbac.artifact_permission_continuity_invalid",
        );
        let mut nil_scope = request.clone();
        nil_scope.scope = ArtifactPermissionScope::Tenant {
            tenant_id: Uuid::nil(),
        };
        assert_eq!(
            catalog
                .evaluate_permission_continuity(nil_scope)
                .await
                .unwrap_err()
                .code,
            "rbac.artifact_permission_continuity_invalid",
        );
        let mut stale = request;
        stale.expected_rbac_epoch = 1;
        assert!(
            !catalog
                .evaluate_permission_continuity(stale)
                .await
                .unwrap()
                .approved
        );
    }

    #[tokio::test]
    async fn sealed_release_admission_rejects_expansion_and_supports_empty_releases() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        migrate_catalog(&database).await;
        let catalog = RbacArtifactPermissionCatalog::new(database.clone());
        let release = format!("sha256:{}", "a".repeat(64));
        let request = ReleasePermissionAdmissionRequest {
            module_slug: "sample_module".into(),
            release_digest: release.clone(),
            permissions: sample_permissions(),
        };
        catalog
            .admit_release_permissions(request.clone())
            .await
            .unwrap();
        catalog
            .admit_release_permissions(request.clone())
            .await
            .unwrap();

        let mut expanded = request.clone();
        let mut extra = sample_permissions().remove(0);
        extra.key = "sample_module.extra".into();
        expanded.permissions.push(extra);
        assert!(catalog.admit_release_permissions(expanded).await.is_err());
        let mut reduced = request.clone();
        reduced.permissions.clear();
        assert!(catalog.admit_release_permissions(reduced).await.is_err());
        let mut rebound = request;
        rebound.module_slug = "other".into();
        rebound.permissions.clear();
        assert!(catalog.admit_release_permissions(rebound).await.is_err());

        database
            .execute_unprepared("PRAGMA recursive_triggers = OFF")
            .await
            .unwrap();
        for sql in [
            "INSERT INTO rbac_artifact_release_permission_definitions (id, release_digest, module_slug, permission_key) SELECT 'new', release_digest, module_slug, 'sample_module.extra' FROM rbac_artifact_release_permission_admissions",
            "DELETE FROM rbac_artifact_release_permission_definitions",
            "INSERT OR REPLACE INTO rbac_artifact_release_permission_definitions (id, release_digest, module_slug, permission_key) SELECT id, 'other-release', module_slug, permission_key FROM rbac_artifact_release_permission_definitions",
            "INSERT OR REPLACE INTO rbac_artifact_release_permission_definitions (rowid, id, release_digest, module_slug, permission_key) SELECT rowid, 'other-id', 'other-release', module_slug, permission_key FROM rbac_artifact_release_permission_definitions",
            "INSERT OR REPLACE INTO rbac_artifact_release_permission_admissions SELECT release_digest, module_slug, '[]' FROM rbac_artifact_release_permission_admissions",
            "DELETE FROM rbac_artifact_release_permission_admissions",
        ] {
            assert!(database.execute_unprepared(sql).await.is_err(), "{sql}");
        }

        let empty_release = format!("sha256:{}", "b".repeat(64));
        let empty_candidate = format!("sha256:{}", "c".repeat(64));
        let empty = |release_digest: String| ReleasePermissionAdmissionRequest {
            module_slug: "sample_module".into(),
            release_digest,
            permissions: Vec::new(),
        };
        let projection = ScopedPermissionProjectionRequest {
            scope: ArtifactPermissionScope::Platform,
            installation_id: Uuid::new_v4(),
            module_slug: "sample_module".into(),
            release_digest: empty_release.clone(),
        };
        assert_eq!(
            catalog
                .project_scoped_permissions(projection.clone())
                .await
                .unwrap_err()
                .code,
            "rbac.artifact_permission_release_unsealed",
        );
        catalog
            .admit_release_permissions(empty(empty_release.clone()))
            .await
            .unwrap();
        catalog
            .admit_release_permissions(empty(empty_candidate.clone()))
            .await
            .unwrap();
        catalog
            .project_scoped_permissions(projection)
            .await
            .unwrap();
        // Empty releases still materialize the exact scoped identity; a
        // rejected unsealed projection must not leave an extra identity.
        let count = database
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT count(*) AS count FROM rbac_artifact_permission_installations",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "count")
            .unwrap();
        assert_eq!(count, 1);
        let receipt = catalog
            .evaluate_permission_continuity(PermissionContinuityEvaluationRequest {
                scope: ArtifactPermissionScope::Platform,
                predecessor_release_digest: empty_release.clone(),
                candidate_release_digest: empty_candidate,
                predecessor_permissions: Vec::new(),
                candidate_permissions: Vec::new(),
                expected_rbac_epoch: 0,
            })
            .await
            .unwrap();
        assert!(receipt.approved);
        let mut expansion = empty(empty_release);
        expansion.permissions = sample_permissions();
        assert!(catalog.admit_release_permissions(expansion).await.is_err());
    }

    #[tokio::test]
    async fn suppressed_translation_write_does_not_seal_partial_release() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        migrate_catalog(&database).await;
        let catalog = RbacArtifactPermissionCatalog::new(database.clone());
        database.execute_unprepared(
            "CREATE TRIGGER suppress_release_copy BEFORE INSERT ON rbac_artifact_release_permission_translations BEGIN SELECT RAISE(IGNORE); END"
        ).await.unwrap();
        let request = ReleasePermissionAdmissionRequest {
            module_slug: "sample_module".into(),
            release_digest: format!("sha256:{}", "e".repeat(64)),
            permissions: sample_permissions(),
        };
        assert!(
            catalog
                .admit_release_permissions(request.clone())
                .await
                .is_err()
        );
        for table in [
            "rbac_artifact_release_permission_admissions",
            "rbac_artifact_release_permission_definitions",
        ] {
            let count = database
                .query_one_raw(Statement::from_string(
                    DbBackend::Sqlite,
                    format!("SELECT count(*) AS count FROM {table}"),
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<i64>("", "count")
                .unwrap();
            assert_eq!(count, 0);
        }
        database
            .execute_unprepared("DROP TRIGGER suppress_release_copy")
            .await
            .unwrap();
        catalog.admit_release_permissions(request).await.unwrap();
    }

    #[tokio::test]
    async fn rewritten_translation_copy_rolls_back_admission_and_projection() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        migrate_catalog(&database).await;
        let catalog = RbacArtifactPermissionCatalog::new(database.clone());
        let release_digest = format!("sha256:{}", "a".repeat(64));
        let admission = ReleasePermissionAdmissionRequest {
            module_slug: "sample_module".into(),
            release_digest: release_digest.clone(),
            permissions: sample_permissions(),
        };
        database.execute_unprepared(
            "CREATE TRIGGER rewrite_release_copy AFTER INSERT ON rbac_artifact_release_permission_translations
             BEGIN UPDATE rbac_artifact_release_permission_translations SET label = 'rewritten' WHERE id = NEW.id; END",
        ).await.unwrap();
        let error = catalog
            .admit_release_permissions(admission.clone())
            .await
            .unwrap_err();
        assert_eq!(error.code, "rbac.artifact_permission_translation_mismatch");
        for table in [
            "rbac_artifact_release_permission_admissions",
            "rbac_artifact_release_permission_definitions",
            "rbac_artifact_release_permission_translations",
        ] {
            let count = database
                .query_one_raw(Statement::from_string(
                    DbBackend::Sqlite,
                    format!("SELECT count(*) AS count FROM {table}"),
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<i64>("", "count")
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
        database
            .execute_unprepared("DROP TRIGGER rewrite_release_copy")
            .await
            .unwrap();
        catalog.admit_release_permissions(admission).await.unwrap();

        let projection = ScopedPermissionProjectionRequest {
            scope: ArtifactPermissionScope::Platform,
            installation_id: Uuid::new_v4(),
            module_slug: "sample_module".into(),
            release_digest,
        };
        database.execute_unprepared(
            "CREATE TRIGGER rewrite_scoped_copy AFTER INSERT ON rbac_artifact_permission_translations
             BEGIN UPDATE rbac_artifact_permission_translations SET description = 'rewritten' WHERE id = NEW.id; END",
        ).await.unwrap();
        let error = catalog
            .project_scoped_permissions(projection.clone())
            .await
            .unwrap_err();
        assert_eq!(error.code, "rbac.artifact_permission_translation_mismatch");
        for table in [
            "rbac_artifact_permission_installations",
            "rbac_artifact_permission_definitions",
            "rbac_artifact_permission_translations",
        ] {
            let count = database
                .query_one_raw(Statement::from_string(
                    DbBackend::Sqlite,
                    format!("SELECT count(*) AS count FROM {table}"),
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<i64>("", "count")
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
        database
            .execute_unprepared("DROP TRIGGER rewrite_scoped_copy")
            .await
            .unwrap();
        catalog
            .project_scoped_permissions(projection)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn legacy_release_requires_exact_manifest_re_admission() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        migrate_catalog(&database).await;
        let catalog = RbacArtifactPermissionCatalog::new(database.clone());
        let release = format!("sha256:{}", "d".repeat(64));
        database.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO rbac_artifact_release_permission_definitions (id, release_digest, module_slug, permission_key) VALUES (?1, ?2, 'sample_module', 'sample_module.events.handle')",
            vec![Uuid::new_v4().into(), release.clone().into()],
        )).await.unwrap();
        let request = ReleasePermissionAdmissionRequest {
            module_slug: "sample_module".into(),
            release_digest: release,
            permissions: sample_permissions(),
        };
        let mut mismatch = request.clone();
        mismatch.permissions.clear();
        assert!(catalog.admit_release_permissions(mismatch).await.is_err());
        catalog.admit_release_permissions(request).await.unwrap();
    }

    #[tokio::test]
    async fn commit_revalidation_checks_exact_receipt_without_advancing_generation() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        migrate_catalog(&database).await;
        let catalog = RbacArtifactPermissionCatalog::new(database.clone());
        let request = PermissionContinuityEvaluationRequest {
            scope: ArtifactPermissionScope::Tenant {
                tenant_id: Uuid::new_v4(),
            },
            predecessor_release_digest: format!("sha256:{}", "1".repeat(64)),
            candidate_release_digest: format!("sha256:{}", "2".repeat(64)),
            predecessor_permissions: sample_permissions(),
            candidate_permissions: sample_permissions(),
            expected_rbac_epoch: 0,
        };
        for release_digest in [
            &request.predecessor_release_digest,
            &request.candidate_release_digest,
        ] {
            catalog
                .admit_release_permissions(ReleasePermissionAdmissionRequest {
                    module_slug: "sample_module".into(),
                    release_digest: release_digest.clone(),
                    permissions: sample_permissions(),
                })
                .await
                .unwrap();
        }
        let receipt = catalog
            .evaluate_permission_continuity(request.clone())
            .await
            .unwrap();
        assert!(receipt.approved);
        let tx = database.begin().await.unwrap();
        RbacArtifactPermissionCatalog::revalidate_permission_continuity_for_commit_on(
            &tx, &request, &receipt,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(
            read_permission_invalidation_generation(&database)
                .await
                .unwrap(),
            0
        );

        let mut forged = receipt.clone();
        forged
            .diff
            .modified_keys
            .push("sample_module.events.handle".into());
        let mut wrong_scope = receipt.clone();
        wrong_scope.scope = ArtifactPermissionScope::Platform;
        let mut wrong_digest = receipt.clone();
        wrong_digest.receipt_digest = "sha256:forged".into();
        let mut denied = receipt.clone();
        denied.approved = false;
        for invalid in [forged, wrong_scope, wrong_digest, denied] {
            let tx = database.begin().await.unwrap();
            let error =
                RbacArtifactPermissionCatalog::revalidate_permission_continuity_for_commit_on(
                    &tx, &request, &invalid,
                )
                .await
                .unwrap_err();
            assert_eq!(
                error.code,
                "rbac.artifact_permission_continuity_receipt_conflict"
            );
            tx.rollback().await.unwrap();
        }

        let tx = database.begin().await.unwrap();
        crate::reserve_permission_invalidation_generation(&tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let tx = database.begin().await.unwrap();
        let error = RbacArtifactPermissionCatalog::revalidate_permission_continuity_for_commit_on(
            &tx, &request, &receipt,
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.code,
            "rbac.artifact_permission_continuity_receipt_conflict"
        );
        tx.rollback().await.unwrap();
        assert_eq!(
            read_permission_invalidation_generation(&database)
                .await
                .unwrap(),
            1
        );
    }

    #[tokio::test]
    async fn continuity_fails_closed_when_durable_epoch_is_unavailable() {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database");
        migrate_catalog(&database).await;
        database
            .execute_unprepared("DROP TABLE rbac_invalidation_state")
            .await
            .expect("remove durable epoch state");
        let catalog = RbacArtifactPermissionCatalog::new(database);

        let error = catalog
            .evaluate_permission_continuity(PermissionContinuityEvaluationRequest {
                scope: ArtifactPermissionScope::Platform,
                predecessor_release_digest: "sha256:pred".to_string(),
                candidate_release_digest: "sha256:candidate".to_string(),
                predecessor_permissions: sample_permissions(),
                candidate_permissions: sample_permissions(),
                expected_rbac_epoch: 0,
            })
            .await
            .expect_err("missing durable epoch must not approve continuity");

        assert_eq!(error.code, "rbac.artifact_permission_catalog");
    }
}
