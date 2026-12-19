use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_media_ports::{
    MediaAdminPort, MediaReferenceAccess, MediaUsageSnapshot, OwnMediaImageChoice,
    require_media_reference_access,
};
use rustok_outbox_storage::idempotency;
use sea_orm::{ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter, TransactionTrait};
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::{
    DEFAULT_MAX_SIZE, MediaAssetReference, MediaAssetReferenceAdmission,
    MediaAssetReferenceAdmissionState, MediaAssetReferenceInput, MediaError, MediaImageDescriptor,
    MediaItem, MediaReconciliationReport, MediaService, MediaTranslationItem,
    PrepareUploadSessionInput, UpsertTranslationInput,
    entities::{asset, blob},
    lifecycle::{AssetState, BlobState},
};

pub use rustok_media_ports::{
    MEDIA_OWNER_STREAMING_UPLOAD_PATH, MediaAssetPorts, MediaAssetReadPort,
    MediaAssetReferenceListPage, MediaAssetReferenceListRequest, MediaAssetReferenceLookupRequest,
    MediaAssetReferenceLookupResult, MediaAssetWritePort, MediaOwnReadyImageProvider,
    MediaOwnReadyImageReadPort, MediaPublicImageReadPort, MediaReconciliationRequest,
    MediaUploadRequest, MediaUploadTarget, MediaUploadTransport,
};

const MAX_MEDIA_LIST_LIMIT: u64 = 100;
const MAX_MEDIA_RECONCILIATION_LIMIT: u64 = 1_000;
const PORT_UPLOAD_SESSION_TTL: std::time::Duration = std::time::Duration::from_secs(600);

#[async_trait]
impl MediaAdminPort for MediaService {
    async fn list(
        &self,
        tenant_id: Uuid,
        limit: u64,
        offset: u64,
        public_images_only: bool,
        filename_search: Option<&str>,
    ) -> Result<(Vec<MediaItem>, u64), PortError> {
        self.list_with_filters(
            tenant_id,
            limit,
            offset,
            public_images_only,
            filename_search,
        )
        .await
        .map_err(media_error_to_port_error)
    }

    async fn get(&self, tenant_id: Uuid, media_id: Uuid) -> Result<MediaItem, PortError> {
        self.get(tenant_id, media_id)
            .await
            .map_err(media_error_to_port_error)
    }

    async fn get_translations(
        &self,
        tenant_id: Uuid,
        media_id: Uuid,
    ) -> Result<Vec<MediaTranslationItem>, PortError> {
        self.get_translations(tenant_id, media_id)
            .await
            .map_err(media_error_to_port_error)
    }

    async fn upsert_translation(
        &self,
        tenant_id: Uuid,
        media_id: Uuid,
        input: UpsertTranslationInput,
    ) -> Result<MediaTranslationItem, PortError> {
        self.upsert_translation(tenant_id, media_id, input)
            .await
            .map_err(media_error_to_port_error)
    }

    async fn delete(&self, tenant_id: Uuid, media_id: Uuid) -> Result<(), PortError> {
        self.delete(tenant_id, media_id)
            .await
            .map_err(media_error_to_port_error)
    }

    async fn usage_snapshot(&self, tenant_id: Uuid) -> Result<MediaUsageSnapshot, PortError> {
        self.usage_snapshot(tenant_id)
            .await
            .map_err(media_error_to_port_error)
    }
}

#[async_trait]
impl MediaOwnReadyImageReadPort for MediaService {
    async fn list_own_ready_images(
        &self,
        context: PortContext,
    ) -> Result<Vec<OwnMediaImageChoice>, PortError> {
        let (tenant_id, actor_id, budget) = own_ready_image_scope(&context)?;
        tokio::time::timeout(budget, self.list_own_ready_images(tenant_id, actor_id))
            .await
            .map_err(|_| own_ready_image_timeout())?
            .map_err(media_error_to_port_error)
    }

    async fn get_own_ready_image(
        &self,
        context: PortContext,
        media_id: Uuid,
    ) -> Result<MediaItem, PortError> {
        let (tenant_id, actor_id, budget) = own_ready_image_scope(&context)?;
        if media_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_media_id",
                "media_id cannot be nil",
            ));
        }
        tokio::time::timeout(
            budget,
            self.get_own_ready_image(tenant_id, actor_id, media_id),
        )
        .await
        .map_err(|_| own_ready_image_timeout())?
        .map_err(media_error_to_port_error)
    }
}

fn own_ready_image_scope(
    context: &PortContext,
) -> Result<(Uuid, Uuid, std::time::Duration), PortError> {
    require_media_read_policy(context)?;
    let tenant_id = parse_tenant_id(context)?;
    let actor_id = match context.actor.kind {
        PortActorKind::User => Uuid::parse_str(&context.actor.id)
            .ok()
            .filter(|id| !id.is_nil()),
        PortActorKind::Service | PortActorKind::System => None,
    }
    .ok_or_else(|| {
        PortError::forbidden(
            "media.own_image_user_required",
            "Own image selection requires a verified user",
        )
    })?;
    let budget =
        std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default().min(2_000));
    Ok((tenant_id, actor_id, budget))
}

fn own_ready_image_timeout() -> PortError {
    PortError::timeout("media.own_image_timeout", "Own image lookup timed out")
}

