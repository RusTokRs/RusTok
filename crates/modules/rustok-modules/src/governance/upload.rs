//! Publish artifact upload slots and request initialization.

use futures_util::TryStreamExt;
use object_store::{ObjectStoreExt, PutMode, path::Path};
use rustok_storage::StorageRuntime;
use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult, Statement, Value};
use sha2::{Digest, Sha256};

use super::commands::valid_command_context_actor;
use super::helpers::*;
use super::mapping::*;
use super::receipts::*;
use super::receipts_reviews::lock_publish_request;
use super::validation_evidence::*;
use super::*;
use crate::marketplace_content::ModuleMarketplaceContentProjection;

impl SeaOrmModuleGovernanceService {
    /// The host can deliver bytes, but cannot settle a registry attachment
    /// without first verifying the owner-issued content-addressed object.
    pub async fn upload_publish_artifact_bytes(
        &self,
        command: ModulePublishArtifactAttachCommand,
        storage: &StorageRuntime,
        bytes: bytes::Bytes,
    ) -> Result<ModulePublishArtifactAttachResult, ModuleGovernanceError> {
        let slot = self
            .stage_publish_artifact_bytes(&command, storage, bytes)
            .await?;
        let result = self.attach_publish_artifact(command).await?;
        if result.artifact_storage_key != slot.artifact_storage_key {
            return Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict);
        }
        Ok(result)
    }

    /// Authorize the owner-derived slot and verify the physical bytes before
    /// any attachment or replay. An attached slot is read-only: missing or
    /// corrupt bytes require explicit recovery, not implicit recreation.
    async fn stage_publish_artifact_bytes(
        &self,
        command: &ModulePublishArtifactAttachCommand,
        storage: &StorageRuntime,
        bytes: bytes::Bytes,
    ) -> Result<ModuleGovernancePublishArtifactUploadSlot, ModuleGovernanceError> {
        let slot = self.prepare_publish_artifact_upload(command).await?;
        if i64::try_from(bytes.len()).ok() != Some(command.artifact_size)
            || hex::encode(Sha256::digest(&bytes)) != command.checksum_sha256
        {
            return Err(ModuleGovernanceError::InvalidPublishArtifactAttachCommand);
        }
        persist_verified_artifact(storage, &slot, &command.content_type, bytes).await?;
        Ok(slot)
    }

    /// Authorizes and derives the immutable content-addressed destination for
    /// one publish-artifact upload. The host may hash and deliver bytes, but
    /// cannot select a request state, grant itself upload authority, or
    /// construct an object key.
    pub async fn prepare_publish_artifact_upload(
        &self,
        command: &ModulePublishArtifactAttachCommand,
    ) -> Result<ModuleGovernancePublishArtifactUploadSlot, ModuleGovernanceError> {
        command.validate()?;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let request = locked_publish_artifact_request(&tx, backend, command).await?;
        let (slot, _) = inspect_publish_artifact_upload(&tx, backend, &request, command).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(slot)
    }

    /// Creates an authorized draft publish request, default-locale metadata,
    /// and audit fact atomically. The owner verifies the current durable owner
    /// binding before writing or replaying the request.
    pub async fn create_publish_request(
        &self,
        command: ModulePublishRequestCreateCommand,
    ) -> Result<String, ModuleGovernanceError> {
        let warnings = command.validation_warnings()?;
        if !valid_command_context_actor(&command.context, &command.actor_principal) {
            return Err(ModuleGovernanceError::InvalidPublishRequestCreateCommand);
        }
        let (request_id, command_digest) = publish_request_create_identity(&command)?;
        let marketplace_content =
            ModuleMarketplaceContentProjection::try_new(&command.name, &command.description)
                .map_err(|_| ModuleGovernanceError::InvalidPublishRequestCreateCommand)?;
        let default_locale = rustok_api::normalize_locale_tag(&command.default_locale)
            .ok_or(ModuleGovernanceError::InvalidPublishRequestCreateCommand)?;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.now_sql();
        let owner_principal = if command.actor_can_manage_modules {
            None
        } else {
            governance_owner_principal_for_slug(&tx, backend, &command.slug, true).await?
        };
        if !governance_actor_can_create_publish_request(
            owner_principal.as_ref(),
            &command.actor_principal,
            command.actor_can_manage_modules,
        ) {
            return Err(ModuleGovernanceError::PublishRequestCreationUnauthorized);
        }
        if read_publish_request_create_receipt(
            &tx,
            backend,
            &command,
            &request_id,
            &command_digest,
            false,
        )
        .await?
        {
            tx.commit().await.map_err(store_error)?;
            return Ok(request_id);
        }
        let receipt_command = command.clone();
        let already_created = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT id FROM registry_publish_requests WHERE id = {}",
                    mark(1)
                ),
                vec![request_id.clone().into()],
            ))
            .await
            .map_err(store_error)?;
        if already_created.is_some() {
            return Err(ModuleGovernanceError::PublishRequestCreationConflict);
        }
        let existing_release = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT id FROM registry_module_releases WHERE slug = {} AND version = {} LIMIT 1",
                    mark(1), mark(2)
                ),
                vec![command.slug.clone().into(), command.version.clone().into()],
            ))
            .await
            .map_err(store_error)?;
        if existing_release.is_some() {
            return Err(ModuleGovernanceError::PublishRequestReleaseAlreadyActive {
                slug: command.slug,
                version: command.version,
            });
        }
        let warnings = dedupe_validation_messages(warnings);
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO registry_publish_requests (id, slug, version, crate_name, default_locale, ownership, trust_level, license, entry_type, artifact_origin, marketplace, ui_packages, status, requested_by_principal, publisher_principal, approved_by_principal, rejected_by_principal, rejection_reason, changes_requested_by_principal, changes_requested_reason, changes_requested_reason_code, changes_requested_at, held_by_principal, held_reason, held_reason_code, held_at, held_from_status, validation_warnings, validation_errors, artifact_storage_key, artifact_checksum_sha256, artifact_size, artifact_content_type, submitted_at, validated_at, approved_at, published_at, created_at, updated_at) VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, 'draft', {}, {}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, {}, {}, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, {now}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6), mark(7), mark(8), mark(9), mark(10), mark(11), mark(12), mark(13), mark(14), mark(15), mark(16)),
            vec![request_id.clone().into(), command.slug.clone().into(), command.version.clone().into(), command.crate_name.into(), default_locale.clone().into(), command.ownership.into(), command.trust_level.into(), command.license.into(), command.entry_type.into(), command.artifact_origin.as_str().into(), Value::Json(Some(Box::new(command.marketplace))), Value::Json(Some(Box::new(command.ui_packages))), Value::Json(Some(Box::new(command.actor_principal.clone()))), Value::Json(Some(Box::new(command.actor_principal.clone()))), Value::Json(Some(Box::new(serde_json::json!(warnings.clone())))), Value::Json(Some(Box::new(serde_json::json!([]))))],
        )).await.map_err(store_error)?;
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO registry_publish_request_create_operations (operation_id, request_id, idempotency_key, command_digest, actor_id, trace_id, correlation_id, actor_principal, actor_can_manage_modules, committed_at) VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6), mark(7), mark(8), mark(9)),
            vec![backend.uuid_value(self.infrastructure.new_id()), request_id.clone().into(), backend.uuid_value(command.context.idempotency_key), command_digest.clone().into(), backend.uuid_value(command.context.actor_id), command.context.trace_id.clone().into(), backend.uuid_value(command.context.correlation_id), Value::Json(Some(Box::new(command.actor_principal.clone()))), command.actor_can_manage_modules.into()],
        )).await.map_err(store_error)?;
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO registry_publish_request_translations (request_id, locale, name, description, created_at, updated_at) VALUES ({}, {}, {}, {}, {now}, {now})", mark(1), mark(2), mark(3), mark(4)),
            vec![request_id.clone().into(), default_locale.into(), marketplace_content.name.into(), marketplace_content.description.into()],
        )).await.map_err(store_error)?;
        let details = serde_json::json!({
            "version": command.version,
            "status": "draft",
            "artifact_origin": command.artifact_origin.as_str(),
            "command_digest": command_digest,
            "warnings": warnings,
        });
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO registry_governance_events (id, slug, request_id, release_id, event_type, actor_principal, publisher_principal, details, created_at) VALUES ({}, {}, {}, NULL, 'request_created', {}, {}, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6)),
            vec![self.infrastructure.prefixed_id("rge").into(), command.slug.into(), request_id.clone().into(), Value::Json(Some(Box::new(command.actor_principal.clone()))), Value::Json(Some(Box::new(command.actor_principal))), Value::Json(Some(Box::new(details)))],
        )).await.map_err(store_error)?;
        if !read_publish_request_create_receipt(
            &tx,
            backend,
            &receipt_command,
            &request_id,
            &command_digest,
            true,
        )
        .await?
        {
            return Err(ModuleGovernanceError::Store(
                "registry create receipt was not recorded".into(),
            ));
        }
        tx.commit().await.map_err(store_error)?;
        Ok(request_id)
    }

    /// Attaches bytes already placed in an owner-issued slot to an eligible
    /// request. The command is re-authorized immediately before the durable
    /// state transition, so a slot preflight cannot become a write bypass.
    pub(super) async fn attach_publish_artifact(
        &self,
        command: ModulePublishArtifactAttachCommand,
    ) -> Result<ModulePublishArtifactAttachResult, ModuleGovernanceError> {
        command.validate()?;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.now_sql();
        let request = locked_publish_artifact_request(&tx, backend, &command).await?;
        let (slot, replay) =
            inspect_publish_artifact_upload(&tx, backend, &request, &command).await?;
        if let Some(result) = replay {
            tx.commit().await.map_err(store_error)?;
            return Ok(result);
        }
        let artifact_storage_key = slot.artifact_storage_key;
        let status: String = required_column(&request, "status")?;
        let reuploaded = status == "changes_requested";
        let existing_storage_key: Option<String> =
            optional_column(&request, "artifact_storage_key")?;
        let receipt = PublishArtifactReceipt { command: &command };
        let slug: String = request.try_get("", "slug").map_err(store_error)?;
        let version: String = request.try_get("", "version").map_err(store_error)?;
        let previous_storage_key = existing_storage_key;
        let existing_warnings: String = request
            .try_get("", "validation_warnings")
            .map_err(store_error)?;
        let requested_by: String = request
            .try_get("", "requested_by_principal")
            .map_err(store_error)?;
        let mut warnings = if reuploaded {
            Vec::new()
        } else {
            serde_json::from_str::<serde_json::Value>(&existing_warnings)
                .ok()
                .and_then(|value| value.as_array().cloned())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|value| value.as_str().map(ToString::to_string))
                .collect()
        };
        let actor = validation_stage_actor_label(&command.actor_principal)?;
        let requested_by_label = serde_json::from_str::<serde_json::Value>(&requested_by)
            .ok()
            .and_then(|value| {
                value
                    .get("id")
                    .or_else(|| value.get("subject"))
                    .and_then(serde_json::Value::as_str)
                    .map(ToString::to_string)
            })
            .unwrap_or(requested_by);
        if actor != requested_by_label {
            warnings.push(format!("Artifact was uploaded by '{actor}' for publish request originally created by '{requested_by_label}'."));
        }
        let warnings = dedupe_validation_messages(warnings);
        let request_updated = tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("UPDATE registry_publish_requests SET status = 'submitted', artifact_storage_key = {}, artifact_checksum_sha256 = {}, artifact_size = {}, artifact_content_type = {}, submitted_at = {now}, validation_warnings = {}, validation_errors = {}, approved_by_principal = NULL, rejected_by_principal = NULL, rejection_reason = NULL, validated_at = NULL, approved_at = NULL, published_at = NULL, revision = revision + 1, updated_at = {now} WHERE id = {} AND status IN ('draft', 'changes_requested') AND revision = {}", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6), mark(7), mark(8)),
            vec![artifact_storage_key.clone().into(), command.checksum_sha256.clone().into(), command.artifact_size.into(), command.content_type.clone().into(), Value::Json(Some(Box::new(serde_json::json!(warnings.clone())))), Value::Json(Some(Box::new(serde_json::json!([])))), command.request_id.clone().into(), command.expected_revision.into()],
        )).await.map_err(store_error)?;
        if request_updated.rows_affected() != 1 {
            return Err(publish_request_revision_conflict(
                &tx,
                backend,
                &command.request_id,
                command.expected_revision,
            )
            .await?);
        }
        if reuploaded {
            for table in ["registry_validation_stages", "registry_validation_jobs"] {
                tx.execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!("DELETE FROM {table} WHERE request_id = {}", mark(1)),
                    vec![command.request_id.clone().into()],
                ))
                .await
                .map_err(store_error)?;
            }
        }
        let attachment_revision = command.expected_revision + 1;
        let artifact_details = serde_json::json!({"version":version,"status":"submitted","attachment_revision":attachment_revision,"artifact_size":command.artifact_size,"content_type":command.content_type,"checksum_sha256":command.checksum_sha256});
        for (event_type, details) in [
            ("artifact_uploaded", artifact_details.clone()),
            (
                "artifact_reuploaded_after_changes_requested",
                artifact_details,
            ),
        ] {
            if event_type == "artifact_reuploaded_after_changes_requested" && !reuploaded {
                continue;
            }
            tx.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!("INSERT INTO registry_governance_events (id, slug, request_id, release_id, event_type, actor_principal, publisher_principal, details, created_at) VALUES ({}, {}, {}, NULL, {}, {}, NULL, {}, {now})", mark(1), mark(2), mark(3), mark(4), mark(5), mark(6)), vec![self.infrastructure.prefixed_id("rge").into(), slug.clone().into(), command.request_id.clone().into(), event_type.into(), Value::Json(Some(Box::new(command.actor_principal.clone()))), Value::Json(Some(Box::new(details)))] )).await.map_err(store_error)?;
        }
        let result = ModulePublishArtifactAttachResult {
            request_id: command.request_id.clone(),
            attachment_revision,
            artifact_storage_key,
            previous_storage_key,
            reuploaded_after_changes_requested: reuploaded,
        };
        record_publish_artifact_receipt(&self.infrastructure, &tx, backend, now, &receipt, &result)
            .await?;
        let settled = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT {proof} AS attachment_revision FROM registry_publish_requests r WHERE r.id = {}", mark(1), proof = current_attachment_revision_sql("r")),
            vec![command.request_id.clone().into()],
        )).await.map_err(store_error)?.ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
        if optional_column::<i64>(&settled, "attachment_revision")? != Some(attachment_revision) {
            return Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict);
        }
        tx.commit().await.map_err(store_error)?;
        Ok(result)
    }
}

