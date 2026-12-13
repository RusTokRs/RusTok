use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{HostRuntimeContext, PortActorKind, PortContext, PortError};
use rustok_storage::StorageRuntime;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    WriteAdmission, admit_write, decode_replay, parse_tenant_id, require_media_write_policy,
    settle_failure,
};
use crate::{
    LOCALIZED_IMPORT_PERMISSIONS, LocalizedMediaImport, LocalizedMediaImportPort,
    LocalizedMediaReceipt, MediaService,
    dto::{DEFAULT_MAX_SIZE, UploadInput},
    error::MediaError,
};

const IMPORT_OPERATION: &str = "import_localized";

#[derive(Clone, Copy)]
pub struct LocalizedMediaImportFactory(
    pub fn(&HostRuntimeContext) -> Option<Arc<dyn LocalizedMediaImportPort>>,
);

pub(crate) fn make_localized_import(
    context: &HostRuntimeContext,
) -> Option<Arc<dyn LocalizedMediaImportPort>> {
    let storage = context.shared_get::<StorageRuntime>()?;
    Some(Arc::new(MediaService::new(context.db_clone(), storage)))
}

#[async_trait]
impl LocalizedMediaImportPort for MediaService {
    async fn import_localized(
        &self,
        context: PortContext,
        input: LocalizedMediaImport,
    ) -> Result<LocalizedMediaReceipt, PortError> {
        require_media_write_policy(&context)?;
        let tenant_id = parse_tenant_id(&context)?;
        let forbidden = || {
            PortError::forbidden(
                "media.import_permission_denied",
                "Media import requires create and update permissions",
            )
        };
        let actor_id = Uuid::parse_str(&context.actor.id)
            .ok()
            .filter(|id| !id.is_nil() && context.actor.kind == PortActorKind::User)
            .ok_or_else(forbidden)?;
        if !LOCALIZED_IMPORT_PERMISSIONS
            .iter()
            .all(|required| context.claims.contains(&required.to_string()))
        {
            return Err(forbidden());
        }
        if input.bytes.is_empty() || input.bytes.len() as u64 > DEFAULT_MAX_SIZE {
            return Err(PortError::validation(
                "media.import_size",
                "Media import requires a non-empty body within the upload size limit",
            ));
        }

        // Fingerprint the bytes and their associated metadata without storing
        // the binary body in the receipt table.
        let fingerprint = serde_json::json!({
            "actor": actor_id,
            "original_name": input.original_name,
            "content_type": input.content_type,
            "owner_module": input.owner_module,
            "translation": input.translation,
            "sha256": hex::encode(Sha256::digest(&input.bytes)),
        });
        let lease =
            match admit_write(self, &context, tenant_id, IMPORT_OPERATION, &fingerprint).await? {
                WriteAdmission::Run(lease) => lease,
                WriteAdmission::Replay(receipt) => return decode_replay(receipt),
                WriteAdmission::ReplayError(error) => return Err(error),
            };
        let result = self
            .upload_localized_with_receipt(
                UploadInput {
                    tenant_id,
                    uploaded_by: Some(actor_id),
                    original_name: input.original_name,
                    content_type: input.content_type,
                    data: input.bytes,
                    owner_module: input.owner_module,
                },
                input.translation,
                lease,
            )
            .await;

        match result {
            Ok(receipt) => Ok(receipt),
            Err(error) => {
                let error = match error {
                    MediaError::Db(_) | MediaError::Storage(_) => {
                        tracing::warn!(%tenant_id, %error, "Media import did not return a persisted result");
                        PortError::unavailable(
                            "media.import_unavailable",
                            "Media import could not confirm its result",
                        )
                    }
                    other => super::media_error_to_port_error(other),
                };
                settle_failure(self, lease, &error).await?;
                Err(error)
            }
        }
    }
}