#[async_trait]
impl MediaAssetReadPort for MediaService {
    async fn get_asset(
        &self,
        context: PortContext,
        media_id: Uuid,
    ) -> Result<MediaItem, PortError> {
        if media_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_media_id",
                "media_id cannot be nil",
            ));
        }
        require_media_read_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        self.get(tenant_id, media_id)
            .await
            .map_err(media_error_to_port_error)
    }

    async fn get_asset_reference_admission(
        &self,
        context: PortContext,
        media_id: Uuid,
    ) -> Result<MediaAssetReferenceAdmission, PortError> {
        if media_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_media_id",
                "media_id cannot be nil",
            ));
        }
        require_media_read_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        let asset = asset::Entity::find_by_id(media_id)
            .filter(asset::Column::TenantId.eq(tenant_id))
            .one(self.database())
            .await
            .map_err(MediaError::from)
            .map_err(media_error_to_port_error)?
            .ok_or_else(|| PortError::not_found("media.not_found", "media asset not found"))?;

        let active_blob = match asset.active_blob_id {
            Some(active_blob_id) => Some(
                blob::Entity::find_by_id(active_blob_id)
                    .filter(blob::Column::TenantId.eq(tenant_id))
                    .filter(blob::Column::AssetId.eq(media_id))
                    .one(self.database())
                    .await
                    .map_err(MediaError::from)
                    .map_err(media_error_to_port_error)?
                    .ok_or_else(|| {
                        PortError::invariant_violation(
                            "media.active_blob_missing",
                            "active media asset references a missing blob",
                        )
                    })?,
            ),
            None => None,
        };

        let state = media_asset_reference_admission_state(
            asset.lifecycle_state.as_str(),
            active_blob.as_ref().map(|blob| blob.state.as_str()),
        )?;

        Ok(MediaAssetReferenceAdmission {
            media_id,
            tenant_id: asset.tenant_id,
            state,
        })
    }

    async fn list_asset_references(
        &self,
        context: PortContext,
        request: MediaAssetReferenceListRequest,
    ) -> Result<MediaAssetReferenceListPage, PortError> {
        require_media_read_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        require_media_reference_access(
            &context,
            &request.owner_module,
            MediaReferenceAccess::Read,
        )?;
        validate_asset_reference_list_request(&request)?;
        self.list_asset_references_page(tenant_id, request)
            .await
            .map_err(media_error_to_port_error)
    }

    async fn lookup_asset_references(
        &self,
        context: PortContext,
        request: MediaAssetReferenceLookupRequest,
    ) -> Result<MediaAssetReferenceLookupResult, PortError> {
        require_media_read_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        require_media_reference_access(
            &context,
            &request.owner_module,
            MediaReferenceAccess::Read,
        )?;
        validate_asset_reference_lookup_request(&request)?;
        self.lookup_asset_references_exact(tenant_id, request)
            .await
            .map_err(media_error_to_port_error)
    }

    async fn list_assets(
        &self,
        context: PortContext,
        limit: u64,
        offset: u64,
    ) -> Result<(Vec<MediaItem>, u64), PortError> {
        require_media_read_policy(&context)?;
        validate_media_list_limit(limit)?;
        let tenant_id = parse_tenant_id(&context)?;
        self.list(tenant_id, limit, offset)
            .await
            .map_err(media_error_to_port_error)
    }

    async fn get_image_descriptor(
        &self,
        context: PortContext,
        media_id: Uuid,
        alt: Option<String>,
    ) -> Result<Option<MediaImageDescriptor>, PortError> {
        if media_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_media_id",
                "media_id cannot be nil",
            ));
        }
        require_media_read_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        let item = self
            .get(tenant_id, media_id)
            .await
            .map_err(media_error_to_port_error)?;
        Ok(MediaImageDescriptor::from_media_item(&item, alt))
    }

    async fn get_translations(
        &self,
        context: PortContext,
        media_id: Uuid,
    ) -> Result<Vec<MediaTranslationItem>, PortError> {
        if media_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_media_id",
                "media_id cannot be nil",
            ));
        }
        require_media_read_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        self.get_translations(tenant_id, media_id)
            .await
            .map_err(media_error_to_port_error)
    }
}

#[async_trait]
impl MediaAssetWritePort for MediaService {
    async fn prepare_upload(
        &self,
        context: PortContext,
        request: MediaUploadRequest,
    ) -> Result<MediaUploadTarget, PortError> {
        require_media_write_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        validate_upload_request(&request)?;
        let actor_id = upload_actor_id(&context)?;
        let lease = match admit_write(
            self,
            &context,
            tenant_id,
            "prepare_upload",
            &serde_json::json!({ "actor": &context.actor, "request": &request }),
        )
        .await?
        {
            WriteAdmission::Run(lease) => lease,
            WriteAdmission::Replay(value) => {
                let target: MediaUploadTarget = decode_replay(value)?;
                if target.transport == MediaUploadTransport::PresignedObjectStore {
                    let session_id = target.session_id.ok_or_else(|| {
                        PortError::invariant_violation(
                            "media.upload_receipt_invalid",
                            "presigned receipt has no session ID",
                        )
                    })?;
                    let session = self
                        .require_upload_session_actor(tenant_id, session_id, actor_id)
                        .await
                        .map_err(media_error_to_port_error)?;
                    let expires_at = target.expires_at.ok_or_else(|| {
                        PortError::invariant_violation(
                            "media.upload_receipt_invalid",
                            "presigned receipt has no expiry",
                        )
                    })?;
                    let now = chrono::Utc::now();
                    if expires_at <= now || session.expires_at.with_timezone(&chrono::Utc) <= now {
                        return Err(media_error_to_port_error(MediaError::UploadSessionExpired(
                            session_id,
                        )));
                    }
                    self.validate_pending_upload_session(&session)
                        .map_err(media_error_to_port_error)?;
                }
                return Ok(target);
            }
            WriteAdmission::ReplayError(error) => return Err(error),
        };

        let result = if self.supports_presigned_upload() {
            // The RPC deadline governs this control call, not the subsequent
            // binary upload. Media owns a bounded session lifetime.
            let prepared = self
                .prepare_upload_session_with_id(
                    lease.operation_id,
                    PrepareUploadSessionInput {
                        tenant_id,
                        owner_module: request.owner_module,
                        actor_id,
                        original_name: request.original_name,
                        content_type: request.content_type,
                        content_length: request.content_length,
                        expires_in: PORT_UPLOAD_SESSION_TTL,
                    },
                )
                .await
                .map_err(media_error_to_port_error);
            prepared.map(|prepared| MediaUploadTarget {
                transport: MediaUploadTransport::PresignedObjectStore,
                endpoint: prepared.endpoint,
                session_id: Some(prepared.id),
                expires_at: Some(prepared.expires_at),
            })
        } else {
            Ok(MediaUploadTarget {
                transport: MediaUploadTransport::OwnerStreamingRest,
                endpoint: MEDIA_OWNER_STREAMING_UPLOAD_PATH.to_string(),
                session_id: None,
                expires_at: None,
            })
        };
        finish_lifecycle(self, lease, result).await
    }

