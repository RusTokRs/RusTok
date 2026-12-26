use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use bytes::Bytes;
use chrono::{DateTime, Duration as ChronoDuration, FixedOffset, Utc};
use rustok_api::{Action, PortCallPolicy, PortContext, Resource, manifest_hash::hash_manifest};
use rustok_core::{
    PermissionScope, SecurityContext, generate_id,
    migrations::{RestoredOwnerReferenceObservation, observe_restored_database},
};
use rustok_storage::{
    ObjectKey, ObjectScope, ObjectZone, StorageRuntime,
    object_store::{self, ObjectStore, ObjectStoreExt, PutMode, path::Path},
};
use sea_orm::{
    AccessMode, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait,
    IsolationLevel, QueryFilter, QueryOrder, QuerySelect, Set, TransactionTrait,
    sea_query::{Condition, Expr, OnConflict},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    ImportTranslationItemInput, ProposalValue, TranslationError, TranslationInterchangeDocument,
    TranslationInterchangeService, TranslationResult,
    entities::{exchange_job, job},
    interchange::INTERCHANGE_SCHEMA_VERSION,
    observability::{self, InterchangeOperation},
    workflow::{actor_kind_value, validate_workflow_actor},
};

pub const MAX_INTERCHANGE_ARTIFACT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_INTERCHANGE_ARTIFACT_LIST_LIMIT: u16 = 200;
pub const MIN_INTERCHANGE_ARTIFACT_EXPIRY_SECONDS: u32 = 300;
pub const MAX_INTERCHANGE_ARTIFACT_EXPIRY_SECONDS: u32 = 7 * 24 * 60 * 60;
pub const DEFAULT_INTERCHANGE_ARTIFACT_EXPIRY_SECONDS: u32 = 24 * 60 * 60;
const EXPIRED_ARTIFACTS_PER_OPERATION: u64 = 50;
const PROCESSING_LEASE_SECONDS: i64 = 120;
const ARTIFACT_PUT_TIMEOUT: Duration = Duration::from_secs(15);
// Distinguish the new create-only protocol from historical overwrite keys
// without changing the existing row schema.
const FENCED_ARTIFACT_NAMESPACE: &str = "translation-exchange";
const LEGACY_ARTIFACT_NAMESPACE: &str = "translation";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationInterchangeDirection {
    Export,
    Import,
}