/// Both slot issuance and settlement read the same request row and current
/// durable owner binding in the same fenced transaction. Storage I/O is
/// deliberately outside it; settlement never relies on the preflight grant.
async fn locked_publish_artifact_request(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    command: &ModulePublishArtifactAttachCommand,
) -> Result<QueryResult, ModuleGovernanceError> {
    // Lock before the statement that reads the correlated attachment proof,
    // so a lock wait cannot combine the new request row with an older
    // receipt snapshot on PostgreSQL READ COMMITTED.
    lock_publish_request(tx, backend, &command.request_id).await?;
    let request = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT r.slug, r.version, r.revision, r.status, r.artifact_storage_key, r.artifact_checksum_sha256, r.artifact_size, r.artifact_content_type, CAST(r.validation_warnings AS TEXT) AS validation_warnings, CAST(r.requested_by_principal AS TEXT) AS requested_by_principal, CAST(r.publisher_principal AS TEXT) AS publisher_principal, {proof} AS attachment_revision FROM registry_publish_requests r WHERE r.id = {}", backend.placeholder(1), proof = current_attachment_revision_sql("r")),
        vec![command.request_id.clone().into()],
    )).await.map_err(store_error)?.ok_or(ModuleGovernanceError::PublishRequestNotFound)?;
    let slug: String = required_column(&request, "slug")?;
    let requested = required_json_text(&request, "requested_by_principal")?;
    let publisher = optional_json_text(&request, "publisher_principal")?;
    let owner = if command.actor_can_manage_modules {
        None
    } else {
        governance_owner_principal_for_slug(tx, backend, &slug, true).await?
    };
    if !governance_actor_can_manage_request_principals(
        &requested,
        publisher.as_ref(),
        owner.as_ref(),
        &command.actor_principal,
        command.actor_can_manage_modules,
    ) {
        return Err(ModuleGovernanceError::PublishRequestArtifactUploadUnauthorized);
    }
    Ok(request)
}