    async fn complete_upload(
        &self,
        context: PortContext,
        session_id: Uuid,
    ) -> Result<MediaItem, PortError> {
        if session_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_session_id",
                "session_id cannot be nil",
            ));
        }
        require_media_write_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        let actor_id = upload_actor_id(&context)?;
        // Authorize before consulting receipts, including historical successful
        // receipts produced before the ownership check was introduced.
        self.require_upload_session_actor(tenant_id, session_id, actor_id)
            .await
            .map_err(media_error_to_port_error)?;
        let lease = match admit_write(
            self,
            &context,
            tenant_id,
            "complete_upload",
            &serde_json::json!({ "actor": &context.actor, "session_id": session_id }),
        )
        .await?
        {
            WriteAdmission::Run(lease) => lease,
            WriteAdmission::Replay(value) => return decode_replay(value),
            WriteAdmission::ReplayError(error) => return Err(error),
        };
        let result = self
            .complete_upload_session_for_actor(tenant_id, session_id, actor_id)
            .await
            .map_err(media_error_to_port_error);
        finish_lifecycle(self, lease, result).await
    }

    async fn delete_asset(&self, context: PortContext, media_id: Uuid) -> Result<(), PortError> {
        if media_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_media_id",
                "media_id cannot be nil",
            ));
        }
        require_media_write_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        let lease = match admit_write(
            self,
            &context,
            tenant_id,
            "delete_asset",
            &serde_json::json!({ "actor": &context.actor, "media_id": media_id }),
        )
        .await?
        {
            WriteAdmission::Run(lease) => lease,
            WriteAdmission::Replay(value) => return decode_replay(value),
            WriteAdmission::ReplayError(error) => return Err(error),
        };
        let result = self
            .delete(tenant_id, media_id)
            .await
            .map_err(media_error_to_port_error);
        finish_lifecycle(self, lease, result).await
    }

    async fn retain_asset_reference(
        &self,
        context: PortContext,
        media_id: Uuid,
        input: MediaAssetReferenceInput,
    ) -> Result<MediaAssetReference, PortError> {
        if media_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_media_id",
                "media_id cannot be nil",
            ));
        }
        require_media_write_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        require_media_reference_access(
            &context,
            &input.owner_module,
            MediaReferenceAccess::Retain,
        )?;
        validate_asset_reference_input(&input)?;
        let lease = match admit_write(
            self,
            &context,
            tenant_id,
            "retain_asset_reference",
            &serde_json::json!({
                "actor": &context.actor,
                "media_id": media_id,
                "input": &input
            }),
        )
        .await?
        {
            WriteAdmission::Run(lease) => lease,
            WriteAdmission::Replay(value) => return decode_replay(value),
            WriteAdmission::ReplayError(error) => return Err(error),
        };
        let transaction = begin_write(self, lease).await?;
        let result = self
            .retain_asset_reference_on(&transaction, tenant_id, media_id, input)
            .await
            .map_err(media_error_to_port_error);
        finish_write(self, transaction, lease, result).await
    }

    async fn release_asset_reference(
        &self,
        context: PortContext,
        media_id: Uuid,
        input: MediaAssetReferenceInput,
    ) -> Result<(), PortError> {
        if media_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_media_id",
                "media_id cannot be nil",
            ));
        }
        require_media_write_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        require_media_reference_access(
            &context,
            &input.owner_module,
            MediaReferenceAccess::Release,
        )?;
        validate_asset_reference_input(&input)?;
        let lease = match admit_write(
            self,
            &context,
            tenant_id,
            "release_asset_reference",
            &serde_json::json!({
                "actor": &context.actor,
                "media_id": media_id,
                "input": &input
            }),
        )
        .await?
        {
            WriteAdmission::Run(lease) => lease,
            WriteAdmission::Replay(value) => return decode_replay(value),
            WriteAdmission::ReplayError(error) => return Err(error),
        };
        let transaction = begin_write(self, lease).await?;
        let result = self
            .release_asset_reference_on(&transaction, tenant_id, media_id, input)
            .await
            .map_err(media_error_to_port_error);
        finish_write(self, transaction, lease, result).await
    }

    async fn upsert_translation(
        &self,
        context: PortContext,
        media_id: Uuid,
        input: UpsertTranslationInput,
    ) -> Result<MediaTranslationItem, PortError> {
        if media_id.is_nil() {
            return Err(PortError::validation(
                "media.nil_media_id",
                "media_id cannot be nil",
            ));
        }
        require_media_write_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        let lease = match admit_write(
            self,
            &context,
            tenant_id,
            "upsert_translation",
            &serde_json::json!({ "actor": &context.actor, "media_id": media_id, "input": &input }),
        )
        .await?
        {
            WriteAdmission::Run(lease) => lease,
            WriteAdmission::Replay(value) => return decode_replay(value),
            WriteAdmission::ReplayError(error) => return Err(error),
        };
        let transaction = begin_write(self, lease).await?;
        let result = self
            .upsert_translation_on(&transaction, tenant_id, media_id, input)
            .await
            .map_err(media_error_to_port_error);
        finish_write(self, transaction, lease, result).await
    }

    async fn reconcile_storage(
        &self,
        context: PortContext,
        request: MediaReconciliationRequest,
    ) -> Result<MediaReconciliationReport, PortError> {
        require_media_write_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        validate_reconciliation_request(&request)?;
        let lease = match admit_write(
            self,
            &context,
            tenant_id,
            "reconcile_storage",
            &serde_json::json!({ "actor": &context.actor, "request": &request }),
        )
        .await?
        {
            WriteAdmission::Run(lease) => lease,
            WriteAdmission::Replay(value) => return decode_replay(value),
            WriteAdmission::ReplayError(error) => return Err(error),
        };
        let result = self
            .reconcile_storage(tenant_id, request.limit)
            .await
            .map_err(media_error_to_port_error);
        finish_lifecycle(self, lease, result).await
    }
}