impl TranslationInterchangeDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Export => "export",
            Self::Import => "import",
        }
    }

    fn parse(value: &str) -> TranslationResult<Self> {
        match value {
            "export" => Ok(Self::Export),
            "import" => Ok(Self::Import),
            _ => Err(TranslationError::InvalidRequest(
                "translation interchange artifact has an invalid direction".to_string(),
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationInterchangeArtifactStatus {
    Writing,
    Ready,
    Processing,
    Completed,
    Failed,
    Expired,
}

impl TranslationInterchangeArtifactStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Writing => "writing",
            Self::Ready => "ready",
            Self::Processing => "processing",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Expired => "expired",
        }
    }

    fn parse(value: &str) -> TranslationResult<Self> {
        match value {
            "writing" => Ok(Self::Writing),
            "ready" => Ok(Self::Ready),
            "processing" => Ok(Self::Processing),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "expired" => Ok(Self::Expired),
            _ => Err(TranslationError::InvalidRequest(
                "translation interchange artifact has an invalid status".to_string(),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateInterchangeExportArtifactInput {
    pub job_id: Uuid,
    pub max_items: u16,
    pub expires_in_seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreInterchangeImportArtifactInput {
    pub job_id: Uuid,
    pub document: TranslationInterchangeDocument,
    pub expires_in_seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListInterchangeArtifactsInput {
    pub job_id: Option<Uuid>,
    pub include_expired: bool,
    pub limit: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadInterchangeArtifactInput {
    pub artifact_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessInterchangeImportArtifactInput {
    pub artifact_id: Uuid,
}

struct PersistArtifactInput<T> {
    job_id: Uuid,
    direction: TranslationInterchangeDirection,
    expires_in_seconds: u32,
    request: T,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationInterchangeItemOutcome {
    pub item_id: Uuid,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationInterchangeConflictReport {
    pub total_items: u16,
    pub accepted_items: u16,
    pub conflict_items: u16,
    pub rejected_items: u16,
    pub outcomes: Vec<TranslationInterchangeItemOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationInterchangeArtifactRecord {
    pub id: Uuid,
    pub job_id: Uuid,
    pub direction: TranslationInterchangeDirection,
    pub status: TranslationInterchangeArtifactStatus,
    pub content_length: u64,
    pub checksum_sha256: String,
    pub expires_at: DateTime<FixedOffset>,
    pub processed_at: Option<DateTime<FixedOffset>>,
    pub report: Option<TranslationInterchangeConflictReport>,
    pub created_at: DateTime<FixedOffset>,
    pub updated_at: DateTime<FixedOffset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationInterchangeArtifactContent {
    pub artifact: TranslationInterchangeArtifactRecord,
    pub document: TranslationInterchangeDocument,
}

enum ImportArtifactClaim {
    Completed(exchange_job::Model),
    Processing {
        model: exchange_job::Model,
        lease_token: Uuid,
    },
}

/// Translation-owned lifecycle for bounded interchange artifacts.
///
/// Database rows carry authorization, expiry, idempotency, and aggregate import
/// evidence. The interchange document itself exists only at a private,
/// tenant-scoped object-storage key.
pub struct TranslationExchangeService {
    database: DatabaseConnection,
    interchange: TranslationInterchangeService,
    storage: StorageRuntime,
}

impl TranslationExchangeService {
    pub fn new(
        database: DatabaseConnection,
        providers: Arc<rustok_translation_targets::TranslationTargetRegistry>,
        locale_policies: Arc<dyn rustok_api::LocalePolicyPort>,
        event_bus: rustok_core::events::TransactionalEventBus,
        storage: StorageRuntime,
    ) -> Self {
        Self {
            interchange: TranslationInterchangeService::new(
                database.clone(),
                providers,
                locale_policies,
                event_bus,
            ),
            database,
            storage,
        }
    }

    pub async fn create_export_artifact(
        &self,
        context: PortContext,
        input: CreateInterchangeExportArtifactInput,
    ) -> TranslationResult<TranslationInterchangeArtifactRecord> {
        observability::observe_interchange_operation(
            InterchangeOperation::ExportCreate,
            self.create_export_artifact_inner(context, input),
        )
        .await
    }

    async fn create_export_artifact_inner(
        &self,
        context: PortContext,
        input: CreateInterchangeExportArtifactInput,
    ) -> TranslationResult<TranslationInterchangeArtifactRecord> {
        let tenant_id = authorize(&context, Action::Export, PortCallPolicy::write())?;
        validate_workflow_actor(&context.actor)?;
        validate_expiry(input.expires_in_seconds)?;
        self.expire_due_artifacts(tenant_id).await?;
        let key = idempotency_key(&context)?;
        if let Some(existing) = find_by_idempotency(&self.database, tenant_id, &key).await? {
            verify_creation_replay(&existing, &context, &hash_manifest(&input)?)?;
            let status = active_artifact_status(&existing, Utc::now().fixed_offset())?;
            if has_published_document(&existing, status) {
                artifact_path(&existing)?;
                return artifact_record(existing);
            }
        }
        let document = self
            .interchange
            .export_job(
                context.clone(),
                crate::ExportTranslationJobInput {
                    job_id: input.job_id,
                    max_items: input.max_items,
                },
            )
            .await?;
        let bytes = serialize_document(&document)?;
        self.persist_artifact(
            context,
            tenant_id,
            PersistArtifactInput {
                job_id: input.job_id,
                direction: TranslationInterchangeDirection::Export,
                expires_in_seconds: input.expires_in_seconds,
                request: input,
                bytes,
            },
        )
        .await
    }

    pub async fn store_import_artifact(
        &self,
        context: PortContext,
        input: StoreInterchangeImportArtifactInput,
    ) -> TranslationResult<TranslationInterchangeArtifactRecord> {
        observability::observe_interchange_operation(
            InterchangeOperation::ImportStore,
            self.store_import_artifact_inner(context, input),
        )
        .await
    }

    async fn store_import_artifact_inner(
        &self,
        context: PortContext,
        input: StoreInterchangeImportArtifactInput,
    ) -> TranslationResult<TranslationInterchangeArtifactRecord> {
        let tenant_id = authorize(&context, Action::Import, PortCallPolicy::write())?;
        validate_workflow_actor(&context.actor)?;
        validate_expiry(input.expires_in_seconds)?;
        let job = ensure_job(&self.database, tenant_id, input.job_id).await?;
        validate_import_document(&input.document, &job)?;
        self.expire_due_artifacts(tenant_id).await?;
        let bytes = serialize_document(&input.document)?;
        self.persist_artifact(
            context,
            tenant_id,
            PersistArtifactInput {
                job_id: input.job_id,
                direction: TranslationInterchangeDirection::Import,
                expires_in_seconds: input.expires_in_seconds,
                request: input,
                bytes,
            },
        )
        .await
    }

    pub async fn list_artifacts(
        &self,
        context: PortContext,
        input: ListInterchangeArtifactsInput,
    ) -> TranslationResult<Vec<TranslationInterchangeArtifactRecord>> {
        let tenant_id = authorize(&context, Action::Read, PortCallPolicy::read())?;
        if input.limit == 0 || input.limit > MAX_INTERCHANGE_ARTIFACT_LIST_LIMIT {
            return Err(TranslationError::InvalidRequest(format!(
                "translation interchange artifact limit must be between 1 and {MAX_INTERCHANGE_ARTIFACT_LIST_LIMIT}",
            )));
        }
        let now = Utc::now().fixed_offset();
        let mut query =
            exchange_job::Entity::find().filter(exchange_job::Column::TenantId.eq(tenant_id));
        if let Some(job_id) = input.job_id {
            query = query.filter(exchange_job::Column::JobId.eq(job_id));
        }
        if !input.include_expired {
            query = query
                .filter(
                    exchange_job::Column::Status
                        .ne(TranslationInterchangeArtifactStatus::Expired.as_str()),
                )
                .filter(exchange_job::Column::ExpiresAt.gt(now));
        }
        query
            .order_by_desc(exchange_job::Column::CreatedAt)
            .order_by_desc(exchange_job::Column::Id)
            .limit(u64::from(input.limit))
            .all(&self.database)
            .await?
            .into_iter()
            .map(|model| {
                let mut record = artifact_record(model)?;
                if record.expires_at <= now {
                    record.status = TranslationInterchangeArtifactStatus::Expired;
                }
                Ok(record)
            })
            .collect()
    }

    pub async fn read_artifact(
        &self,
        context: PortContext,
        input: ReadInterchangeArtifactInput,
    ) -> TranslationResult<TranslationInterchangeArtifactContent> {
        let tenant_id = authorize(&context, Action::Read, PortCallPolicy::read())?;
        let model = self
            .load_active_artifact(tenant_id, input.artifact_id)
            .await?;
        let status = active_artifact_status(&model, Utc::now().fixed_offset())?;
        if !has_published_document(&model, status) {
            return Err(TranslationError::InterchangeArtifactNotReady);
        }
        let document = self.load_document(&model).await;
        // An expiry during storage I/O must not return payload bytes (or
        // report the newly installed empty marker as damaged content).
        active_artifact_status(&model, Utc::now().fixed_offset())?;
        Ok(TranslationInterchangeArtifactContent {
            artifact: artifact_record(model)?,
            document: document?,
        })
    }

    pub async fn process_import_artifact(
        &self,
        context: PortContext,
        input: ProcessInterchangeImportArtifactInput,
    ) -> TranslationResult<TranslationInterchangeArtifactRecord> {
        observability::observe_interchange_operation(
            InterchangeOperation::ImportProcess,
            self.process_import_artifact_inner(context, input),
        )
        .await
    }

    async fn process_import_artifact_inner(
        &self,
        context: PortContext,
        input: ProcessInterchangeImportArtifactInput,
    ) -> TranslationResult<TranslationInterchangeArtifactRecord> {
        let tenant_id = authorize(&context, Action::Import, PortCallPolicy::write())?;
        validate_workflow_actor(&context.actor)?;
        let idempotency_key = idempotency_key(&context)?;
        let request_hash = hash_manifest(&input)?;
        self.expire_due_artifacts(tenant_id).await?;
        let model = self
            .load_active_artifact(tenant_id, input.artifact_id)
            .await?;
        if TranslationInterchangeDirection::parse(&model.direction)?
            != TranslationInterchangeDirection::Import
        {
            return Err(TranslationError::InvalidRequest(
                "translation interchange artifact is not an import document".to_string(),
            ));
        }
        let claimed = self
            .claim_import_processing(model, &context, &idempotency_key, &request_hash)
            .await?;
        let (claimed, lease_token) = match claimed {
            ImportArtifactClaim::Completed(model) => return artifact_record(model),
            ImportArtifactClaim::Processing { model, lease_token } => (model, lease_token),
        };
        let document = match self.load_document(&claimed).await {
            Ok(document) => document,
            Err(error) => {
                self.mark_import_failed(tenant_id, claimed.id, lease_token)
                    .await?;
                return Err(error);
            }
        };
        let validation = ensure_job(&self.database, tenant_id, claimed.job_id)
            .await
            .and_then(|job| validate_import_document(&document, &job));
        if let Err(error) = validation {
            self.mark_import_failed(tenant_id, claimed.id, lease_token)
                .await?;
            return Err(error);
        }
        let report = match self
            .process_import_document(&context, claimed.id, document)
            .await
        {
            Ok(report) => report,
            Err(error) => {
                if self
                    .mark_import_failed(tenant_id, claimed.id, lease_token)
                    .await
                    .is_err()
                {
                    tracing::warn!(
                        artifact_id = %claimed.id,
                        "failed to release translation artifact processing lease"
                    );
                }
                return Err(error);
            }
        };
        let artifact = self
            .complete_import_processing(tenant_id, claimed.id, lease_token, report)
            .await?;
        if let Some(report) = artifact.report.as_ref() {
            observability::record_interchange_import_report(report);
        }
        Ok(artifact)
    }

    async fn persist_artifact<T: Serialize>(
        &self,
        context: PortContext,
        tenant_id: Uuid,
        input: PersistArtifactInput<T>,
    ) -> TranslationResult<TranslationInterchangeArtifactRecord> {
        let idempotency_key = idempotency_key(&context)?;
        let request_hash = hash_manifest(&input.request)?;
        if let Some(existing) =
            find_by_idempotency(&self.database, tenant_id, &idempotency_key).await?
        {
            verify_creation_replay(&existing, &context, &request_hash)?;
            return self.finalize_artifact_write(existing, input.bytes).await;
        }
        let id = generate_id();
        let now = Utc::now();
        let expires_at =
            (now + ChronoDuration::seconds(i64::from(input.expires_in_seconds))).fixed_offset();
        let key = ObjectKey::chronological(
            FENCED_ARTIFACT_NAMESPACE,
            ObjectZone::Objects,
            ObjectScope::Tenant(tenant_id),
            now,
            id,
            "json",
        )
        .map_err(|error| TranslationError::InvalidRequest(error.to_string()))?;
        let checksum_sha256 = hex::encode(Sha256::digest(&input.bytes));
        exchange_job::Entity::insert(exchange_job::ActiveModel {
            id: Set(id),
            tenant_id: Set(tenant_id),
            job_id: Set(input.job_id),
            direction: Set(input.direction.as_str().to_string()),
            status: Set(TranslationInterchangeArtifactStatus::Writing
                .as_str()
                .to_string()),
            object_key: Set(key.to_string()),
            content_length: Set(i64::try_from(input.bytes.len()).map_err(|_| {
                TranslationError::InvalidRequest(
                    "translation interchange artifact is too large".to_string(),
                )
            })?),
            checksum_sha256: Set(checksum_sha256),
            created_by_actor_kind: Set(actor_kind_value(&context.actor.kind).to_string()),
            created_by_actor_id: Set(context.actor.id.clone()),
            idempotency_key: Set(idempotency_key.clone()),
            request_hash: Set(request_hash.clone()),
            processing_idempotency_key: Set(None),
            processing_request_hash: Set(None),
            processed_by_actor_kind: Set(None),
            processed_by_actor_id: Set(None),
            processing_lease_token: Set(None),
            processing_lease_expires_at: Set(None),
            processed_at: Set(None),
            report: Set(serde_json::Value::Null),
            expires_at: Set(expires_at),
            storage_deleted_at: Set(None),
            created_at: Set(now.fixed_offset()),
            updated_at: Set(now.fixed_offset()),
        })
        .on_conflict(
            OnConflict::columns([
                exchange_job::Column::TenantId,
                exchange_job::Column::IdempotencyKey,
            ])
            .do_nothing()
            .to_owned(),
        )
        .exec_without_returning(&self.database)
        .await?;
        let persisted = find_by_idempotency(&self.database, tenant_id, &idempotency_key)
            .await?
            .ok_or(TranslationError::WorkflowRevisionConflict)?;
        verify_creation_replay(&persisted, &context, &request_hash)?;
        self.finalize_artifact_write(persisted, input.bytes).await
    }

    async fn finalize_artifact_write(
        &self,
        model: exchange_job::Model,
        bytes: Vec<u8>,
    ) -> TranslationResult<TranslationInterchangeArtifactRecord> {
        let status = active_artifact_status(&model, Utc::now().fixed_offset())?;
        artifact_path(&model)?;
        if has_published_document(&model, status) {
            return artifact_record(model);
        }
        let tenant_id = model.tenant_id;
        let artifact_id = model.id;
        let transaction = self.database.begin().await?;
        // Reserve the same row expiry must update before it deletes the object.
        // UPDATE is intentional: it acquires a write lock on SQLite as well.
        let reservation = exchange_job::Entity::update_many()
            .col_expr(
                exchange_job::Column::UpdatedAt,
                Expr::col(exchange_job::Column::UpdatedAt),
            )
            .filter(exchange_job::Column::TenantId.eq(tenant_id))
            .filter(exchange_job::Column::Id.eq(artifact_id))
            .filter(exchange_job::Column::Status.is_in([
                TranslationInterchangeArtifactStatus::Writing.as_str(),
                TranslationInterchangeArtifactStatus::Failed.as_str(),
            ]))
            .filter(exchange_job::Column::ProcessingIdempotencyKey.is_null())
            .exec(&transaction)
            .await?;

        let current = exchange_job::Entity::find_by_id(artifact_id)
            .filter(exchange_job::Column::TenantId.eq(tenant_id))
            .one(&transaction)
            .await?
            .ok_or(TranslationError::InterchangeArtifactNotFound)?;
        let status = active_artifact_status(&current, Utc::now().fixed_offset())?;
        artifact_path(&current)?;
        if has_published_document(&current, status) {
            transaction.rollback().await?;
            return artifact_record(current);
        }
        if reservation.rows_affected != 1 {
            return Err(TranslationError::WorkflowRevisionConflict);
        }
        // Never reconstruct a different snapshot under a previously accepted key.
        if i64::try_from(bytes.len()).ok() != Some(current.content_length)
            || hex::encode(Sha256::digest(&bytes)) != current.checksum_sha256
        {
            return Err(TranslationError::WorkflowRevisionConflict);
        }
        let error = match tokio::time::timeout(
            ARTIFACT_PUT_TIMEOUT,
            self.write_artifact_document(&current, bytes),
        )
        .await
        {
            Ok(result) => result.err(),
            Err(_) => Some(storage_unavailable()),
        };
        let now = Utc::now().fixed_offset();
        let expired = current.expires_at <= now;
        let new_status = if error.is_some() {
            TranslationInterchangeArtifactStatus::Failed
        } else if expired {
            TranslationInterchangeArtifactStatus::Writing
        } else {
            TranslationInterchangeArtifactStatus::Ready
        };
        let update = exchange_job::Entity::update_many()
            .col_expr(
                exchange_job::Column::Status,
                Expr::value(new_status.as_str()),
            )
            .col_expr(exchange_job::Column::UpdatedAt, Expr::value(now))
            .filter(exchange_job::Column::TenantId.eq(tenant_id))
            .filter(exchange_job::Column::Id.eq(artifact_id))
            .filter(exchange_job::Column::Status.eq(current.status.as_str()))
            .exec(&transaction)
            .await?;
        if update.rows_affected != 1 {
            return Err(TranslationError::WorkflowRevisionConflict);
        }
        transaction.commit().await?;
        if let Some(error) = error {
            return Err(error);
        }
        if expired {
            expire_interchange_artifact(&self.database, &self.storage, &current).await?;
            return Err(TranslationError::InterchangeArtifactExpired);
        }

        let mut published = current;
        published.status = new_status.as_str().to_string();
        published.updated_at = now;
        artifact_record(published)
    }

    async fn write_artifact_document(
        &self,
        artifact: &exchange_job::Model,
        bytes: Vec<u8>,
    ) -> TranslationResult<()> {
        let path = artifact_path(artifact)?;
        let fenced = is_fenced_artifact_key(&artifact.object_key);
        let mut options = self.storage.put_options("application/json");
        if fenced {
            options.mode = PutMode::Create;
        }
        match self
            .storage
            .objects
            .put_opts(&path, Bytes::from(bytes).into(), options)
            .await
        {
            Ok(_) => {
                // A PUT acknowledgement is not the owner's byte evidence.
                self.load_document(artifact).await?;
                Ok(())
            }
            Err(
                object_store::Error::AlreadyExists { .. }
                | object_store::Error::Precondition { .. },
            ) if fenced => {
                // A previous attempt may have stored the original bytes but
                // lost its response. Verify them before publishing the row.
                self.load_document(artifact).await?;
                Ok(())
            }
            Err(error) => Err(storage_error(error)),
        }
    }

    async fn claim_import_processing(
        &self,
        model: exchange_job::Model,
        context: &PortContext,
        idempotency_key: &str,
        request_hash: &str,
    ) -> TranslationResult<ImportArtifactClaim> {
        let status = TranslationInterchangeArtifactStatus::parse(&model.status)?;
        let now = Utc::now().fixed_offset();
        if let Some(existing_key) = model.processing_idempotency_key.as_deref() {
            if model.processing_request_hash.as_deref() != Some(request_hash) {
                return Err(TranslationError::IdempotencyConflict);
            }
            if existing_key != idempotency_key
                || model.processed_by_actor_kind.as_deref()
                    != Some(actor_kind_value(&context.actor.kind))
                || model.processed_by_actor_id.as_deref() != Some(context.actor.id.as_str())
            {
                return Err(TranslationError::IdempotencyActorMismatch);
            }
            if status == TranslationInterchangeArtifactStatus::Completed {
                return Ok(ImportArtifactClaim::Completed(model));
            }
            if status == TranslationInterchangeArtifactStatus::Processing
                && processing_lease_active(&model, now)
            {
                return Err(TranslationError::InterchangeArtifactInProgress);
            }
        } else if status == TranslationInterchangeArtifactStatus::Completed {
            return Err(TranslationError::InterchangeArtifactAlreadyProcessed);
        }
        if status != TranslationInterchangeArtifactStatus::Ready
            && !(model.processing_idempotency_key.is_some()
                && matches!(
                    status,
                    TranslationInterchangeArtifactStatus::Processing
                        | TranslationInterchangeArtifactStatus::Failed
                ))
        {
            return Err(TranslationError::InterchangeArtifactNotReady);
        }
        let lease_expires_at = now + ChronoDuration::seconds(PROCESSING_LEASE_SECONDS);
        if model.expires_at <= lease_expires_at {
            return Err(TranslationError::InterchangeArtifactNotReady);
        }
        let lease_token = generate_id();
        let update = exchange_job::Entity::update_many()
            .col_expr(
                exchange_job::Column::Status,
                Expr::value(TranslationInterchangeArtifactStatus::Processing.as_str()),
            )
            .col_expr(
                exchange_job::Column::ProcessingIdempotencyKey,
                Expr::value(idempotency_key.to_string()),
            )
            .col_expr(
                exchange_job::Column::ProcessingRequestHash,
                Expr::value(request_hash.to_string()),
            )
            .col_expr(
                exchange_job::Column::ProcessedByActorKind,
                Expr::value(actor_kind_value(&context.actor.kind)),
            )
            .col_expr(
                exchange_job::Column::ProcessedByActorId,
                Expr::value(context.actor.id.clone()),
            )
            .col_expr(
                exchange_job::Column::ProcessingLeaseToken,
                Expr::value(Some(lease_token)),
            )
            .col_expr(
                exchange_job::Column::ProcessingLeaseExpiresAt,
                Expr::value(Some(lease_expires_at)),
            )
            .col_expr(exchange_job::Column::UpdatedAt, Expr::value(now))
            .filter(exchange_job::Column::TenantId.eq(model.tenant_id))
            .filter(exchange_job::Column::Id.eq(model.id))
            .filter(exchange_job::Column::Status.eq(model.status))
            .filter(
                Condition::any()
                    .add(exchange_job::Column::ProcessingLeaseExpiresAt.is_null())
                    .add(exchange_job::Column::ProcessingLeaseExpiresAt.lte(now)),
            )
            .exec(&self.database)
            .await?;
        if update.rows_affected != 1 {
            return Err(TranslationError::InterchangeArtifactInProgress);
        }
        let claimed = exchange_job::Entity::find_by_id(model.id)
            .filter(exchange_job::Column::TenantId.eq(model.tenant_id))
            .one(&self.database)
            .await?
            .ok_or(TranslationError::InterchangeArtifactNotFound)?;
        Ok(ImportArtifactClaim::Processing {
            model: claimed,
            lease_token,
        })
    }

    async fn complete_import_processing(
        &self,
        tenant_id: Uuid,
        artifact_id: Uuid,
        lease_token: Uuid,
        report: TranslationInterchangeConflictReport,
    ) -> TranslationResult<TranslationInterchangeArtifactRecord> {
        let now = Utc::now().fixed_offset();
        let report_json = serde_json::to_value(report)?;
        let update = exchange_job::Entity::update_many()
            .col_expr(
                exchange_job::Column::Status,
                Expr::value(TranslationInterchangeArtifactStatus::Completed.as_str()),
            )
            .col_expr(exchange_job::Column::Report, Expr::value(report_json))
            .col_expr(
                exchange_job::Column::ProcessingLeaseToken,
                Expr::value(Option::<Uuid>::None),
            )
            .col_expr(
                exchange_job::Column::ProcessingLeaseExpiresAt,
                Expr::value(Option::<DateTime<FixedOffset>>::None),
            )
            .col_expr(exchange_job::Column::ProcessedAt, Expr::value(Some(now)))
            .col_expr(exchange_job::Column::UpdatedAt, Expr::value(now))
            .filter(exchange_job::Column::TenantId.eq(tenant_id))
            .filter(exchange_job::Column::Id.eq(artifact_id))
            .filter(
                exchange_job::Column::Status
                    .eq(TranslationInterchangeArtifactStatus::Processing.as_str()),
            )
            .filter(exchange_job::Column::ProcessingLeaseToken.eq(lease_token))
            .filter(exchange_job::Column::ExpiresAt.gt(now))
            .exec(&self.database)
            .await?;
        if update.rows_affected != 1 {
            let current = exchange_job::Entity::find_by_id(artifact_id)
                .filter(exchange_job::Column::TenantId.eq(tenant_id))
                .one(&self.database)
                .await?
                .ok_or(TranslationError::InterchangeArtifactNotFound)?;
            if current.expires_at <= now {
                expire_interchange_artifact(&self.database, &self.storage, &current).await?;
                return Err(TranslationError::InterchangeArtifactExpired);
            }
            return Err(TranslationError::WorkflowRevisionConflict);
        }
        let completed = exchange_job::Entity::find_by_id(artifact_id)
            .filter(exchange_job::Column::TenantId.eq(tenant_id))
            .one(&self.database)
            .await?
            .ok_or(TranslationError::InterchangeArtifactNotFound)?;
        artifact_record(completed)
    }

    async fn process_import_document(
        &self,
        context: &PortContext,
        artifact_id: Uuid,
        document: TranslationInterchangeDocument,
    ) -> TranslationResult<TranslationInterchangeConflictReport> {
        let total_items = u16::try_from(document.items.len()).map_err(|_| {
            TranslationError::InvalidRequest(
                "translation interchange import exceeds the report item bound".to_string(),
            )
        })?;
        let mut report = TranslationInterchangeConflictReport {
            total_items,
            accepted_items: 0,
            conflict_items: 0,
            rejected_items: 0,
            outcomes: Vec::with_capacity(document.items.len()),
        };
        for item in document.items {
            let item_id = item.item_id;
            let values = item
                .fields
                .into_iter()
                .filter_map(|field| {
                    field.proposed_value.map(|value| ProposalValue {
                        key: field.key,
                        value,
                    })
                })
                .collect::<Vec<_>>();
            if values.is_empty() {
                report.rejected_items += 1;
                report.outcomes.push(TranslationInterchangeItemOutcome {
                    item_id,
                    status: "missing_proposed_values".to_string(),
                });
                continue;
            }
            let child_context = child_context(context, artifact_id, item_id)?;
            match self
                .interchange
                .import_item(
                    child_context,
                    ImportTranslationItemInput {
                        schema_version: document.schema_version,
                        job_id: document.job_id,
                        item_id,
                        identity: item.identity,
                        source_digest: item.source_digest,
                        values,
                    },
                )
                .await
            {
                Ok(_) => {
                    report.accepted_items += 1;
                    report.outcomes.push(TranslationInterchangeItemOutcome {
                        item_id,
                        status: "imported".to_string(),
                    });
                }
                Err(TranslationError::WorkflowRevisionConflict) => {
                    report.conflict_items += 1;
                    report.outcomes.push(TranslationInterchangeItemOutcome {
                        item_id,
                        status: "source_conflict".to_string(),
                    });
                }
                // An infrastructure failure is not an item rejection. The same
                // artifact key can retry, replaying any committed child proposals.
                Err(
                    error @ TranslationError::Provider {
                        retryable: true, ..
                    },
                )
                | Err(error @ TranslationError::Database(_))
                | Err(error @ TranslationError::Event(_))
                | Err(error @ TranslationError::Serialization(_)) => return Err(error),
                Err(_) => {
                    report.rejected_items += 1;
                    report.outcomes.push(TranslationInterchangeItemOutcome {
                        item_id,
                        status: "rejected".to_string(),
                    });
                }
            }
        }
        Ok(report)
    }

    async fn load_active_artifact(
        &self,
        tenant_id: Uuid,
        artifact_id: Uuid,
    ) -> TranslationResult<exchange_job::Model> {
        let model = exchange_job::Entity::find_by_id(artifact_id)
            .filter(exchange_job::Column::TenantId.eq(tenant_id))
            .one(&self.database)
            .await?
            .ok_or(TranslationError::InterchangeArtifactNotFound)?;
        active_artifact_status(&model, Utc::now().fixed_offset())?;
        Ok(model)
    }

    async fn load_document(
        &self,
        model: &exchange_job::Model,
    ) -> TranslationResult<TranslationInterchangeDocument> {
        artifact_length(model)?;
        let path = artifact_path(model)?;
        let result = self
            .storage
            .objects
            .get(&path)
            .await
            .map_err(storage_error)?;
        verified_artifact_document(model, &path, result).await
    }

    async fn mark_import_failed(
        &self,
        tenant_id: Uuid,
        artifact_id: Uuid,
        lease_token: Uuid,
    ) -> TranslationResult<()> {
        exchange_job::Entity::update_many()
            .col_expr(
                exchange_job::Column::Status,
                Expr::value(TranslationInterchangeArtifactStatus::Failed.as_str()),
            )
            .col_expr(
                exchange_job::Column::ProcessingLeaseToken,
                Expr::value(Option::<Uuid>::None),
            )
            .col_expr(
                exchange_job::Column::ProcessingLeaseExpiresAt,
                Expr::value(Option::<DateTime<FixedOffset>>::None),
            )
            .col_expr(
                exchange_job::Column::UpdatedAt,
                Expr::value(Utc::now().fixed_offset()),
            )
            .filter(exchange_job::Column::TenantId.eq(tenant_id))
            .filter(exchange_job::Column::Id.eq(artifact_id))
            .filter(
                exchange_job::Column::Status
                    .eq(TranslationInterchangeArtifactStatus::Processing.as_str()),
            )
            .filter(exchange_job::Column::ProcessingLeaseToken.eq(lease_token))
            .exec(&self.database)
            .await?;
        Ok(())
    }

    async fn expire_due_artifacts(&self, tenant_id: Uuid) -> TranslationResult<()> {
        let due = due_interchange_artifacts(
            &self.database,
            Some(tenant_id),
            EXPIRED_ARTIFACTS_PER_OPERATION,
        )
        .await?;
        for model in due {
            match expire_interchange_artifact(&self.database, &self.storage, &model).await {
                Ok(_) => {}
                // Corrupt metadata belongs to this expired artifact, not to
                // the independent foreground command. Cleanup already
                // recorded the failure and rotated the row for retry.
                Err(error) if is_artifact_integrity_error(&error) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

#[cfg(feature = "runtime")]
pub(crate) async fn next_expired_interchange_artifact(
    database: &DatabaseConnection,
) -> TranslationResult<Option<exchange_job::Model>> {
    Ok(due_interchange_artifacts(database, None, 1)
        .await?
        .into_iter()
        .next())
}

/// Returns false when storage cleanup remains pending; a stale selection
/// that no longer authorizes work is a successful no-op.
pub(crate) async fn expire_interchange_artifact(
    database: &DatabaseConnection,
    storage: &StorageRuntime,
    model: &exchange_job::Model,
) -> TranslationResult<bool> {
    let now = Utc::now().fixed_offset();
    // Never use a persisted string as authority to overwrite/delete bytes.
    let path = match artifact_path(model) {
        Ok(path) => path,
        Err(error) => {
            // Rotate corrupt rows without modifying their lifecycle or
            // touching storage. Preserve the operator repair evidence.
            let attempt = exchange_job::Entity::update_many()
                .col_expr(exchange_job::Column::UpdatedAt, Expr::value(now))
                .filter(exchange_job::Column::TenantId.eq(model.tenant_id))
                .filter(exchange_job::Column::Id.eq(model.id))
                .filter(exchange_job::Column::ObjectKey.eq(model.object_key.as_str()))
                .filter(exchange_job::Column::ExpiresAt.lte(now))
                .filter(exchange_job::Column::StorageDeletedAt.is_null())
                .exec(database)
                .await?;
            if attempt.rows_affected == 0 {
                return Ok(true);
            }
            observability::record_interchange_expiry_cleanup(false);
            tracing::warn!(
                tenant_id = %model.tenant_id,
                artifact_id = %model.id,
                "translation artifact expiry rejected invalid object identity"
            );
            return Err(error);
        }
    };
    let transition = exchange_job::Entity::update_many()
        .col_expr(
            exchange_job::Column::Status,
            Expr::value(TranslationInterchangeArtifactStatus::Expired.as_str()),
        )
        .col_expr(
            exchange_job::Column::ProcessingLeaseToken,
            Expr::value(Option::<Uuid>::None),
        )
        .col_expr(
            exchange_job::Column::ProcessingLeaseExpiresAt,
            Expr::value(Option::<DateTime<FixedOffset>>::None),
        )
        .col_expr(exchange_job::Column::UpdatedAt, Expr::value(now))
        .filter(exchange_job::Column::TenantId.eq(model.tenant_id))
        .filter(exchange_job::Column::Id.eq(model.id))
        .filter(exchange_job::Column::ObjectKey.eq(model.object_key.as_str()))
        .filter(exchange_job::Column::ExpiresAt.lte(now))
        .filter(exchange_job::Column::StorageDeletedAt.is_null())
        .exec(database)
        .await?;
    if transition.rows_affected == 0 {
        return Ok(true);
    }
    let cleared = tokio::time::timeout(ARTIFACT_PUT_TIMEOUT, async {
        if is_fenced_artifact_key(&model.object_key) {
            // Replace content, but keep the name occupied. A backend still
            // completing an earlier create-only write cannot restore bytes.
            if storage
                .objects
                .put_opts(
                    &path,
                    Bytes::new().into(),
                    storage.put_options("application/octet-stream"),
                )
                .await
                .is_err()
            {
                return false;
            }
            // Observe the marker before treating private content as cleared.
            matches!(storage.objects.head(&path).await, Ok(meta) if meta.size == 0)
        } else {
            if !matches!(
                storage.objects.delete(&path).await,
                Ok(()) | Err(object_store::Error::NotFound { .. })
            ) {
                return false;
            }
            matches!(
                storage.objects.head(&path).await,
                Err(object_store::Error::NotFound { .. })
            )
        }
    })
    .await;
    match cleared {
        Ok(true) => {
            let confirmed_at = Utc::now().fixed_offset();
            let completion = exchange_job::Entity::update_many()
                .col_expr(
                    exchange_job::Column::StorageDeletedAt,
                    Expr::value(Some(confirmed_at)),
                )
                .col_expr(exchange_job::Column::UpdatedAt, Expr::value(confirmed_at))
                .filter(exchange_job::Column::TenantId.eq(model.tenant_id))
                .filter(exchange_job::Column::Id.eq(model.id))
                .filter(exchange_job::Column::ObjectKey.eq(model.object_key.as_str()))
                .filter(
                    exchange_job::Column::Status
                        .eq(TranslationInterchangeArtifactStatus::Expired.as_str()),
                )
                .filter(exchange_job::Column::StorageDeletedAt.is_null())
                .exec(database)
                .await?;
            if completion.rows_affected == 1 {
                observability::record_interchange_expiry_cleanup(true);
            }
            Ok(true)
        }
        Ok(false) | Err(_) => {
            observability::record_interchange_expiry_cleanup(false);
            Ok(false)
        }
    }
}

/// Only the exact owner-generated key for this row is a valid locator.
/// Keep historical keys readable without treating arbitrary prefixes as
/// authority to read, overwrite or delete an unrelated object.
fn artifact_path(model: &exchange_job::Model) -> TranslationResult<Path> {
    let namespace = match model.object_key.split('/').next() {
        Some(FENCED_ARTIFACT_NAMESPACE) => FENCED_ARTIFACT_NAMESPACE,
        Some(LEGACY_ARTIFACT_NAMESPACE) => LEGACY_ARTIFACT_NAMESPACE,
        _ => return Err(artifact_integrity_error()),
    };
    let expected = ObjectKey::chronological(
        namespace,
        ObjectZone::Objects,
        ObjectScope::Tenant(model.tenant_id),
        model.created_at.with_timezone(&Utc),
        model.id,
        "json",
    )
    .map_err(|_| artifact_integrity_error())?;
    if model.object_key != expected.to_string() {
        return Err(artifact_integrity_error());
    }
    Ok(expected.into_path())
}

fn is_fenced_artifact_key(key: &str) -> bool {
    key.split('/').next() == Some(FENCED_ARTIFACT_NAMESPACE)
}

async fn due_interchange_artifacts(
    database: &DatabaseConnection,
    tenant_id: Option<Uuid>,
    limit: u64,
) -> TranslationResult<Vec<exchange_job::Model>> {
    let now = Utc::now().fixed_offset();
    let mut query = exchange_job::Entity::find()
        .filter(exchange_job::Column::ExpiresAt.lte(now))
        .filter(exchange_job::Column::StorageDeletedAt.is_null());
    if let Some(tenant_id) = tenant_id {
        query = query.filter(exchange_job::Column::TenantId.eq(tenant_id));
    }
    Ok(query
        // Every attempt advances UpdatedAt, including rejected metadata.
        // Do not let a single uncleanable object monopolize the bounded scan.
        .order_by_asc(exchange_job::Column::UpdatedAt)
        .order_by_asc(exchange_job::Column::ExpiresAt)
        .order_by_asc(exchange_job::Column::Id)
        .limit(limit)
        .all(database)
        .await?)
}

fn artifact_length(model: &exchange_job::Model) -> TranslationResult<usize> {
    usize::try_from(model.content_length)
        .ok()
        .filter(|length| (1..=MAX_INTERCHANGE_ARTIFACT_BYTES).contains(length))
        .ok_or_else(artifact_integrity_error)
}

// Check metadata on the GET supplying the body, not an earlier HEAD.
async fn verified_artifact_document(
    model: &exchange_job::Model,
    path: &Path,
    result: object_store::GetResult,
) -> TranslationResult<TranslationInterchangeDocument> {
    let expected = artifact_length(model)?;
    if result.meta.location != *path {
        return Err(artifact_integrity_error());
    }
    let bytes = read_artifact_bytes(result, expected).await?;
    if hex::encode(Sha256::digest(&bytes)) != model.checksum_sha256 {
        return Err(artifact_integrity_error());
    }
    serde_json::from_slice(&bytes).map_err(TranslationError::from)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InterchangeReferenceFinding {
    PublishedVerified,
    ClearedVerified,
    Missing,
    InvalidMetadata,
    PayloadMismatch,
    ProbeUnavailable,
    PublicationUnresolved,
    ProcessingUnresolved,
    CleanupUnresolved,
}

/// Redacted, read-only evidence for a single tenant's interchange artifacts.
/// It does not certify tenant enumeration, job execution or serving admission.
#[derive(Debug, Serialize)]
pub struct TranslationInterchangeReferenceVerification {
    pub tenant_id: Uuid,
    pub root_device: Option<u64>,
    pub root_inode: Option<u64>,
    pub recovery_observation: Option<RestoredOwnerReferenceObservation>,
    pub inspected: u64,
    pub findings: BTreeMap<InterchangeReferenceFinding, u64>,
    pub references_match: bool,
    pub serving_authorized: bool,
}

async fn inspect_interchange_reference(
    storage: &StorageRuntime,
    row: &exchange_job::Model,
    owner: Option<&job::Model>,
) -> InterchangeReferenceFinding {
    use InterchangeReferenceFinding as Finding;
    use TranslationInterchangeArtifactStatus as Status;
    let Some(owner) = owner else {
        return Finding::InvalidMetadata;
    };
    let Ok(status) = Status::parse(&row.status) else {
        return Finding::InvalidMetadata;
    };
    if owner.tenant_id != row.tenant_id
        || owner.id != row.job_id
        || TranslationInterchangeDirection::parse(&row.direction).is_err()
    {
        return Finding::InvalidMetadata;
    }
    let Ok(path) = artifact_path(row) else {
        return Finding::InvalidMetadata;
    };
    #[cfg(unix)]
    if storage
        .inspect_local_cleanup_paths(std::slice::from_ref(&path))
        .await
        .is_err()
    {
        return Finding::InvalidMetadata;
    }
    if status == Status::Expired && row.storage_deleted_at.is_none() {
        return Finding::CleanupUnresolved;
    }
    if (status != Status::Expired && row.storage_deleted_at.is_some())
        || row.storage_deleted_at.is_some_and(|at| at < row.expires_at)
    {
        return Finding::InvalidMetadata;
    }
    if status != Status::Expired && !has_published_document(row, status) {
        return Finding::PublicationUnresolved;
    }
    if status != Status::Expired && artifact_length(row).is_err() {
        return Finding::InvalidMetadata;
    }
    let observation = tokio::time::timeout(ARTIFACT_PUT_TIMEOUT, async {
        let result = match storage.objects.get(&path).await {
            Ok(result) => result,
            Err(object_store::Error::NotFound { .. })
                if status == Status::Expired && !is_fenced_artifact_key(&row.object_key) =>
            {
                return Finding::ClearedVerified;
            }
            Err(object_store::Error::NotFound { .. }) => return Finding::Missing,
            Err(_) => return Finding::ProbeUnavailable,
        };
        if status == Status::Expired {
            // Fenced cleanup retains exactly one zero-byte object. Legacy
            // cleanup must leave no object at all. Never restore old bytes.
            if !is_fenced_artifact_key(&row.object_key)
                || result.meta.location != path
                || result.meta.size != 0
                || result.range != (0..0)
            {
                return Finding::PayloadMismatch;
            }
            let mut stream = result.into_stream();
            while let Some(chunk) = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
                match chunk {
                    Ok(bytes) if bytes.is_empty() => {}
                    Ok(_) => return Finding::PayloadMismatch,
                    Err(_) => return Finding::ProbeUnavailable,
                }
            }
            return Finding::ClearedVerified;
        }
        let document = match verified_artifact_document(row, &path, result).await {
            Ok(document) => document,
            Err(TranslationError::Provider {
                retryable: true, ..
            }) => return Finding::ProbeUnavailable,
            Err(_) => return Finding::PayloadMismatch,
        };
        if document.schema_version != INTERCHANGE_SCHEMA_VERSION
            || document.job_id != owner.id
            || document.source_locale.as_str() != owner.source_locale
            || document.target_locale.as_str() != owner.target_locale
        {
            return Finding::InvalidMetadata;
        }
        if status == Status::Processing {
            Finding::ProcessingUnresolved
        } else {
            Finding::PublishedVerified
        }
    })
    .await;
    observation.unwrap_or(Finding::ProbeUnavailable)
}

/// Enumerate all persisted interchange rows of the explicit tenant in bounded
/// keyset pages; missing Storage objects cannot vanish from a LIST. The caller
/// fences writers and mounts for the observation. No expiry or import runs.
pub async fn verify_interchange_storage_references(
    database: &DatabaseConnection,
    storage: &StorageRuntime,
    tenant_id: Uuid,
) -> TranslationResult<TranslationInterchangeReferenceVerification> {
    if tenant_id.is_nil() {
        return Err(TranslationError::InvalidTenantId);
    }
    storage.verify_original_backend().map_err(storage_error)?;
    #[cfg(unix)]
    let placement = storage.local_storage_placement().map_err(storage_error)?;
    #[cfg(unix)]
    let (root_device, root_inode) = (Some(placement.device), Some(placement.inode));
    #[cfg(not(unix))]
    let (root_device, root_inode) = (None, None);
    let tx = if database.get_database_backend() == DbBackend::Postgres {
        database
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?
    } else {
        database.begin().await?
    };
    let result: TranslationResult<TranslationInterchangeReferenceVerification> = async {
        let observed_database = if database.get_database_backend() == DbBackend::Postgres {
            Some(observe_restored_database(&tx).await?)
        } else {
            None
        };
        let mut report = TranslationInterchangeReferenceVerification {
            tenant_id,
            root_device,
            root_inode,
            recovery_observation: None,
            inspected: 0,
            findings: BTreeMap::new(),
            references_match: false,
            serving_authorized: false,
        };
        let mut cursor = None;
        loop {
            let mut query = exchange_job::Entity::find()
                .filter(exchange_job::Column::TenantId.eq(tenant_id))
                .order_by_asc(exchange_job::Column::Id)
                .limit(100);
            if let Some(id) = cursor {
                query = query.filter(exchange_job::Column::Id.gt(id));
            }
            let rows = query.all(&tx).await?;
            if rows.is_empty() {
                break;
            }
            let owners = job::Entity::find()
                .filter(job::Column::TenantId.eq(tenant_id))
                .filter(job::Column::Id.is_in(rows.iter().map(|row| row.job_id)))
                .all(&tx)
                .await?
                .into_iter()
                .map(|owner| (owner.id, owner))
                .collect::<BTreeMap<_, _>>();
            for row in &rows {
                let finding =
                    inspect_interchange_reference(storage, row, owners.get(&row.job_id)).await;
                report.inspected = report.inspected.checked_add(1).ok_or_else(|| {
                    TranslationError::InvalidRequest("interchange reference count exceeded".into())
                })?;
                *report.findings.entry(finding).or_default() += 1;
            }
            cursor = rows.last().map(|row| row.id);
        }
        #[cfg(unix)]
        if storage.local_storage_placement().map_err(storage_error)? != placement {
            return Err(storage_unavailable());
        }
        report.references_match = report.findings.iter().all(|(finding, _)| {
            matches!(
                finding,
                InterchangeReferenceFinding::PublishedVerified
                    | InterchangeReferenceFinding::ClearedVerified
            )
        });
        if let (Some(database), Some(root_device), Some(root_inode)) =
            (observed_database, root_device, root_inode)
        {
            report.recovery_observation = Some(RestoredOwnerReferenceObservation {
                owner: "translation".to_owned(),
                tenant_id,
                database,
                root_device,
                root_inode,
                verified: report.references_match,
            });
        }
        Ok(report)
    }
    .await;
    match result {
        Ok(report) => {
            tx.commit().await?;
            Ok(report)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}

/// Collect only the registered body length, rejecting an overlong chunk
/// before copying it. A GET's advertised metadata is not a memory bound.
async fn read_artifact_bytes(
    result: object_store::GetResult,
    expected: usize,
) -> TranslationResult<Vec<u8>> {
    if !(1..=MAX_INTERCHANGE_ARTIFACT_BYTES).contains(&expected)
        || result.meta.size != expected as u64
        || result.range != (0..expected as u64)
    {
        return Err(artifact_integrity_error());
    }
    let mut bytes = Vec::with_capacity(expected);
    let mut stream = result.into_stream();
    while let Some(chunk) = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
        let chunk = chunk.map_err(storage_error)?;
        if chunk.len() > expected - bytes.len() {
            return Err(artifact_integrity_error());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() != expected {
        return Err(artifact_integrity_error());
    }
    Ok(bytes)
}

fn serialize_document(document: &TranslationInterchangeDocument) -> TranslationResult<Vec<u8>> {
    let bytes = serde_json::to_vec(document)?;
    if bytes.len() > MAX_INTERCHANGE_ARTIFACT_BYTES {
        return Err(TranslationError::InvalidRequest(format!(
            "translation interchange artifact exceeds the {MAX_INTERCHANGE_ARTIFACT_BYTES}-byte bound",
        )));
    }
    Ok(bytes)
}

/// Parses a bounded JSON document supplied for a private interchange artifact.
///
/// Transport adapters use this parser before constructing the domain input so
/// malformed client payloads reach the shared public-error classifier without
/// exposing parser details.
pub fn parse_artifact_document(value: &str) -> TranslationResult<TranslationInterchangeDocument> {
    if value.len() > MAX_INTERCHANGE_ARTIFACT_BYTES {
        return Err(TranslationError::InvalidRequest(format!(
            "translation interchange artifact exceeds the {MAX_INTERCHANGE_ARTIFACT_BYTES}-byte bound",
        )));
    }
    serde_json::from_str(value).map_err(|_| {
        TranslationError::InvalidRequest(
            "translation interchange artifact document is invalid".to_string(),
        )
    })
}

fn validate_import_document(
    document: &TranslationInterchangeDocument,
    job: &job::Model,
) -> TranslationResult<()> {
    if document.schema_version != INTERCHANGE_SCHEMA_VERSION
        || document.job_id != job.id
        || document.source_locale.as_str() != job.source_locale.as_str()
        || document.target_locale.as_str() != job.target_locale.as_str()
    {
        return Err(TranslationError::InvalidRequest(
            "translation interchange import document does not match its artifact job".to_string(),
        ));
    }
    if document.items.is_empty()
        || document.items.len() > usize::from(MAX_INTERCHANGE_ARTIFACT_LIST_LIMIT)
    {
        return Err(TranslationError::InvalidRequest(format!(
            "translation interchange import document must contain between 1 and {MAX_INTERCHANGE_ARTIFACT_LIST_LIMIT} items",
        )));
    }
    let mut item_ids = BTreeSet::new();
    for item in &document.items {
        if !item_ids.insert(item.item_id) {
            return Err(TranslationError::InvalidRequest(
                "translation interchange import document contains a duplicate item".to_string(),
            ));
        }
        let mut keys = BTreeSet::new();
        if item
            .fields
            .iter()
            .any(|field| !keys.insert(field.key.as_str()))
        {
            return Err(TranslationError::InvalidRequest(
                "translation interchange import item contains a duplicate field".to_string(),
            ));
        }
    }
    Ok(())
}

fn validate_expiry(expires_in_seconds: u32) -> TranslationResult<()> {
    if !(MIN_INTERCHANGE_ARTIFACT_EXPIRY_SECONDS..=MAX_INTERCHANGE_ARTIFACT_EXPIRY_SECONDS)
        .contains(&expires_in_seconds)
    {
        return Err(TranslationError::InvalidRequest(format!(
            "translation interchange artifact expiry must be between {MIN_INTERCHANGE_ARTIFACT_EXPIRY_SECONDS} and {MAX_INTERCHANGE_ARTIFACT_EXPIRY_SECONDS} seconds",
        )));
    }
    Ok(())
}

fn active_artifact_status(
    model: &exchange_job::Model,
    now: DateTime<FixedOffset>,
) -> TranslationResult<TranslationInterchangeArtifactStatus> {
    let status = TranslationInterchangeArtifactStatus::parse(&model.status)?;
    if status == TranslationInterchangeArtifactStatus::Expired || model.expires_at <= now {
        return Err(TranslationError::InterchangeArtifactExpired);
    }
    Ok(status)
}

fn has_published_document(
    model: &exchange_job::Model,
    status: TranslationInterchangeArtifactStatus,
) -> bool {
    matches!(
        status,
        TranslationInterchangeArtifactStatus::Ready
            | TranslationInterchangeArtifactStatus::Processing
            | TranslationInterchangeArtifactStatus::Completed
    ) || (status == TranslationInterchangeArtifactStatus::Failed
        && model.processing_idempotency_key.is_some())
}

fn processing_lease_active(model: &exchange_job::Model, now: DateTime<FixedOffset>) -> bool {
    model.processing_lease_token.is_some()
        && model
            .processing_lease_expires_at
            .is_some_and(|expires_at| expires_at > now)
}

fn authorize(
    context: &PortContext,
    action: Action,
    policy: PortCallPolicy,
) -> TranslationResult<Uuid> {
    context.require_policy(policy)?;
    let security = SecurityContext::try_from_port_context(context)?;
    if security.get_scope(Resource::Translations, action) == PermissionScope::None {
        return Err(TranslationError::Forbidden);
    }
    Uuid::parse_str(&context.tenant_id).map_err(|_| TranslationError::InvalidTenantId)
}

fn idempotency_key(context: &PortContext) -> TranslationResult<String> {
    Ok(crate::idempotency::IdempotencyKey::require(context)?.into_string())
}

fn child_context(
    context: &PortContext,
    artifact_id: Uuid,
    item_id: Uuid,
) -> TranslationResult<PortContext> {
    let digest = hash_manifest(&(artifact_id, item_id))?;
    let mut child = context.clone();
    child.causation_id = Some(context.correlation_id.clone());
    child.idempotency_key = Some(format!("translation-interchange-item:{digest}"));
    Ok(child)
}

async fn ensure_job(
    database: &DatabaseConnection,
    tenant_id: Uuid,
    job_id: Uuid,
) -> TranslationResult<job::Model> {
    job::Entity::find_by_id(job_id)
        .filter(job::Column::TenantId.eq(tenant_id))
        .one(database)
        .await?
        .ok_or(TranslationError::JobNotFound)
}

async fn find_by_idempotency(
    database: &DatabaseConnection,
    tenant_id: Uuid,
    idempotency_key: &str,
) -> TranslationResult<Option<exchange_job::Model>> {
    Ok(exchange_job::Entity::find()
        .filter(exchange_job::Column::TenantId.eq(tenant_id))
        .filter(exchange_job::Column::IdempotencyKey.eq(idempotency_key))
        .one(database)
        .await?)
}

fn verify_creation_replay(
    model: &exchange_job::Model,
    context: &PortContext,
    request_hash: &str,
) -> TranslationResult<()> {
    if model.request_hash != request_hash {
        return Err(TranslationError::IdempotencyConflict);
    }
    if model.created_by_actor_kind != actor_kind_value(&context.actor.kind)
        || model.created_by_actor_id != context.actor.id
    {
        return Err(TranslationError::IdempotencyActorMismatch);
    }
    Ok(())
}

fn artifact_record(
    model: exchange_job::Model,
) -> TranslationResult<TranslationInterchangeArtifactRecord> {
    let report = if model.report.is_null() {
        None
    } else {
        Some(serde_json::from_value(model.report)?)
    };
    Ok(TranslationInterchangeArtifactRecord {
        id: model.id,
        job_id: model.job_id,
        direction: TranslationInterchangeDirection::parse(&model.direction)?,
        status: TranslationInterchangeArtifactStatus::parse(&model.status)?,
        content_length: u64::try_from(model.content_length).map_err(|_| {
            TranslationError::InvalidRequest(
                "translation interchange artifact has an invalid byte length".to_string(),
            )
        })?,
        checksum_sha256: model.checksum_sha256,
        expires_at: model.expires_at,
        processed_at: model.processed_at,
        report,
        created_at: model.created_at,
        updated_at: model.updated_at,
    })
}

pub(crate) fn is_artifact_integrity_error(error: &TranslationError) -> bool {
    matches!(
        error,
        TranslationError::Provider { code, retryable: false, .. }
            if code == "translation.interchange.artifact_integrity"
    )
}

fn artifact_integrity_error() -> TranslationError {
    TranslationError::Provider {
        code: "translation.interchange.artifact_integrity".to_string(),
        message: "translation interchange artifact integrity validation failed".to_string(),
        retryable: false,
    }
}

fn storage_error(_error: object_store::Error) -> TranslationError {
    storage_unavailable()
}

fn storage_unavailable() -> TranslationError {
    TranslationError::Provider {
        code: "translation.interchange.storage_unavailable".to_string(),
        message: "translation interchange storage is temporarily unavailable".to_string(),
        retryable: true,
    }
}

#[cfg(test)]
mod bounded_read_tests {
    use super::*;

    #[tokio::test]
    async fn artifact_body_must_match_advertised_length() {
        let store = object_store::memory::InMemory::new();
        let path = Path::from("artifact.json");
        store
            .put(&path, Bytes::from_static(b"{}").into())
            .await
            .unwrap();

        let exact = store.get(&path).await.unwrap();
        assert_eq!(read_artifact_bytes(exact, 2).await.unwrap(), b"{}");

        // Model a backend whose GET headers agree with owner metadata but
        // whose stream contains either excess or insufficient bytes.
        for advertised in [1usize, 3] {
            let mut result = store.get(&path).await.unwrap();
            result.meta.size = advertised as u64;
            result.range = 0..advertised as u64;
            let error = read_artifact_bytes(result, advertised).await.unwrap_err();
            assert!(is_artifact_integrity_error(&error));
        }
    }

    #[tokio::test]
    async fn artifact_body_rejects_out_of_bounds_size_and_range() {
        let store = object_store::memory::InMemory::new();
        let path = Path::from("artifact.json");
        store
            .put(&path, Bytes::from_static(b"{}").into())
            .await
            .unwrap();
        for expected in [0, MAX_INTERCHANGE_ARTIFACT_BYTES + 1] {
            let mut result = store.get(&path).await.unwrap();
            result.meta.size = expected as u64;
            result.range = 0..expected as u64;
            let error = read_artifact_bytes(result, expected).await.unwrap_err();
            assert!(is_artifact_integrity_error(&error));
        }
        let mut result = store.get(&path).await.unwrap();
        result.range = 1..2;
        let error = read_artifact_bytes(result, 2).await.unwrap_err();
        assert!(is_artifact_integrity_error(&error));
    }
}