async fn inspect_publish_artifact_upload(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    request: &QueryResult,
    command: &ModulePublishArtifactAttachCommand,
) -> Result<
    (
        ModuleGovernancePublishArtifactUploadSlot,
        Option<ModulePublishArtifactAttachResult>,
    ),
    ModuleGovernanceError,
> {
    let key = registry_publish_artifact_storage_key(&command.checksum_sha256)?;
    let matches_current = optional_column::<String>(request, "artifact_storage_key")?.as_deref()
        == Some(key.as_str())
        && optional_column::<String>(request, "artifact_checksum_sha256")?.as_deref()
            == Some(command.checksum_sha256.as_str())
        && optional_column::<i64>(request, "artifact_size")? == Some(command.artifact_size)
        && optional_column::<String>(request, "artifact_content_type")?.as_deref()
            == Some(command.content_type.as_str());
    let receipt = PublishArtifactReceipt { command };
    if let Some(result) = publish_artifact_replay(tx, backend, &receipt).await? {
        // An old receipt is not the current attachment, even when the bytes
        // are identical. Never re-create its object or reattach it.
        let current = optional_column::<i64>(request, "attachment_revision")?;
        if !matches_current
            || result.artifact_storage_key != key
            || current != Some(result.attachment_revision)
        {
            return Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict);
        }
        return Ok((
            ModuleGovernancePublishArtifactUploadSlot {
                request_id: command.request_id.clone(),
                artifact_storage_key: key,
                artifact_already_attached: true,
            },
            Some(result),
        ));
    }
    let status: String = required_column(request, "status")?;
    if !matches!(status.as_str(), "draft" | "changes_requested") {
        return Err(if matches_current {
            ModuleGovernanceError::PublishRequestArtifactReplayConflict
        } else {
            ModuleGovernanceError::PublishRequestCannotAttachArtifact(status)
        });
    }
    let revision: i64 = required_column(request, "revision")?;
    if command.expected_revision != revision {
        return Err(ModuleGovernanceError::PublishRequestRevisionConflict {
            expected: command.expected_revision,
            current: revision,
        });
    }
    Ok((
        ModuleGovernancePublishArtifactUploadSlot {
            request_id: command.request_id.clone(),
            artifact_storage_key: key,
            artifact_already_attached: matches_current,
        },
        None,
    ))
}