enum WriteAdmission {
    Run(idempotency::Lease),
    Replay(serde_json::Value),
    ReplayError(PortError),
}

async fn admit_write<T: Serialize>(
    service: &MediaService,
    context: &PortContext,
    tenant_id: Uuid,
    operation: &str,
    request: &T,
) -> Result<WriteAdmission, PortError> {
    let key = context.idempotency_key.as_deref().unwrap_or_default();
    match idempotency::admit(
        service.database(),
        idempotency::OwnerOperationScope::Tenant(tenant_id),
        "media",
        key,
        operation,
        request,
    )
    .await?
    {
        idempotency::Admission::Run(lease) => Ok(WriteAdmission::Run(lease)),
        idempotency::Admission::Replay(value) => Ok(WriteAdmission::Replay(value)),
        idempotency::Admission::ReplayError(error) => Ok(WriteAdmission::ReplayError(error)),
    }
}

async fn begin_write(
    service: &MediaService,
    lease: idempotency::Lease,
) -> Result<DatabaseTransaction, PortError> {
    let transaction = service
        .database()
        .begin()
        .await
        .map_err(receipt_database_error)?;
    idempotency::lock_current(&transaction, lease).await?;
    Ok(transaction)
}

async fn finish_write<T: Serialize>(
    service: &MediaService,
    transaction: DatabaseTransaction,
    lease: idempotency::Lease,
    result: Result<T, PortError>,
) -> Result<T, PortError> {
    let result = match result {
        Ok(value) => idempotency::complete(&transaction, lease, &value)
            .await
            .map(|()| value),
        Err(error) => Err(error),
    };
    match result {
        Ok(value) => {
            transaction.commit().await.map_err(receipt_database_error)?;
            Ok(value)
        }
        Err(error) => {
            transaction
                .rollback()
                .await
                .map_err(receipt_database_error)?;
            settle_failure(service, lease, &error).await?;
            Err(error)
        }
    }
}

// Upload, deletion and reconciliation span object storage. Their owner
// state machines persist checkpoints and resume independently of a SQL receipt.
async fn finish_lifecycle<T: Serialize>(
    service: &MediaService,
    lease: idempotency::Lease,
    result: Result<T, PortError>,
) -> Result<T, PortError> {
    match result {
        Ok(value) => {
            let transaction = begin_write(service, lease).await?;
            if let Err(error) = idempotency::complete(&transaction, lease, &value).await {
                // The owner checkpoint may already be committed. Release only
                // after rolling back the failed receipt transaction, and never
                // record a terminal operation failure for a successful mutation.
                transaction
                    .rollback()
                    .await
                    .map_err(receipt_database_error)?;
                if error.retryable {
                    idempotency::release_retryable(service.database(), lease, &error).await?;
                }
                return Err(error);
            }
            transaction.commit().await.map_err(receipt_database_error)?;
            Ok(value)
        }
        Err(error) => {
            settle_failure(service, lease, &error).await?;
            Err(error)
        }
    }
}

async fn settle_failure(
    service: &MediaService,
    lease: idempotency::Lease,
    error: &PortError,
) -> Result<(), PortError> {
    if error.retryable {
        idempotency::release_retryable(service.database(), lease, error).await
    } else {
        idempotency::fail(service.database(), lease, error).await
    }
}

fn receipt_database_error(error: sea_orm::DbErr) -> PortError {
    media_error_to_port_error(MediaError::Db(error))
}

fn decode_replay<T: DeserializeOwned>(value: serde_json::Value) -> Result<T, PortError> {
    serde_json::from_value(value).map_err(|error| {
        PortError::invariant_violation("outbox.operation_receipt_corrupt", error.to_string())
    })
}

