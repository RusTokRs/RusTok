//! SeaORM implementation of ArtifactDataObjectUploadService.

use bytes::Bytes;
use rustok_storage::{ObjectKey, ObjectScope, ObjectZone};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement};
use uuid::Uuid;

use super::constants::*;
use super::error::*;
use super::helpers::*;
use super::objects::*;
use super::objects_persistence::*;
use super::traits::*;
use super::types::*;
use super::upload_sessions::*;
use super::validation::*;
use super::*;

/// Owner service for large-object transfers. Each sandbox invocation carries
/// one bounded chunk, while session and chunk ordering are durable so a retry
/// can resume without granting the artifact storage access.
#[derive(Clone)]
pub struct SeaOrmArtifactDataObjectUploadService<A> {
    pub(crate) db: DatabaseConnection,
    pub(crate) storage: StorageRuntime,
    pub(crate) objects: SeaOrmArtifactDataObjectBroker<A>,
    pub(crate) authorizer: A,
    pub(crate) infrastructure: ControlPlaneInfrastructure,
    pub(crate) quota: ArtifactDataQuota,
    pub(crate) effect_fence: Option<Arc<dyn crate::ArtifactSqlEffectFence>>,
}

impl<A> SeaOrmArtifactDataObjectUploadService<A>
where
    A: ArtifactDataAuthorizer + Clone,
{
    pub fn new(db: DatabaseConnection, storage: StorageRuntime, authorizer: A) -> Self {
        Self::with_infrastructure_and_quota(
            db,
            storage,
            authorizer,
            ControlPlaneInfrastructure::default(),
            ArtifactDataQuota::default(),
        )
    }

    pub fn with_infrastructure(
        db: DatabaseConnection,
        storage: StorageRuntime,
        authorizer: A,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self::with_infrastructure_and_quota(
            db,
            storage,
            authorizer,
            infrastructure,
            ArtifactDataQuota::default(),
        )
    }

    pub fn with_infrastructure_and_quota(
        db: DatabaseConnection,
        storage: StorageRuntime,
        authorizer: A,
        infrastructure: ControlPlaneInfrastructure,
        quota: ArtifactDataQuota,
    ) -> Self {
        Self {
            objects: SeaOrmArtifactDataObjectBroker::with_infrastructure_and_quota(
                db.clone(),
                storage.clone(),
                authorizer.clone(),
                infrastructure.clone(),
                quota,
            ),
            db,
            storage,
            authorizer,
            infrastructure,
            quota,
            effect_fence: None,
        }
    }

    pub(crate) fn with_effect_fence(
        mut self,
        fence: Arc<dyn crate::ArtifactSqlEffectFence>,
    ) -> Self {
        self.objects = self.objects.with_effect_fence(Arc::clone(&fence));
        self.effect_fence = Some(fence);
        self
    }

    pub async fn begin(
        &self,
        scope: &ArtifactDataScope,
        request: ArtifactDataObjectUploadSessionRequest,
    ) -> Result<ArtifactDataObjectUploadSession, ArtifactDataError> {
        let quota = self.quota.validate()?;
        scope.validate()?;
        validate_upload_session_request(&request)?;
        self.authorizer
            .authorize_data(
                scope,
                ArtifactDataAccess::ObjectWrite {
                    name: request.name.clone(),
                },
            )
            .await?;
        let request_digest = upload_session_request_digest(&request)?;
        let (transaction, guard) =
            begin_artifact_data_effect(&self.db, scope, self.effect_fence.as_ref()).await?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        ensure_active_object_namespace(&transaction, scope, backend).await?;
        if let Some(row) = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT session_id, object_name, content_type, expected_revision, request_digest, CAST(expires_at AS TEXT) AS expires_at, status, completed_revision
                     FROM module_artifact_data_object_upload_sessions
                     WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {} AND policy_revision = {} AND idempotency_key = {}",
                    backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5),
                ),
                vec![backend.uuid_value(scope.tenant_id), backend.uuid_value(scope.data_owner_id), backend.uuid_value(scope.namespace_instance_id), revision_value(scope.policy_revision)?, backend.uuid_value(request.idempotency_key)],
            )).await.map_err(storage_error)? {
            let stored_digest: String = row.try_get("", "request_digest").map_err(storage_error)?;
            if stored_digest != request_digest {
                return Err(ArtifactDataError::IdempotencyConflict);
            }
            let expected_revision: Option<i64> = row.try_get("", "expected_revision").map_err(storage_error)?;
            let status: String = row.try_get("", "status").map_err(storage_error)?;
            let completed_object = if status == "completed" {
                let completed_revision: Option<i64> =
                    row.try_get("", "completed_revision").map_err(storage_error)?;
                let completed_revision = completed_revision
                    .map(|value| u64::try_from(value).map_err(|_| ArtifactDataError::ObjectIntegrity))
                    .transpose()?
                    .ok_or(ArtifactDataError::ObjectIntegrity)?;
                let (stored, expected_revision) = find_artifact_data_object_operation(
                    &transaction,
                    scope,
                    request.idempotency_key,
                )
                .await?
                .ok_or(ArtifactDataError::ObjectIntegrity)?;
                if stored.object.revision != completed_revision
                    || stored.object.name != request.name
                    || stored.object.content_type != request.content_type
                    || expected_revision != request.expected_revision
                {
                    return Err(ArtifactDataError::ObjectIntegrity);
                }
                Some(stored.object)
            } else {
                None
            };
            let session = ArtifactDataObjectUploadSession {
                session_id: uuid_from_row(&row, "session_id", backend)?,
                name: row.try_get("", "object_name").map_err(storage_error)?,
                content_type: row.try_get("", "content_type").map_err(storage_error)?,
                expected_revision: expected_revision.map(|value| u64::try_from(value).map_err(|_| ArtifactDataError::RevisionConflict)).transpose()?,
                expires_at: row.try_get("", "expires_at").map_err(storage_error)?,
                completed_object,
            };
            commit_artifact_data_effect(transaction, guard).await?;
            return Ok(session);
        }
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT COUNT(*) AS session_count
                     FROM module_artifact_data_object_upload_sessions
                     WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}
                     AND status IN ('open', 'completing')",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                ),
                namespace_values(scope, backend)?,
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                ArtifactDataError::Storage("upload session usage was not computed".to_string())
            })?;
        let session_count =
            nonnegative_usage(row.try_get("", "session_count").map_err(storage_error)?)?;
        let projected_sessions = session_count.checked_add(1).ok_or_else(|| {
            ArtifactDataError::Storage("upload session quota overflow".to_string())
        })?;
        enforce_quota(
            "upload_sessions",
            quota.max_upload_sessions,
            projected_sessions,
        )?;
        let session_id = self.infrastructure.new_id();
        transaction.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_data_object_upload_sessions
                 (session_id, tenant_id, data_owner_id, namespace_instance_id, policy_revision, object_name, content_type, expected_revision, idempotency_key, request_digest, status, expires_at, created_at, updated_at)
                 VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, 'open', {}, {}, {})",
                backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.placeholder(6), backend.placeholder(7), backend.placeholder(8), backend.placeholder(9), backend.placeholder(10), upload_expiry_expression(backend), backend.now_sql(), backend.now_sql(),
            ),
            vec![backend.uuid_value(session_id), backend.uuid_value(scope.tenant_id), backend.uuid_value(scope.data_owner_id), backend.uuid_value(scope.namespace_instance_id), revision_value(scope.policy_revision)?, request.name.clone().into(), request.content_type.clone().into(), optional_revision_value(request.expected_revision)?, backend.uuid_value(request.idempotency_key), request_digest.into()],
        )).await.map_err(storage_error)?;
        let row = transaction.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT CAST(expires_at AS TEXT) AS expires_at FROM module_artifact_data_object_upload_sessions WHERE session_id = {}", backend.placeholder(1)),
            vec![backend.uuid_value(session_id)],
        )).await.map_err(storage_error)?.ok_or_else(|| ArtifactDataError::Storage("upload session was not persisted".to_string()))?;
        let expires_at: String = row.try_get("", "expires_at").map_err(storage_error)?;
        commit_artifact_data_effect(transaction, guard).await?;
        Ok(ArtifactDataObjectUploadSession {
            session_id,
            name: request.name,
            content_type: request.content_type,
            expected_revision: request.expected_revision,
            expires_at,
            completed_object: None,
        })
    }

    pub async fn append_chunk(
        &self,
        scope: &ArtifactDataScope,
        chunk: ArtifactDataObjectUploadChunk,
    ) -> Result<(), ArtifactDataError> {
        scope.validate()?;
        validate_upload_chunk_request(&chunk)?;
        let session = self.find_open_session(scope, chunk.session_id).await?;
        self.authorizer
            .authorize_data(
                scope,
                ArtifactDataAccess::ObjectWrite { name: session.name },
            )
            .await?;
        let quota = self.quota.validate()?;
        let digest_sha256 = crate::installation::sha256_digest(&chunk.data);
        let stored_path = ObjectKey::chronological(
            "module-artifact-data",
            ObjectZone::Staging,
            ObjectScope::Namespace {
                tenant_id: scope.tenant_id,
                owner_id: scope.data_owner_id,
                instance_id: scope.namespace_instance_id,
            },
            self.infrastructure.now(),
            self.infrastructure.new_id(),
            "part",
        )
        .map_err(|error| ArtifactDataError::Storage(error.to_string()))?
        .to_string();
        // Recheck the exact open session and chunk idempotency under the
        // current effect/namespace fence before committing the allocation.
        let (transaction, guard) =
            begin_artifact_data_effect(&self.db, scope, self.effect_fence.as_ref()).await?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        ensure_active_object_namespace(&transaction, scope, backend).await?;
        if lock_open_upload_chunk_on(&transaction, scope, &chunk, &digest_sha256, backend).await? {
            commit_artifact_data_effect(transaction, guard).await?;
            return Ok(());
        }
        check_upload_chunk_quota_on(&transaction, scope, &chunk, quota, backend).await?;
        reserve_private_object_key_on(
            &transaction,
            scope.tenant_id,
            scope.data_owner_id,
            scope.namespace_instance_id,
            &stored_path,
        )
        .await?;
        commit_artifact_data_effect(transaction, guard).await?;

        // Stage bytes only after the durable admission commits. A remote
        // object store must never hold namespace, installation or RBAC locks.
        let mut options = self.storage.put_options("application/octet-stream");
        options.mode = object_store::PutMode::Create;
        self.storage
            .objects
            .put_opts(
                &Path::from(stored_path.as_str()),
                chunk.data.clone().into(),
                options,
            )
            .await
            // An error may mean an existing key or an ambiguous write.
            // Neither proves that this attempt owns bytes to delete.
            .map_err(storage_error)?;

        let (transaction, guard) =
            match begin_artifact_data_effect(&self.db, scope, self.effect_fence.as_ref()).await {
                Ok(effect) => effect,
                Err(error) => {
                    delete_uploaded_object_best_effort(
                        &self.storage,
                        &Path::from(stored_path.as_str()),
                    )
                    .await;
                    return Err(error);
                }
            };
        let staged: Result<bool, ArtifactDataError> = async {
            let backend =
                SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
            ensure_active_object_namespace(&transaction, scope, backend).await?;
            if lock_open_upload_chunk_on(&transaction, scope, &chunk, &digest_sha256, backend).await? {
                return Ok(false);
            }
            check_upload_chunk_quota_on(&transaction, scope, &chunk, quota, backend).await?;
            let stored_size = chunk.data.len() as u64;
            let inserted = transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "INSERT INTO module_artifact_data_object_upload_chunks
                         (tenant_id, session_id, sequence, storage_key, size_bytes, digest_sha256, created_at)
                         VALUES ({}, {}, {}, {}, {}, {}, {})",
                        backend.placeholder(1),
                        backend.placeholder(2),
                        backend.placeholder(3),
                        backend.placeholder(4),
                        backend.placeholder(5),
                        backend.placeholder(6),
                        backend.now_sql(),
                    ),
                    vec![
                        backend.uuid_value(scope.tenant_id),
                        backend.uuid_value(chunk.session_id),
                        revision_value(chunk.sequence)?,
                        stored_path.clone().into(),
                        i64::try_from(stored_size)
                            .map_err(|_| ArtifactDataError::InvalidObject)?
                            .into(),
                        digest_sha256.clone().into(),
                    ],
                ))
                .await
                .map_err(storage_error)?;
            if inserted.rows_affected() != 1 {
                return Err(storage_error("upload chunk publication was not recorded"));
            }
            publish_private_object_key(&transaction, scope, &stored_path).await?;
            Ok(true)
        }
        .await;

        let inserted = match staged {
            Ok(inserted) => inserted,
            Err(primary) => {
                let error = rollback_artifact_data_error(transaction, primary).await;
                if !matches!(&error, ArtifactDataError::RollbackFailed { .. }) {
                    delete_uploaded_object_best_effort(
                        &self.storage,
                        &Path::from(stored_path.as_str()),
                    )
                    .await;
                }
                return Err(error);
            }
        };
        if let Err(error) = commit_artifact_data_effect(transaction, guard).await {
            if !inserted || matches!(&error, ArtifactDataError::PolicyDenied) {
                delete_uploaded_object_best_effort(
                    &self.storage,
                    &Path::from(stored_path.as_str()),
                )
                .await;
            }
            return Err(error);
        }
        if !inserted {
            delete_uploaded_object_best_effort(&self.storage, &Path::from(stored_path.as_str()))
                .await;
        }
        Ok(())
    }

    pub async fn complete(
        &self,
        scope: &ArtifactDataScope,
        request: ArtifactDataObjectUploadCompleteRequest,
    ) -> Result<ArtifactDataObject, ArtifactDataError> {
        scope.validate()?;
        if request.session_id.is_nil()
            || request.size_bytes == 0
            || request.size_bytes > MAX_ARTIFACT_OBJECT_BYTES
            || !prefixed_sha256_digest(&request.digest_sha256)
        {
            return Err(ArtifactDataError::InvalidObject);
        }
        let inspected = self
            .load_upload_session_for_completion(scope, request.session_id)
            .await?;
        self.authorizer
            .authorize_data(
                scope,
                ArtifactDataAccess::ObjectWrite {
                    name: inspected.name.clone(),
                },
            )
            .await?;
        let session = match self
            .claim_upload_completion(scope, request.session_id)
            .await?
        {
            ArtifactDataObjectUploadCompletion::Active(session) => session,
            ArtifactDataObjectUploadCompletion::Completed {
                session,
                completed_revision,
            } => {
                let (object, expected_revision) = self
                    .completed_upload_object(scope, session.idempotency_key)
                    .await?;
                if object.revision != completed_revision
                    || object.name != session.name
                    || object.content_type != session.content_type
                    || expected_revision != session.expected_revision
                    || object.size_bytes != request.size_bytes
                    || object.digest_sha256 != request.digest_sha256
                {
                    return Err(ArtifactDataError::IdempotencyConflict);
                }
                return Ok(object);
            }
        };
        let (transaction, guard) =
            begin_artifact_data_effect(&self.db, scope, self.effect_fence.as_ref()).await?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        ensure_active_object_namespace(&transaction, scope, backend).await?;
        let max_chunk_count = usize::try_from(MAX_ARTIFACT_OBJECT_UPLOAD_CHUNKS_PER_SESSION)
            .map_err(|_| ArtifactDataError::ObjectIntegrity)?;
        let query_limit = i64::try_from(MAX_ARTIFACT_OBJECT_UPLOAD_CHUNKS_PER_SESSION + 1)
            .map_err(|_| ArtifactDataError::ObjectIntegrity)?;
        let rows = transaction
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT sequence, storage_key, size_bytes, digest_sha256
                     FROM module_artifact_data_object_upload_chunks
                     WHERE tenant_id = {} AND session_id = {} ORDER BY sequence ASC LIMIT {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                ),
                vec![
                    backend.uuid_value(scope.tenant_id),
                    backend.uuid_value(request.session_id),
                    query_limit.into(),
                ],
            ))
            .await
            .map_err(storage_error)?;
        commit_artifact_data_effect(transaction, guard).await?;
        if rows.len() > max_chunk_count {
            return Err(ArtifactDataError::ObjectIntegrity);
        }
        let mut payload = Vec::with_capacity(
            usize::try_from(request.size_bytes).map_err(|_| ArtifactDataError::InvalidObject)?,
        );
        for (index, row) in rows.into_iter().enumerate() {
            let sequence: i64 = row.try_get("", "sequence").map_err(storage_error)?;
            if u64::try_from(sequence).ok() != Some(index as u64) {
                return Err(ArtifactDataError::RevisionConflict);
            }
            let key: String = row.try_get("", "storage_key").map_err(storage_error)?;
            let size: i64 = row.try_get("", "size_bytes").map_err(storage_error)?;
            let digest: String = row.try_get("", "digest_sha256").map_err(storage_error)?;
            let bytes = self
                .storage
                .objects
                .get(&Path::from(key))
                .await
                .map_err(storage_error)?
                .bytes()
                .await
                .map_err(storage_error)?;
            if u64::try_from(size).ok() != Some(bytes.len() as u64)
                || crate::installation::sha256_digest(&bytes) != digest
            {
                return Err(ArtifactDataError::ObjectIntegrity);
            }
            let remaining = request.size_bytes.saturating_sub(payload.len() as u64);
            if u64::try_from(bytes.len())
                .ok()
                .filter(|size| *size <= remaining)
                .is_none()
            {
                return Err(ArtifactDataError::ObjectIntegrity);
            }
            payload.extend_from_slice(&bytes);
        }
        if payload.len() as u64 != request.size_bytes
            || crate::installation::sha256_digest(&payload) != request.digest_sha256
        {
            return Err(ArtifactDataError::ObjectIntegrity);
        }
        let object = self
            .objects
            .put_object(
                scope,
                ArtifactDataObjectUpload {
                    name: session.name,
                    content_type: session.content_type,
                    data: Bytes::from(payload),
                    expected_revision: session.expected_revision,
                    idempotency_key: session.idempotency_key,
                },
            )
            .await?;
        let (transaction, guard) =
            begin_artifact_data_effect(&self.db, scope, self.effect_fence.as_ref()).await?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        ensure_active_object_namespace(&transaction, scope, backend).await?;
        let completed = transaction.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_data_object_upload_sessions
                 SET status = 'completed', completed_revision = {}, completed_at = {}, updated_at = {}
                 WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}
                   AND policy_revision = {} AND session_id = {} AND status = 'completing'
                   AND expires_at > {}",
                backend.placeholder(1),
                backend.now_sql(),
                backend.now_sql(),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.now_sql(),
            ),
            vec![
                revision_value(object.revision)?,
                backend.uuid_value(scope.tenant_id),
                backend.uuid_value(scope.data_owner_id),
                backend.uuid_value(scope.namespace_instance_id),
                revision_value(scope.policy_revision)?,
                backend.uuid_value(request.session_id),
            ],
        )).await.map_err(storage_error)?;
        if completed.rows_affected() != 1 {
            return Err(rollback_artifact_data_error(
                transaction,
                ArtifactDataError::NamespacePurged,
            )
            .await);
        }
        let rows = transaction
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT storage_key FROM module_artifact_data_object_upload_chunks
                 WHERE tenant_id = {} AND session_id = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![
                    backend.uuid_value(scope.tenant_id),
                    backend.uuid_value(request.session_id),
                ],
            ))
            .await
            .map_err(storage_error)?;
        for row in rows {
            let key: String = row.try_get("", "storage_key").map_err(storage_error)?;
            queue_artifact_data_object_gc_candidate(
                &transaction,
                &self.infrastructure,
                scope,
                &key,
            )
            .await?;
        }
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "DELETE FROM module_artifact_data_object_upload_chunks
                 WHERE tenant_id = {} AND session_id = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![
                    backend.uuid_value(scope.tenant_id),
                    backend.uuid_value(request.session_id),
                ],
            ))
            .await
            .map_err(storage_error)?;
        commit_artifact_data_effect(transaction, guard).await?;
        Ok(object)
    }
}