/// Read an already-authorized registry publish artifact, using the immutable
/// owner receipt. This is a bounded metadata/workspace bundle read, not
/// executable CAS access or an authorization decision.
pub async fn read_verified_publish_artifact(
    storage: &StorageRuntime,
    storage_key: &str,
    expected_size: u64,
    checksum_sha256: &str,
) -> Result<Vec<u8>, ModuleGovernanceError> {
    let integrity = || ModuleGovernanceError::PublishRequestArtifactReplayConflict;
    if expected_size == 0
        || expected_size > crate::MODULE_PUBLISH_ARTIFACT_MAX_BYTES as u64
        || registry_publish_artifact_storage_key(checksum_sha256)
            .ok()
            .as_deref()
            != Some(storage_key)
    {
        return Err(integrity());
    }
    let result = storage
        .objects
        .get(&Path::from(storage_key))
        .await
        .map_err(store_error)?;
    if result.meta.size != expected_size {
        return Err(integrity());
    }
    let size = usize::try_from(expected_size).map_err(|_| integrity())?;
    let mut stream = result.into_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.try_next().await.map_err(store_error)? {
        if bytes
            .len()
            .checked_add(chunk.len())
            .is_none_or(|end| end > size)
        {
            return Err(integrity());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() != size || hex::encode(Sha256::digest(&bytes)) != checksum_sha256 {
        return Err(integrity());
    }
    Ok(bytes)
}

/// Create only an unattached slot, then verify the complete stored object.
/// Compare incrementally to the already hashed upload to avoid allocating a
/// second, potentially unbounded body supplied by a damaged storage backend.
async fn persist_verified_artifact(
    storage: &StorageRuntime,
    slot: &ModuleGovernancePublishArtifactUploadSlot,
    content_type: &str,
    bytes: bytes::Bytes,
) -> Result<(), ModuleGovernanceError> {
    let path = Path::from(slot.artifact_storage_key.as_str());
    if !slot.artifact_already_attached {
        let mut options = storage.put_options(content_type);
        options.mode = PutMode::Create;
        match storage
            .objects
            .put_opts(&path, bytes.clone().into(), options)
            .await
        {
            Ok(_)
            | Err(object_store::Error::AlreadyExists { .. })
            | Err(object_store::Error::Precondition { .. }) => {}
            Err(error) => return Err(store_error(error)),
        }
    }

    let result = storage.objects.get(&path).await.map_err(store_error)?;
    if result.meta.size != bytes.len() as u64 {
        return Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict);
    }
    let mut stream = result.into_stream();
    let mut offset = 0usize;
    while let Some(chunk) = stream.try_next().await.map_err(store_error)? {
        let end = offset
            .checked_add(chunk.len())
            .ok_or(ModuleGovernanceError::PublishRequestArtifactReplayConflict)?;
        if bytes.get(offset..end) != Some(chunk.as_ref()) {
            return Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict);
        }
        offset = end;
    }
    if offset != bytes.len() {
        return Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict);
    }
    Ok(())
}