fn media_asset_reference_admission_state(
    asset_state: &str,
    active_blob_state: Option<&str>,
) -> Result<MediaAssetReferenceAdmissionState, PortError> {
    match asset_state {
        state if state == AssetState::Active.as_str() => match active_blob_state {
            Some(state) if state == BlobState::Ready.as_str() => {
                Ok(MediaAssetReferenceAdmissionState::Admitted)
            }
            Some(_) | None => Ok(MediaAssetReferenceAdmissionState::NotReady),
        },
        state if state == AssetState::DeletePending.as_str() => {
            Ok(MediaAssetReferenceAdmissionState::DeletePending)
        }
        state if state == AssetState::Deleted.as_str() => {
            Ok(MediaAssetReferenceAdmissionState::Deleted)
        }
        state if state == AssetState::Failed.as_str() => {
            Ok(MediaAssetReferenceAdmissionState::Failed)
        }
        other => Err(PortError::invariant_violation(
            "media.lifecycle_state_invalid",
            format!("unknown media asset lifecycle state: {other}"),
        )),
    }
}

fn validate_asset_reference_list_request(
    request: &MediaAssetReferenceListRequest,
) -> Result<(), PortError> {
    if !(1..=MAX_MEDIA_RECONCILIATION_LIMIT).contains(&request.limit) {
        return Err(PortError::validation(
            "media.asset_reference_list_limit_invalid",
            format!(
                "media asset reference list limit must be between 1 and {MAX_MEDIA_RECONCILIATION_LIMIT}"
            ),
        ));
    }
    if request
        .after_reference_id
        .is_some_and(|reference_id| reference_id.is_nil())
    {
        return Err(PortError::validation(
            "media.asset_reference_list_cursor_invalid",
            "media asset reference list cursor must be a non-nil UUID",
        ));
    }
    Ok(())
}

fn validate_asset_reference_lookup_request(
    request: &MediaAssetReferenceLookupRequest,
) -> Result<(), PortError> {
    if request.reference_ids.is_empty() {
        return Err(PortError::validation(
            "media.asset_reference_lookup_ids_empty",
            "media asset reference lookup requires at least one reference ID",
        ));
    }
    if request.reference_ids.len() > MAX_MEDIA_RECONCILIATION_LIMIT as usize {
        return Err(PortError::validation(
            "media.asset_reference_lookup_ids_too_large",
            format!(
                "media asset reference lookup is limited to {MAX_MEDIA_RECONCILIATION_LIMIT} reference IDs"
            ),
        ));
    }
    let mut seen = std::collections::HashSet::with_capacity(request.reference_ids.len());
    for reference_id in &request.reference_ids {
        if reference_id.is_nil() {
            return Err(PortError::validation(
                "media.asset_reference_lookup_id_invalid",
                "media asset reference lookup IDs must be non-nil UUIDs",
            ));
        }
        if !seen.insert(*reference_id) {
            return Err(PortError::validation(
                "media.asset_reference_lookup_duplicate_id",
                "media asset reference lookup IDs must be unique",
            ));
        }
    }
    Ok(())
}

fn validate_media_list_limit(limit: u64) -> Result<(), PortError> {
    if !(1..=MAX_MEDIA_LIST_LIMIT).contains(&limit) {
        return Err(PortError::validation(
            "media.list_limit_invalid",
            format!("media list limit must be between 1 and {MAX_MEDIA_LIST_LIMIT}"),
        ));
    }
    Ok(())
}

fn require_media_read_policy(context: &PortContext) -> Result<(), PortError> {
    context.require_policy(PortCallPolicy::read())
}

fn require_media_write_policy(context: &PortContext) -> Result<(), PortError> {
    context.require_policy(PortCallPolicy::write())
}

// Only a trusted User actor represents a user-table identity. Service and
// system actors use the tenant-scoped, non-user upload lane.
fn upload_actor_id(context: &PortContext) -> Result<Option<Uuid>, PortError> {
    match context.actor.kind {
        PortActorKind::User => Uuid::parse_str(&context.actor.id)
            .ok()
            .filter(|id| !id.is_nil())
            .map(Some)
            .ok_or_else(|| {
                PortError::validation(
                    "media.invalid_upload_actor",
                    "upload user actor must be a non-nil UUID",
                )
            }),
        PortActorKind::Service | PortActorKind::System => Ok(None),
    }
}

fn validate_upload_request(request: &MediaUploadRequest) -> Result<(), PortError> {
    if request.original_name.trim().is_empty() {
        return Err(PortError::validation(
            "media.upload_name_empty",
            "media upload request requires an original file name",
        ));
    }
    if request.content_type.trim().is_empty() {
        return Err(PortError::validation(
            "media.upload_content_type_empty",
            "media upload request requires a declared content type",
        ));
    }
    if request.content_length == Some(0) {
        return Err(PortError::validation(
            "media.upload_content_empty",
            "media upload request must not declare an empty body",
        ));
    }
    if request
        .content_length
        .is_some_and(|size| size > DEFAULT_MAX_SIZE)
    {
        return Err(PortError::validation(
            "media.upload_content_too_large",
            format!("media upload content exceeds the {DEFAULT_MAX_SIZE}-byte limit"),
        ));
    }
    // Both transports must admit the same metadata before writing a receipt.
    crate::service::normalize_upload_content_type(&request.content_type)
        .map_err(media_error_to_port_error)?;
    crate::service::normalize_owner_module(request.owner_module.as_deref())
        .map_err(media_error_to_port_error)?;
    Ok(())
}