fn validate_upload_chunk_request(
    chunk: &ArtifactDataObjectUploadChunk,
) -> Result<(), ArtifactDataError> {
    if chunk.session_id.is_nil()
        || chunk.sequence >= MAX_ARTIFACT_OBJECT_UPLOAD_CHUNKS_PER_SESSION
        || chunk.data.is_empty()
        || chunk.data.len() > MAX_SANDBOX_ARTIFACT_OBJECT_BYTES
    {
        return Err(ArtifactDataError::InvalidObject);
    }
    Ok(())
}

/// Lock the exact open session and compare any previously published chunk.
/// The namespace is already locked by the caller. A matching replay does not
/// dispatch another provider PUT or allocate another permanent key.
async fn lock_open_upload_chunk_on(
    transaction: &DatabaseTransaction,
    scope: &ArtifactDataScope,
    chunk: &ArtifactDataObjectUploadChunk,
    digest_sha256: &str,
    backend: SupportedBackend,
) -> Result<bool, ArtifactDataError> {
    let active = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_data_object_upload_sessions
                 SET updated_at = updated_at
                 WHERE tenant_id = {} AND data_owner_id = {} AND namespace_instance_id = {}
                 AND policy_revision = {} AND session_id = {} AND status = 'open'
                 AND expires_at > {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.now_sql(),
            ),
            vec![
                backend.uuid_value(scope.tenant_id),
                backend.uuid_value(scope.data_owner_id),
                backend.uuid_value(scope.namespace_instance_id),
                revision_value(scope.policy_revision)?,
                backend.uuid_value(chunk.session_id),
            ],
        ))
        .await
        .map_err(storage_error)?;
    if active.rows_affected() != 1 {
        return Err(ArtifactDataError::NamespacePurged);
    }
    if let Some(row) = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT size_bytes, digest_sha256, storage_key
                 FROM module_artifact_data_object_upload_chunks
                 WHERE tenant_id = {} AND session_id = {} AND sequence = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
            ),
            vec![
                backend.uuid_value(scope.tenant_id),
                backend.uuid_value(chunk.session_id),
                revision_value(chunk.sequence)?,
            ],
        ))
        .await
        .map_err(storage_error)?
    {
        let size: i64 = row.try_get("", "size_bytes").map_err(storage_error)?;
        let digest: String = row.try_get("", "digest_sha256").map_err(storage_error)?;
        if u64::try_from(size).ok() != Some(chunk.data.len() as u64) || digest != digest_sha256 {
            return Err(ArtifactDataError::IdempotencyConflict);
        }
        let key: String = row.try_get("", "storage_key").map_err(storage_error)?;
        if !matches!(
            private_object_key_state(transaction, scope.tenant_id, scope.data_owner_id,
                scope.namespace_instance_id, &key).await?,
            Some((state, false)) if state == "published"
        ) {
            return Err(ArtifactDataError::ObjectIntegrity);
        }
        return Ok(true);
    }
    Ok(false)
}