#[cfg(test)]
mod storage_tests {
    use super::*;

    #[tokio::test]
    async fn publish_artifact_read_checks_size_limit_and_checksum() {
        let storage = StorageRuntime::in_memory();
        let checksum = hex::encode(Sha256::digest(b"good"));
        let key = registry_publish_artifact_storage_key(&checksum).unwrap();
        let path = Path::from(key.as_str());
        for corrupt in [b"longer".as_slice(), b"bad".as_slice(), b"evil".as_slice()] {
            storage
                .objects
                .put(&path, bytes::Bytes::copy_from_slice(corrupt).into())
                .await
                .unwrap();
            assert!(matches!(
                read_verified_publish_artifact(&storage, &key, 4, &checksum).await,
                Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict)
            ));
        }
        storage
            .objects
            .put(&path, bytes::Bytes::from_static(b"good").into())
            .await
            .unwrap();
        assert!(matches!(
            read_verified_publish_artifact(
                &storage,
                &key,
                crate::MODULE_PUBLISH_ARTIFACT_MAX_BYTES as u64 + 1,
                &checksum,
            )
            .await,
            Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict)
        ));
        let foreign = "other-owner/objects/private";
        storage
            .objects
            .put(
                &Path::from(foreign),
                bytes::Bytes::from_static(b"good").into(),
            )
            .await
            .unwrap();
        for (locator, size, digest) in [
            (foreign, 4, checksum.as_str()),
            (key.as_str(), 0, checksum.as_str()),
            (key.as_str(), 4, "not-a-digest"),
        ] {
            assert_eq!(
                read_verified_publish_artifact(&storage, locator, size, digest).await,
                Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict)
            );
        }
        assert_eq!(
            read_verified_publish_artifact(&storage, &key, 4, &checksum)
                .await
                .unwrap(),
            b"good"
        );
    }

    #[tokio::test]
    async fn verified_slot_preserves_immutable_bytes_and_refuses_missing_replay() {
        let storage = StorageRuntime::in_memory();
        let mut slot = ModuleGovernancePublishArtifactUploadSlot {
            request_id: "test-request".into(),
            artifact_storage_key: registry_publish_artifact_storage_key(&hex::encode(
                Sha256::digest(b"good"),
            ))
            .expect("canonical key"),
            artifact_already_attached: false,
        };
        let bytes = bytes::Bytes::from_static(b"good");
        let path = Path::from(slot.artifact_storage_key.as_str());
        for _ in 0..2 {
            persist_verified_artifact(&storage, &slot, "application/octet-stream", bytes.clone())
                .await
                .expect("create or verify");
        }
        slot.artifact_already_attached = true;
        persist_verified_artifact(&storage, &slot, "application/octet-stream", bytes.clone())
            .await
            .expect("verified attached replay");

        storage
            .objects
            .put(&path, bytes::Bytes::from_static(b"evil").into())
            .await
            .expect("corrupt fixture");
        for attached in [false, true] {
            slot.artifact_already_attached = attached;
            assert!(matches!(
                persist_verified_artifact(
                    &storage,
                    &slot,
                    "application/octet-stream",
                    bytes.clone()
                )
                .await,
                Err(ModuleGovernanceError::PublishRequestArtifactReplayConflict)
            ));
            assert_eq!(
                storage
                    .objects
                    .get(&path)
                    .await
                    .expect("existing object")
                    .bytes()
                    .await
                    .expect("existing body")
                    .as_ref(),
                b"evil"
            );
        }

        storage.objects.delete(&path).await.expect("remove fixture");
        assert!(
            persist_verified_artifact(&storage, &slot, "application/octet-stream", bytes)
                .await
                .is_err()
        );
        assert!(matches!(
            storage.objects.head(&path).await,
            Err(object_store::Error::NotFound { .. })
        ));
    }
}