fn validate_asset_reference_input(input: &MediaAssetReferenceInput) -> Result<(), PortError> {
    if input.reference_id.is_nil() {
        return Err(PortError::validation(
            "media.invalid_asset_reference_id",
            "media asset reference_id must be a non-nil UUID",
        ));
    }
    Ok(())
}

fn validate_reconciliation_request(request: &MediaReconciliationRequest) -> Result<(), PortError> {
    if !(1..=MAX_MEDIA_RECONCILIATION_LIMIT).contains(&request.limit) {
        return Err(PortError::validation(
            "media.reconciliation_limit_invalid",
            format!(
                "media reconciliation limit must be between 1 and {MAX_MEDIA_RECONCILIATION_LIMIT}"
            ),
        ));
    }
    Ok(())
}

fn parse_tenant_id(context: &PortContext) -> Result<Uuid, PortError> {
    let tenant_id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
        PortError::validation(
            "media.invalid_tenant_id",
            "media port context must carry a UUID tenant_id",
        )
    })?;
    if tenant_id.is_nil() {
        return Err(PortError::validation(
            "media.nil_tenant_id",
            "media port context tenant_id cannot be nil",
        ));
    }
    Ok(tenant_id)
}

pub(crate) fn media_error_to_port_error(error: MediaError) -> PortError {
    match error {
        MediaError::OwnerOperation(error) => error,
        MediaError::NotFound(id) => PortError::new(
            PortErrorKind::NotFound,
            "media.not_found",
            format!("media asset not found: {id}"),
            false,
        ),
        MediaError::Forbidden => PortError::new(
            PortErrorKind::Forbidden,
            "media.forbidden",
            "media access denied",
            false,
        ),
        MediaError::UnsupportedMimeType(content_type) => PortError::validation(
            "media.unsupported_mime_type",
            format!("unsupported media type: {content_type}"),
        ),
        MediaError::InvalidMediaContent { declared, reason } => PortError::validation(
            "media.invalid_content",
            format!("media content does not match declared type {declared}: {reason}"),
        ),
        MediaError::FileTooLarge { size, max } => PortError::validation(
            "media.file_too_large",
            format!("file too large: {size} bytes; max {max} bytes"),
        ),
        MediaError::InvalidFilenameSearch => PortError::validation(
            "media.invalid_filename_search",
            MediaError::InvalidFilenameSearch.to_string(),
        ),
        MediaError::InvalidLocale(locale) => {
            PortError::validation("media.invalid_locale", format!("invalid locale: {locale}"))
        }
        MediaError::InvalidTranslationRevision(revision) => PortError::validation(
            "media.invalid_translation_revision",
            format!("invalid media translation revision: {revision}"),
        ),
        MediaError::TranslationSourceNotFound { media_id, locale } => PortError::not_found(
            "media.translation_source_not_found",
            format!("exact source translation {locale} was not found for media {media_id}"),
        ),
        MediaError::TranslationRevisionConflict { media_id, locale } => PortError::conflict(
            "media.translation_revision_conflict",
            format!("translation revision conflict for media {media_id} locale {locale}"),
        ),
        MediaError::ResourceRevisionConflict { media_id } => PortError::conflict(
            "media.resource_revision_conflict",
            format!("resource revision conflict for media {media_id}"),
        ),
        MediaError::TranslationRevisionExhausted { .. } => PortError::invariant_violation(
            "media.translation_revision_exhausted",
            "media translation revision is exhausted",
        ),
        MediaError::InvalidRenditionPurpose(purpose) => PortError::validation(
            "media.invalid_rendition_purpose",
            format!("invalid rendition purpose: {purpose}"),
        ),
        MediaError::InvalidOwnerModule(module) => PortError::validation(
            "media.invalid_owner_module",
            format!("invalid owner module: {module}"),
        ),
        MediaError::AssetReferenceNotAdmissible(id) => PortError::conflict(
            "media.asset_reference_not_admissible",
            format!("media asset {id} is not currently admissible for an owner reference"),
        ),
        MediaError::AssetReferenced(id) => PortError::conflict(
            "media.asset_referenced",
            format!("media asset {id} is still retained by an owner reference"),
        ),
        MediaError::NilTenantId => {
            PortError::validation("media.nil_tenant_id", "media tenant_id cannot be nil")
        }
        MediaError::InvalidAssetReferenceId => PortError::validation(
            "media.invalid_asset_reference_id",
            "media asset reference_id must be a non-nil UUID",
        ),
        MediaError::AssetReferenceConflict(id) => PortError::conflict(
            "media.asset_reference_conflict",
            format!("media asset reference identity {id} is already bound elsewhere"),
        ),
        // A live or replaced claim is a temporary conflict. Recording it
        // as a terminal receipt would prevent the same command from resuming.
        MediaError::RenditionInProgress(id) => PortError::new(
            PortErrorKind::Conflict,
            "media.rendition_in_progress",
            format!("media operation is already being processed: {id}"),
            true,
        ),
        MediaError::UploadSessionExpired(id) => PortError::conflict(
            "media.upload_session_expired",
            format!("upload session has expired: {id}"),
        ),
        MediaError::PresignedUploadUnavailable => PortError::unavailable(
            "media.presigned_upload_unavailable",
            "presigned upload is unavailable for the configured storage backend",
        ),
        MediaError::ImageProcessing(source) => {
            if source.is_operational() {
                tracing::warn!(error = %source, "Media image processing unavailable");
                if matches!(source, crate::image::ImageProcessingError::Timeout) {
                    PortError::timeout("media.image_timeout", "Media image processing timed out")
                } else {
                    PortError::unavailable(
                        "media.image_unavailable",
                        "Media image processing is temporarily unavailable",
                    )
                }
            } else {
                PortError::validation("media.image_processing", source.to_string())
            }
        }
        MediaError::Json(source) => {
            tracing::error!(error = %source, "Media JSON encoding failed");
            PortError::unavailable("media.json_encoding", "Media is temporarily unavailable")
        }
        MediaError::Storage(source) => {
            tracing::warn!(error = %source, "Media storage operation failed");
            PortError::unavailable("media.storage", "Media storage is temporarily unavailable")
        }
        MediaError::StorageKey(source) => {
            tracing::error!(error = %source, "Media storage identity is invalid");
            PortError::unavailable(
                "media.storage_key",
                "Media storage is temporarily unavailable",
            )
        }
        MediaError::Db(source) => {
            tracing::warn!(error = %source, "Media database operation failed");
            PortError::unavailable(
                "media.database",
                "Media database is temporarily unavailable",
            )
        }
        MediaError::MissingStorageRuntime => {
            PortError::unavailable("media.storage_runtime", "media storage runtime is missing")
        }
    }
}