/// Validate bounded session and namespace staging quotas before dispatch and
/// again under the publication transaction, since concurrent work may win.
async fn check_upload_chunk_quota_on(
    transaction: &DatabaseTransaction,
    scope: &ArtifactDataScope,
    chunk: &ArtifactDataObjectUploadChunk,
    quota: ArtifactDataQuota,
    backend: SupportedBackend,
) -> Result<(), ArtifactDataError> {
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT CAST(COALESCE(SUM(size_bytes), 0) AS BIGINT) AS total_size
                 FROM module_artifact_data_object_upload_chunks
                 WHERE tenant_id = {} AND session_id = {}",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            vec![
                backend.uuid_value(scope.tenant_id),
                backend.uuid_value(chunk.session_id),
            ],
        ))
        .await
        .map_err(storage_error)?
        .ok_or_else(|| ArtifactDataError::Storage("chunk total was not computed".to_string()))?;
    let total_size: i64 = row.try_get("", "total_size").map_err(storage_error)?;
    let total_size = u64::try_from(total_size).map_err(|_| ArtifactDataError::ObjectIntegrity)?;
    if total_size
        .checked_add(chunk.data.len() as u64)
        .filter(|size| *size <= MAX_ARTIFACT_OBJECT_BYTES)
        .is_none()
    {
        return Err(ArtifactDataError::InvalidObject);
    }
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT CAST(COALESCE(SUM(chunk.size_bytes), 0) AS BIGINT) AS total_size
                 FROM module_artifact_data_object_upload_chunks chunk
                 INNER JOIN module_artifact_data_object_upload_sessions session
                   ON session.tenant_id = chunk.tenant_id AND session.session_id = chunk.session_id
                 WHERE session.tenant_id = {} AND session.data_owner_id = {}
                   AND session.namespace_instance_id = {}
                   AND session.status IN ('open', 'completing')",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
            ),
            namespace_values(scope, backend)?,
        ))
        .await
        .map_err(storage_error)?
        .ok_or_else(|| {
            ArtifactDataError::Storage("upload staging usage was not computed".to_string())
        })?;
    let staging_bytes = nonnegative_usage(row.try_get("", "total_size").map_err(storage_error)?)?;
    let projected_staging_bytes = staging_bytes
        .checked_add(chunk.data.len() as u64)
        .ok_or_else(|| ArtifactDataError::Storage("staging byte quota overflow".to_string()))?;
    enforce_quota(
        "staging_bytes",
        quota.max_staging_bytes,
        projected_staging_bytes,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(sequence: u64) -> ArtifactDataObjectUploadChunk {
        ArtifactDataObjectUploadChunk {
            session_id: Uuid::new_v4(),
            sequence,
            data: Bytes::from_static(b"x"),
        }
    }

    #[test]
    fn upload_chunk_sequence_has_a_finite_per_session_bound() {
        assert!(validate_upload_chunk_request(&chunk(0)).is_ok());
        assert!(
            validate_upload_chunk_request(&chunk(
                MAX_ARTIFACT_OBJECT_UPLOAD_CHUNKS_PER_SESSION - 1
            ))
            .is_ok()
        );
        assert_eq!(
            validate_upload_chunk_request(&chunk(MAX_ARTIFACT_OBJECT_UPLOAD_CHUNKS_PER_SESSION)),
            Err(ArtifactDataError::InvalidObject),
        );
    }
}