async fn read_publish_request_create_receipt(
    tx: &sea_orm::DatabaseTransaction,
    backend: SupportedBackend,
    command: &ModulePublishRequestCreateCommand,
    request_id: &str,
    command_digest: &str,
    require_current: bool,
) -> Result<bool, ModuleGovernanceError> {
    let mark = |n| backend.placeholder(n);
    let existing = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT o.command_digest, CAST(o.actor_id AS TEXT) AS actor_id, CAST(o.actor_principal AS TEXT) AS actor_principal, o.actor_can_manage_modules, r.slug, r.version, r.status, r.revision, CAST(r.requested_by_principal AS TEXT) AS requested_by_principal, (SELECT COUNT(*) FROM registry_publish_request_create_operations x WHERE x.request_id=o.request_id) AS receipt_count FROM registry_publish_request_create_operations o INNER JOIN registry_publish_requests r ON r.id=o.request_id WHERE o.request_id = {} AND o.idempotency_key = {}",
                    mark(1), mark(2),
                ),
                vec![request_id.to_owned().into(), backend.uuid_value(command.context.idempotency_key)],
            ))
            .await
            .map_err(store_error)?;
    if let Some(existing) = existing {
        let actor: serde_json::Value = serde_json::from_str(
            &existing
                .try_get::<String>("", "actor_principal")
                .map_err(store_error)?,
        )
        .map_err(store_error)?;
        if existing
            .try_get::<String>("", "command_digest")
            .map_err(store_error)?
            != command_digest
            || existing
                .try_get::<String>("", "actor_id")
                .map_err(store_error)?
                != command.context.actor_id.to_string()
            || actor != command.actor_principal
            || existing
                .try_get::<bool>("", "actor_can_manage_modules")
                .map_err(store_error)?
                != command.actor_can_manage_modules
        {
            return Err(ModuleGovernanceError::PublishRequestCreationConflict);
        }
        if required_column::<i64>(&existing, "receipt_count")? != 1
            || required_column::<String>(&existing, "slug")? != command.slug
            || required_column::<String>(&existing, "version")? != command.version
            || required_json_text(&existing, "requested_by_principal")? != command.actor_principal
            || (require_current
                && (required_column::<String>(&existing, "status")? != "draft"
                    || required_column::<i64>(&existing, "revision")? != 1))
        {
            return Err(ModuleGovernanceError::Store(
                "registry create receipt has invalid or ambiguous outcome".into(),
            ));
        }
        return Ok(true);
    }

    Ok(false)
}