mod localized_import;
pub use localized_import::LocalizedMediaImportFactory;
pub(crate) use localized_import::make_localized_import;

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use uuid::Uuid;

    use super::{
        MEDIA_OWNER_STREAMING_UPLOAD_PATH, MediaAssetReferenceAdmissionState,
        MediaReconciliationRequest, MediaUploadRequest, MediaUploadTransport,
        media_asset_reference_admission_state, media_error_to_port_error, parse_tenant_id,
        require_media_read_policy, require_media_write_policy, validate_reconciliation_request,
        validate_upload_request,
    };
    use crate::MediaError;

    fn context(tenant_id: impl Into<String>) -> PortContext {
        PortContext::new(
            tenant_id,
            PortActor::service("media-port-test"),
            "en",
            "corr-1",
        )
        .with_deadline(Duration::from_secs(1))
    }

    #[test]
    fn reference_admission_requires_active_ready_blob() {
        assert_eq!(
            media_asset_reference_admission_state("active", Some("ready"))
                .expect("active ready asset should be admissible"),
            MediaAssetReferenceAdmissionState::Admitted
        );
        assert_eq!(
            media_asset_reference_admission_state("active", Some("pending"))
                .expect("pending blob should be rejected"),
            MediaAssetReferenceAdmissionState::NotReady
        );
        assert_eq!(
            media_asset_reference_admission_state("active", None)
                .expect("missing active blob should be not-ready"),
            MediaAssetReferenceAdmissionState::NotReady
        );
    }

    #[test]
    fn reference_admission_fails_closed_for_terminal_asset_states() {
        assert_eq!(
            media_asset_reference_admission_state("delete_pending", Some("ready"))
                .expect("delete-pending asset should map"),
            MediaAssetReferenceAdmissionState::DeletePending
        );
        assert_eq!(
            media_asset_reference_admission_state("deleted", Some("ready"))
                .expect("deleted asset should map"),
            MediaAssetReferenceAdmissionState::Deleted
        );
        assert_eq!(
            media_asset_reference_admission_state("failed", Some("ready"))
                .expect("failed asset should map"),
            MediaAssetReferenceAdmissionState::Failed
        );
        let error = media_asset_reference_admission_state("unknown", Some("ready"))
            .expect_err("unknown lifecycle must fail closed");
        assert_eq!(error.kind, PortErrorKind::InvariantViolation);
    }

    #[test]
    fn require_media_read_policy_requires_deadline_but_not_idempotency() {
        let without_deadline = PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::service("media-port-test"),
            "en",
            "corr-1",
        );

        let error = require_media_read_policy(&without_deadline)
            .expect_err("read port calls must carry a deadline");
        assert_eq!(error.kind, PortErrorKind::Timeout);
        assert_eq!(error.code, "port.deadline_required");

        assert!(require_media_read_policy(&context(Uuid::new_v4().to_string())).is_ok());
    }

    #[test]
    fn require_media_write_policy_requires_deadline_and_idempotency_key() {
        let without_write_metadata = context(Uuid::new_v4().to_string());
        let error = require_media_write_policy(&without_write_metadata)
            .expect_err("write port calls require an idempotency key");
        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, "port.idempotency_key_required");

        let write_context = without_write_metadata.with_idempotency_key("media-write-1");
        assert!(require_media_write_policy(&write_context).is_ok());
    }

    #[test]
    fn upload_control_validation_keeps_blobs_out_of_the_port_contract() {
        let target = MediaUploadTransport::OwnerStreamingRest;
        assert_eq!(target, MediaUploadTransport::OwnerStreamingRest);
        assert_eq!(MEDIA_OWNER_STREAMING_UPLOAD_PATH, "/api/media");

        assert!(
            validate_upload_request(&MediaUploadRequest {
                original_name: "hero.webp".to_string(),
                content_type: "image/webp".to_string(),
                content_length: Some(1024),
                owner_module: None,
            })
            .is_ok()
        );

        let error = validate_upload_request(&MediaUploadRequest {
            original_name: " ".to_string(),
            content_type: "image/webp".to_string(),
            content_length: None,
            owner_module: None,
        })
        .expect_err("empty file name must fail before transport selection");
        assert_eq!(error.code, "media.upload_name_empty");
    }

    #[test]
    fn reconciliation_control_validation_bounds_tenant_scoped_work() {
        assert!(
            validate_reconciliation_request(&MediaReconciliationRequest { limit: 100 }).is_ok()
        );
        let error = validate_reconciliation_request(&MediaReconciliationRequest { limit: 0 })
            .expect_err("zero cleanup limit must fail");
        assert_eq!(error.code, "media.reconciliation_limit_invalid");
    }

    #[test]
    fn parse_tenant_id_accepts_uuid_context_values() {
        let tenant_id = Uuid::new_v4();

        assert_eq!(
            parse_tenant_id(&context(tenant_id.to_string())).expect("tenant UUID should parse"),
            tenant_id
        );
    }

    #[test]
    fn parse_tenant_id_rejects_non_uuid_context_values_as_validation_errors() {
        let error = parse_tenant_id(&context("tenant-slug")).expect_err("tenant slug must fail");

        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, "media.invalid_tenant_id");
        assert!(!error.retryable);
    }

    #[test]
    fn parse_tenant_id_rejects_nil_uuid() {
        let error =
            parse_tenant_id(&context(Uuid::nil().to_string())).expect_err("nil tenant must fail");

        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, "media.nil_tenant_id");
        assert!(!error.retryable);
    }

    #[test]
    fn media_error_to_port_error_preserves_not_found_and_forbidden_semantics() {
        let id = Uuid::new_v4();
        let not_found = media_error_to_port_error(MediaError::NotFound(id));
        let forbidden = media_error_to_port_error(MediaError::Forbidden);

        assert_eq!(not_found.kind, PortErrorKind::NotFound);
        assert_eq!(not_found.code, "media.not_found");
        assert!(!not_found.retryable);
        assert!(not_found.message.contains(&id.to_string()));

        assert_eq!(forbidden.kind, PortErrorKind::Forbidden);
        assert_eq!(forbidden.code, "media.forbidden");
        assert!(!forbidden.retryable);
    }

    #[test]
    fn media_error_to_port_error_maps_policy_errors_to_non_retryable_validation() {
        let unsupported =
            media_error_to_port_error(MediaError::UnsupportedMimeType("text/html".to_string()));
        let oversized = media_error_to_port_error(MediaError::FileTooLarge { size: 12, max: 10 });
        let invalid_locale =
            media_error_to_port_error(MediaError::InvalidLocale("bad/locale".to_string()));

        for error in [unsupported, oversized, invalid_locale] {
            assert_eq!(error.kind, PortErrorKind::Validation);
            assert!(error.code.starts_with("media."));
            assert!(!error.retryable);
        }
    }

    #[test]
    fn media_processing_conflict_is_retryable_but_expiry_is_terminal() {
        let id = Uuid::new_v4();
        let active = media_error_to_port_error(MediaError::RenditionInProgress(id));
        assert_eq!(active.kind, PortErrorKind::Conflict);
        assert_eq!(active.code, "media.rendition_in_progress");
        assert!(active.retryable);
        let expired = media_error_to_port_error(MediaError::UploadSessionExpired(id));
        assert_eq!(expired.kind, PortErrorKind::Conflict);
        assert!(!expired.retryable);
    }

    #[test]
    fn image_processing_operational_errors_are_retryable_and_hide_diagnostics() {
        use crate::image::ImageProcessingError;

        let timeout =
            media_error_to_port_error(MediaError::ImageProcessing(ImageProcessingError::Timeout));
        assert_eq!(timeout.kind, PortErrorKind::Timeout);
        assert_eq!(timeout.code, "media.image_timeout");
        assert!(timeout.retryable);
        for source in [
            ImageProcessingError::WorkerClosed,
            ImageProcessingError::WorkerJoin("private worker diagnostic".into()),
            ImageProcessingError::Encoder("private encoder diagnostic".into()),
            ImageProcessingError::RecipeEncoding("private recipe diagnostic".into()),
            ImageProcessingError::InvalidLimits("private limits diagnostic".into()),
        ] {
            let error = media_error_to_port_error(MediaError::ImageProcessing(source));
            assert_eq!(error.kind, PortErrorKind::Unavailable);
            assert_eq!(error.code, "media.image_unavailable");
            assert!(error.retryable);
            assert!(!error.message.contains("private"));
        }

        let error = media_error_to_port_error(MediaError::ImageProcessing(
            ImageProcessingError::InvalidRecipe("crop outside image".into()),
        ));
        assert_eq!(error.kind, PortErrorKind::Validation);
        assert!(!error.retryable);
    }

    #[test]
    fn media_error_to_port_error_marks_storage_and_database_failures_retryable() {
        let storage =
            media_error_to_port_error(MediaError::Storage(object_store::Error::Generic {
                store: "test",
                source: Box::new(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout")),
            }));
        let database = media_error_to_port_error(MediaError::Db(sea_orm::DbErr::Conn(
            sea_orm::RuntimeErr::Internal("database unavailable".to_string()),
        )));

        assert_eq!(storage.kind, PortErrorKind::Unavailable);
        assert_eq!(storage.code, "media.storage");
        assert!(storage.retryable);

        assert_eq!(database.kind, PortErrorKind::Unavailable);
        assert_eq!(database.code, "media.database");
        assert!(database.retryable);
        // The shared PortError constructor owns technical message sanitization.
        assert_eq!(
            storage.message,
            "the requested capability is temporarily unavailable"
        );
        assert_eq!(database.message, storage.message);
    }
}
