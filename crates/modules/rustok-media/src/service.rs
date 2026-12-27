use chrono::Utc;
use object_store::{ObjectStoreExt, PutMode, path::Path};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, DbBackend, EntityTrait, ExprTrait, PaginatorTrait, QueryFilter,
    QueryOrder, QuerySelect, Set, Statement, TransactionTrait,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use rustok_core::generate_id;
use rustok_storage::{ObjectKey, ObjectScope, ObjectZone, StorageRuntime};

use crate::{
    dto::{
        ApplyExactMediaTranslationInput, CreateRenditionInput, DEFAULT_MAX_SIZE,
        MediaAssetReference, MediaAssetReferenceInput, MediaAssetSummary, MediaItem,
        MediaReconciliationReport, MediaRenditionItem, MediaTranslationItem,
        PrepareUploadSessionInput, PreparedUploadSession, UploadInput, UpsertTranslationInput,
    },
    entities::{
        asset::{ActiveModel as AssetActiveModel, Column as AssetCol, Entity as AssetEntity},
        asset_reference::{
            ActiveModel as AssetReferenceActiveModel, Column as AssetReferenceCol,
            Entity as AssetReferenceEntity,
        },
        blob::{self, ActiveModel as BlobActiveModel, Column as BlobCol, Entity as BlobEntity},
        media_translation::{
            ActiveModel as TranslationActiveModel, Column as TransCol, Entity as TransEntity,
        },
        object_write_intent::{
            ActiveModel as WriteIntentActiveModel, Column as WriteIntentCol,
            Entity as WriteIntentEntity,
        },
        rendition::{
            ActiveModel as RenditionActiveModel, Column as RenditionCol, Entity as RenditionEntity,
        },
        upload_session::{
            ActiveModel as UploadSessionActiveModel, Column as UploadSessionCol,
            Entity as UploadSessionEntity,
        },
    },
    error::{MediaError, Result},
    image::{ImageProcessingLimits, ImageWorker},
    lifecycle::{AssetState, BlobState, RenditionState, UploadState},
    translation_evidence::{TranslationChangeEvidence, record_translation_change_in_transaction},
};

/// Read an exact full object into an owner-bounded buffer. Metadata alone
/// cannot limit the actual stream delivered by an object-store backend.
pub(crate) async fn read_exact_media_body(
    result: object_store::GetResult,
    expected: u64,
    mime_type: &str,
) -> Result<bytes::Bytes> {
    use tokio_stream::StreamExt;

    if expected > DEFAULT_MAX_SIZE {
        return Err(MediaError::FileTooLarge {
            size: expected,
            max: DEFAULT_MAX_SIZE,
        });
    }
    let mismatch = || MediaError::InvalidMediaContent {
        declared: mime_type.to_string(),
        reason: "object body does not match expected size or range".to_string(),
    };
    if expected == 0 || result.meta.size != expected || result.range != (0..expected) {
        return Err(mismatch());
    }
    let expected = usize::try_from(expected).map_err(|_| mismatch())?;
    let mut bytes = Vec::with_capacity(expected);
    let mut stream = result.into_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if chunk.len() > expected - bytes.len() {
            return Err(mismatch());
        }
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() != expected {
        return Err(mismatch());
    }
    Ok(bytes.into())
}

pub struct MediaService {
    db: DatabaseConnection,
    storage: StorageRuntime,
    image_worker: ImageWorker,
}

fn map_asset_reference_delete_error(error: sea_orm::DbErr, media_id: Uuid) -> MediaError {
    if error
        .to_string()
        .contains("media asset has retained references")
    {
        MediaError::AssetReferenced(media_id)
    } else {
        MediaError::Db(error)
    }
}

fn next_translation_revision(media_id: Uuid, locale: &str, revision: i64) -> Result<i64> {
    revision
        .checked_add(1)
        .ok_or_else(|| MediaError::TranslationRevisionExhausted {
            media_id,
            locale: locale.to_string(),
        })
}

fn filename_search_condition(search: &str) -> Result<Condition> {
    use sea_orm::sea_query::{Expr, Func, LikeExpr};

    if search.chars().take(256).count() > 255 || search.chars().any(char::is_control) {
        return Err(MediaError::InvalidFilenameSearch);
    }
    let mut pattern = String::with_capacity(search.len() + 2);
    pattern.push('%');
    for character in search.chars() {
        if matches!(character, '!' | '%' | '_') {
            pattern.push('!');
        }
        pattern.push(character);
    }
    pattern.push('%');

    let name = Expr::col((AssetEntity, AssetCol::OriginalName));
    // Keep an exact-case path for engines whose lower() only folds ASCII.
    Ok(Condition::any()
        .add(
            name.clone()
                .like(LikeExpr::new(pattern.clone()).escape('!')),
        )
        .add(Func::lower(name).like(LikeExpr::new(pattern.to_lowercase()).escape('!'))))
}

pub(crate) fn media_resource_revision(asset: &crate::entities::asset::Model) -> String {
    asset
        .updated_at
        .with_timezone(&Utc)
        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaReconciliationDecision {
    Healthy,
    MarkMissing,
    RetryLater,
}

pub use rustok_media_ports::MediaUsageSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VerifiedMediaType {
    mime_type: &'static str,
    extension: &'static str,
}

pub async fn load_media_usage_snapshot(
    db: &DatabaseConnection,
    tenant_id: Uuid,
) -> Result<MediaUsageSnapshot> {
    if tenant_id.is_nil() {
        return Err(MediaError::NilTenantId);
    }
    let file_count = AssetEntity::find()
        .filter(AssetCol::TenantId.eq(tenant_id))
        .filter(AssetCol::LifecycleState.eq(AssetState::Active.as_str()))
        .count(db)
        .await? as i64;

    let total_bytes = BlobEntity::find()
        .filter(BlobCol::TenantId.eq(tenant_id))
        .filter(BlobCol::State.eq(BlobState::Ready.as_str()))
        .select_only()
        // PostgreSQL SUM(bigint) returns numeric, not bigint. Keep the
        // signed 64-bit public contract explicit on both database backends.
        // An out-of-range sum must fail rather than truncate or saturate.
        .column_as(
            sea_orm::sea_query::Expr::cust("CAST(SUM(size) AS BIGINT)"),
            "total",
        )
        .into_tuple::<Option<i64>>()
        .one(db)
        .await?
        .flatten()
        .unwrap_or(0);

    Ok(MediaUsageSnapshot {
        tenant_id,
        file_count,
        total_bytes,
    })
}

fn classify_reconciliation_probe(
    result: &std::result::Result<object_store::ObjectMeta, object_store::Error>,
) -> MediaReconciliationDecision {
    match result {
        Ok(_) => MediaReconciliationDecision::Healthy,
        Err(object_store::Error::NotFound { .. }) => MediaReconciliationDecision::MarkMissing,
        Err(_) => MediaReconciliationDecision::RetryLater,
    }
}

// A probe is an observation of one row revision, not permission to overwrite
// the result of another worker or a later lifecycle transition.
fn reconciliation_snapshot(row: &blob::Model) -> Condition {
    Condition::all()
        .add(BlobCol::Id.eq(row.id))
        .add(BlobCol::TenantId.eq(row.tenant_id))
        .add(BlobCol::AssetId.eq(row.asset_id))
        .add(BlobCol::ObjectKey.eq(&row.object_key))
        .add(BlobCol::Size.eq(row.size))
        .add(BlobCol::ChecksumSha256.eq(&row.checksum_sha256))
        .add(BlobCol::State.eq(&row.state))
        .add(BlobCol::LastReconciledAt.eq(row.last_reconciled_at))
        .add(BlobCol::ReconcileAttempts.eq(row.reconcile_attempts))
}

// PostgreSQL timestamps have microsecond precision. Advance the observation
// even when two checks finish in the same tick or the host clock moves back.
fn next_reconciliation_time(row: &blob::Model) -> chrono::DateTime<chrono::FixedOffset> {
    let next = row
        .last_reconciled_at
        .checked_add_signed(chrono::Duration::microseconds(1))
        .unwrap_or(row.last_reconciled_at);
    std::cmp::max(Utc::now().fixed_offset(), next)
}

// Only deletions with no remaining blob work or retained references are
// eligible for the bounded finalization page. Both subqueries are scoped
// to the candidate owner, and the same predicate guards the state write.
fn asset_deletion_ready() -> Condition {
    use sea_orm::sea_query::{Expr, Query};

    let remaining_blobs = Query::select()
        .column(BlobCol::AssetId)
        .from(BlobEntity)
        .and_where(
            Expr::col((BlobEntity, BlobCol::TenantId)).equals((AssetEntity, AssetCol::TenantId)),
        )
        .and_where(Expr::col((BlobEntity, BlobCol::AssetId)).equals((AssetEntity, AssetCol::Id)))
        .and_where(BlobCol::State.ne(BlobState::Deleted.as_str()))
        .to_owned();
    let retained_refs = Query::select()
        .column(AssetReferenceCol::MediaId)
        .from(AssetReferenceEntity)
        .and_where(
            Expr::col((AssetReferenceEntity, AssetReferenceCol::TenantId))
                .equals((AssetEntity, AssetCol::TenantId)),
        )
        .and_where(
            Expr::col((AssetReferenceEntity, AssetReferenceCol::MediaId))
                .equals((AssetEntity, AssetCol::Id)),
        )
        .to_owned();
    Condition::all()
        .add(AssetCol::LifecycleState.eq(AssetState::DeletePending.as_str()))
        .add(Expr::col((AssetEntity, AssetCol::Id)).not_in_subquery(remaining_blobs))
        .add(Expr::col((AssetEntity, AssetCol::Id)).not_in_subquery(retained_refs))
}

const OBJECT_WRITE_WRITING: &str = "writing";
const OBJECT_WRITE_WRITTEN: &str = "written";
const OBJECT_WRITE_CLEANUP_PENDING: &str = "cleanup_pending";
const OBJECT_WRITE_PUBLICATION_GRACE_MINUTES: i64 = 15;
const UPLOAD_FINALIZATION_LEASE_SECONDS: i64 = 60;
const STAGING_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const RECONCILIATION_IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const OBJECT_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

async fn storage_io_before<T>(
    timeout: std::time::Duration,
    operation: impl std::future::Future<Output = object_store::Result<T>>,
) -> object_store::Result<T> {
    tokio::time::timeout(timeout, operation)
        .await
        .map_err(|_| object_store::Error::Generic {
            store: "Media",
            source: Box::new(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Media storage operation timed out",
            )),
        })?
}

fn verify_reconciled_size(expected: i64, actual: u64) -> object_store::Result<()> {
    if u64::try_from(expected).ok().filter(|size| *size > 0) == Some(actual) {
        return Ok(());
    }
    Err(object_store::Error::Generic {
        store: "Media",
        source: Box::new(std::io::Error::other(format!(
            "Media object size mismatch: expected {expected}, observed {actual}"
        ))),
    })
}
const UPLOAD_SIGNING_MAX_BUDGET_SECONDS: u64 = 5;
static STAGING_FINALIZATION_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

// Use the existing retryable storage-error contract for temporary staging
// admission/read failures. No new terminal receipt or lifecycle state.
fn staging_unavailable(kind: std::io::ErrorKind, message: &'static str) -> MediaError {
    object_store::Error::Generic {
        store: "Media staging",
        source: Box::new(std::io::Error::new(kind, message)),
    }
    .into()
}

fn try_staging_slot(slots: &tokio::sync::Semaphore) -> Result<tokio::sync::SemaphorePermit<'_>> {
    slots.try_acquire().map_err(|_| {
        staging_unavailable(
            std::io::ErrorKind::WouldBlock,
            "staging finalization capacity is busy",
        )
    })
}

async fn read_staging_before<T>(
    timeout: std::time::Duration,
    read: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout(timeout, read).await.map_err(|_| {
        staging_unavailable(
            std::io::ErrorKind::TimedOut,
            "staging object read timed out",
        )
    })?
}
// Reserve time for asynchronous signing within the persisted session deadline.
// S3 uses whole seconds; advertise the earliest expiry a signature created
// during this call could have, and never expose a URL whose lifetime can
// extend beyond the owner's cleanup fence.
fn upload_signing_window(
    id: Uuid,
    now: chrono::DateTime<Utc>,
    expires_at: chrono::DateTime<Utc>,
) -> Result<(
    std::time::Duration,
    std::time::Duration,
    chrono::DateTime<Utc>,
)> {
    let remaining = (expires_at - now)
        .to_std()
        .map_err(|_| MediaError::UploadSessionExpired(id))?;
    if remaining.as_secs() == 0 {
        return Err(MediaError::UploadSessionExpired(id));
    }
    let seconds = std::cmp::max(
        remaining
            .as_secs()
            .saturating_sub(UPLOAD_SIGNING_MAX_BUDGET_SECONDS),
        1,
    );
    let lifetime = std::time::Duration::from_secs(seconds);
    let budget = remaining - lifetime;
    if budget.is_zero() {
        return Err(MediaError::UploadSessionExpired(id));
    }
    let advertised_expiry = chrono::DateTime::<Utc>::from_timestamp(
        now.timestamp()
            .checked_add(seconds as i64)
            .ok_or(MediaError::UploadSessionExpired(id))?,
        0,
    )
    .ok_or(MediaError::UploadSessionExpired(id))?;
    Ok((lifetime, budget, advertised_expiry))
}

const RENDITION_PROCESSING_LEASE_MINUTES: i64 = 5;

// Syntax observation is distinct from owner-row authorization. Historical
// tenant-only keys remain recognizable, but only the owner row can authorize
// access to a published object.
pub(crate) struct CanonicalMediaKey<'a> {
    pub(crate) id: Uuid,
    module: Option<&'a str>,
    date: chrono::NaiveDate,
    extension: &'a str,
    path: Path,
}

pub(crate) fn parse_media_key(
    tenant_id: Uuid,
    zone: ObjectZone,
    raw: &str,
) -> Option<CanonicalMediaKey<'_>> {
    let segments: Vec<_> = raw.split('/').collect();
    let (module, year, month, day, file) = match segments.as_slice() {
        [
            "media",
            _,
            "tenants",
            _,
            "modules",
            module,
            year,
            month,
            day,
            _,
            file,
        ] => (Some(*module), *year, *month, *day, *file),
        ["media", _, "tenants", _, year, month, day, _, file] => (None, *year, *month, *day, *file),
        _ => return None,
    };
    let (id, extension) = file.split_once('.')?;
    let id = Uuid::parse_str(id).ok()?;
    let date = chrono::NaiveDate::from_ymd_opt(
        year.parse().ok()?,
        month.parse().ok()?,
        day.parse().ok()?,
    )?;
    let scope = match module {
        Some(module) => ObjectScope::TenantModule {
            tenant_id,
            module: module.to_string(),
        },
        None => ObjectScope::Tenant(tenant_id),
    };
    let path = ObjectKey::chronological(
        "media",
        zone,
        scope,
        date.and_hms_opt(0, 0, 0)?.and_utc(),
        id,
        extension,
    )
    .ok()?
    .into_path();
    (path.as_ref() == raw).then_some(CanonicalMediaKey {
        id,
        module,
        date,
        extension,
        path,
    })
}

fn canonical_write_intent_path(tenant_id: Uuid, id: Uuid, raw: &str) -> Option<Path> {
    let key = parse_media_key(tenant_id, ObjectZone::Objects, raw)?;
    // Write intents are generated only for module-scoped keys. Their
    // created_at is the intent insertion time, not the key allocation time.
    (key.id == id && key.module.is_some()).then_some(key.path)
}

fn validated_row_key(
    tenant_id: Uuid,
    id: Uuid,
    zone: ObjectZone,
    created_at: chrono::DateTime<chrono::FixedOffset>,
    raw: &str,
) -> Option<CanonicalMediaKey<'_>> {
    let key = parse_media_key(tenant_id, zone, raw)?;
    (key.id == id
        && key.date == created_at.with_timezone(&Utc).date_naive()
        && (zone != ObjectZone::Staging || key.extension == "upload"))
        .then_some(key)
}

#[cfg(test)]
fn canonical_row_path(
    tenant_id: Uuid,
    id: Uuid,
    zone: ObjectZone,
    created_at: chrono::DateTime<chrono::FixedOffset>,
    raw: &str,
) -> Option<Path> {
    validated_row_key(tenant_id, id, zone, created_at, raw).map(|key| key.path)
}

fn invalid_object_identity() -> MediaError {
    MediaError::Db(sea_orm::DbErr::Custom(
        "Media object key does not match owner identity".to_string(),
    ))
}

pub(crate) fn owned_blob_path(
    row: &blob::Model,
    asset: &crate::entities::asset::Model,
) -> Result<Path> {
    if row.tenant_id != asset.tenant_id || row.asset_id != asset.id {
        return Err(invalid_object_identity());
    }
    let key = validated_row_key(
        row.tenant_id,
        row.id,
        ObjectZone::Objects,
        row.created_at,
        &row.object_key,
    )
    .ok_or_else(invalid_object_identity)?;
    // Historical tenant-only keys predate owner_module. New keys must bind
    // the module to independent asset metadata, not to the path itself.
    if key
        .module
        .is_some_and(|module| module != asset.owner_module.as_str())
    {
        return Err(invalid_object_identity());
    }
    Ok(key.path)
}

pub(crate) fn owned_staging_path(row: &crate::entities::upload_session::Model) -> Result<Path> {
    let key = validated_row_key(
        row.tenant_id,
        row.id,
        ObjectZone::Staging,
        row.created_at,
        &row.staging_key,
    )
    .ok_or_else(invalid_object_identity)?;
    // A historical tenant-only key has no module. Never infer a module
    // owner for a scoped session solely from an untrusted locator.
    if key.module != row.owner_module.as_deref() {
        return Err(invalid_object_identity());
    }
    Ok(key.path)
}

fn staging_owner_condition(row: &crate::entities::upload_session::Model) -> Condition {
    let module = match &row.owner_module {
        Some(module) => UploadSessionCol::OwnerModule.eq(module),
        None => UploadSessionCol::OwnerModule.is_null(),
    };
    let actor = match row.actor_id {
        Some(actor) => UploadSessionCol::ActorId.eq(actor),
        None => UploadSessionCol::ActorId.is_null(),
    };
    Condition::all().add(module).add(actor)
}

fn record_reconciliation_metrics(report: &MediaReconciliationReport) {
    for (outcome, count) in [
        ("healthy", report.healthy),
        ("missing_marked", report.missing_marked),
        ("deletions_completed", report.deletions_completed),
        ("upload_sessions_expired", report.upload_sessions_expired),
        ("staging_objects_deleted", report.staging_objects_deleted),
        ("retry_later", report.retry_later),
    ] {
        if count > 0 {
            rustok_telemetry::metrics::record_media_reconciliation(outcome, count);
        }
    }
}

fn validate_upload_policy(input: &UploadInput) -> Result<(u64, VerifiedMediaType)> {
    let size = input.data.len() as u64;
    if size > DEFAULT_MAX_SIZE {
        return Err(MediaError::FileTooLarge {
            size,
            max: DEFAULT_MAX_SIZE,
        });
    }
    if input.data.is_empty() {
        return Err(MediaError::InvalidMediaContent {
            declared: input.content_type.clone(),
            reason: "empty files are not allowed".to_string(),
        });
    }

    let media_type = verify_media_type(&input.content_type, input.data.as_ref())?;
    Ok((size, media_type))
}

pub(crate) fn normalize_upload_content_type(declared: &str) -> Result<String> {
    let normalized = declared
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if !is_supported_declared_type(&normalized)
        || (normalized.starts_with("image/")
            && !image::ImageFormat::from_mime_type(&normalized)
                .is_some_and(|format| format.reading_enabled()))
    {
        return Err(MediaError::UnsupportedMimeType(normalized));
    }
    Ok(normalized)
}

fn verify_media_type(declared: &str, data: &[u8]) -> Result<VerifiedMediaType> {
    let normalized = normalize_upload_content_type(declared)?;
    let candidate = match normalized.as_str() {
        "image/jpeg" if starts_with(data, &[0xff, 0xd8, 0xff]) => Some(VerifiedMediaType {
            mime_type: "image/jpeg",
            extension: "jpg",
        }),
        "image/png" if starts_with(data, b"\x89PNG\r\n\x1a\n") => Some(VerifiedMediaType {
            mime_type: "image/png",
            extension: "png",
        }),
        "image/gif" if starts_with(data, b"GIF87a") || starts_with(data, b"GIF89a") => {
            Some(VerifiedMediaType {
                mime_type: "image/gif",
                extension: "gif",
            })
        }
        "image/webp" if is_riff_type(data, b"WEBP") => Some(VerifiedMediaType {
            mime_type: "image/webp",
            extension: "webp",
        }),
        "image/bmp" if starts_with(data, b"BM") => Some(VerifiedMediaType {
            mime_type: "image/bmp",
            extension: "bmp",
        }),
        "image/tiff" if starts_with(data, b"II*\0") || starts_with(data, b"MM\0*") => {
            Some(VerifiedMediaType {
                mime_type: "image/tiff",
                extension: "tiff",
            })
        }
        "image/avif" if is_iso_bmff_brand(data, &[b"avif", b"avis"]) => Some(VerifiedMediaType {
            mime_type: "image/avif",
            extension: "avif",
        }),
        "video/mp4" if is_iso_bmff(data) => Some(VerifiedMediaType {
            mime_type: "video/mp4",
            extension: "mp4",
        }),
        "video/quicktime" if is_iso_bmff_brand(data, &[b"qt  "]) => Some(VerifiedMediaType {
            mime_type: "video/quicktime",
            extension: "mov",
        }),
        "video/webm" if starts_with(data, &[0x1a, 0x45, 0xdf, 0xa3]) => Some(VerifiedMediaType {
            mime_type: "video/webm",
            extension: "webm",
        }),
        "video/x-msvideo" if is_riff_type(data, b"AVI ") => Some(VerifiedMediaType {
            mime_type: "video/x-msvideo",
            extension: "avi",
        }),
        "audio/mpeg" if is_mpeg_audio(data) => Some(VerifiedMediaType {
            mime_type: "audio/mpeg",
            extension: "mp3",
        }),
        "audio/wav" | "audio/x-wav" if is_riff_type(data, b"WAVE") => Some(VerifiedMediaType {
            mime_type: "audio/wav",
            extension: "wav",
        }),
        "audio/ogg" if starts_with(data, b"OggS") => Some(VerifiedMediaType {
            mime_type: "audio/ogg",
            extension: "ogg",
        }),
        "audio/flac" if starts_with(data, b"fLaC") => Some(VerifiedMediaType {
            mime_type: "audio/flac",
            extension: "flac",
        }),
        "audio/aac" if is_aac_adts(data) => Some(VerifiedMediaType {
            mime_type: "audio/aac",
            extension: "aac",
        }),
        "audio/mp4" if is_iso_bmff(data) => Some(VerifiedMediaType {
            mime_type: "audio/mp4",
            extension: "m4a",
        }),
        "application/pdf" if starts_with(data, b"%PDF-") => Some(VerifiedMediaType {
            mime_type: "application/pdf",
            extension: "pdf",
        }),
        _ => None,
    };

    candidate.ok_or_else(|| MediaError::InvalidMediaContent {
        declared: normalized,
        reason: "file signature does not match the declared media type".to_string(),
    })
}

fn is_supported_declared_type(value: &str) -> bool {
    matches!(
        value,
        "image/jpeg"
            | "image/png"
            | "image/gif"
            | "image/webp"
            | "image/bmp"
            | "image/tiff"
            | "image/avif"
            | "video/mp4"
            | "video/quicktime"
            | "video/webm"
            | "video/x-msvideo"
            | "audio/mpeg"
            | "audio/wav"
            | "audio/x-wav"
            | "audio/ogg"
            | "audio/flac"
            | "audio/aac"
            | "audio/mp4"
            | "application/pdf"
    )
}

fn starts_with(data: &[u8], signature: &[u8]) -> bool {
    data.get(..signature.len()) == Some(signature)
}

fn is_riff_type(data: &[u8], kind: &[u8; 4]) -> bool {
    starts_with(data, b"RIFF") && data.get(8..12) == Some(kind.as_slice())
}

// Only brands inside the first, structurally valid ftyp box are evidence.
// Searching the rest of the object can mistake arbitrary media payload for a brand.
fn iso_bmff_file_type(data: &[u8]) -> Option<&[u8]> {
    if data.get(4..8)? != b"ftyp" {
        return None;
    }
    let size = u32::from_be_bytes(data.get(..4)?.try_into().ok()?);
    let (header, end) = match size {
        0 => (8, data.len()),
        1 => (
            16,
            usize::try_from(u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)).ok()?,
        ),
        size => (8, usize::try_from(size).ok()?),
    };
    let payload = data.get(header..end)?;
    // Major brand and minor version are mandatory; compatible brands are FourCCs.
    (payload.len() >= 8 && payload.len() % 4 == 0).then_some(payload)
}

fn is_iso_bmff(data: &[u8]) -> bool {
    iso_bmff_file_type(data).is_some()
}

fn is_iso_bmff_brand(data: &[u8], brands: &[&[u8; 4]]) -> bool {
    let Some(payload) = iso_bmff_file_type(data) else {
        return false;
    };
    brands
        .iter()
        .any(|brand| payload.get(..4) == Some(brand.as_slice()))
        || payload[8..]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|brand| brands.contains(&brand))
}

fn is_mpeg_audio(data: &[u8]) -> bool {
    starts_with(data, b"ID3")
        || data
            .get(..2)
            .is_some_and(|prefix| prefix[0] == 0xff && prefix[1] & 0xe0 == 0xe0)
}

fn is_aac_adts(data: &[u8]) -> bool {
    data.get(..2)
        .is_some_and(|prefix| prefix[0] == 0xff && prefix[1] & 0xf6 == 0xf0)
}

fn normalize_original_name(value: &str, extension: &str) -> String {
    let normalized_path = value.replace('\\', "/");
    let basename = normalized_path.rsplit('/').next().unwrap_or_default();
    let cleaned = basename
        .chars()
        .filter(|character| !character.is_control() && *character != '\0')
        .take(255)
        .collect::<String>();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() {
        format!("upload.{extension}")
    } else {
        cleaned
    }
}

fn normalize_rendition_purpose(value: &str) -> Result<String> {
    let purpose = value.trim().to_ascii_lowercase().replace('_', "-");
    let valid = !purpose.is_empty()
        && purpose.len() <= 64
        && !purpose.starts_with('-')
        && !purpose.ends_with('-')
        && purpose
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    valid
        .then_some(purpose)
        .ok_or_else(|| MediaError::InvalidRenditionPurpose(value.to_string()))
}

pub(crate) fn normalize_owner_module(value: Option<&str>) -> Result<String> {
    match value {
        None => Ok("general".to_string()),
        Some(raw) => {
            let module = raw.trim().to_ascii_lowercase().replace('_', "-");
            if module.is_empty() {
                return Ok("general".to_string());
            }
            let valid = module.len() <= 64
                && !module.starts_with('-')
                && !module.ends_with('-')
                && module
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
            valid
                .then_some(module)
                .ok_or_else(|| MediaError::InvalidOwnerModule(raw.to_string()))
        }
    }
}

pub(crate) fn media_item_from_storage(
    storage: &StorageRuntime,
    asset: crate::entities::asset::Model,
    blob: blob::Model,
) -> Result<MediaItem> {
    // Resolves canonical public image URL via crate::public_image::public_image_path(asset.id, &blob.checksum_sha256)
    crate::public_image::media_item_from_storage(storage, asset, blob)
}

impl MediaService {
    pub fn new(db: DatabaseConnection, storage: StorageRuntime) -> Self {
        Self {
            db,
            storage,
            image_worker: ImageWorker::production(),
        }
    }

    pub(crate) fn database(&self) -> &DatabaseConnection {
        &self.db
    }

    // Serialize lifecycle transitions and locale writes on the same asset.
    // SQLite has no row locks: acquire its write reservation before reading.
    async fn lock_asset_for_write(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        media_id: Uuid,
    ) -> Result<Option<crate::entities::asset::Model>> {
        let query = AssetEntity::find_by_id(media_id).filter(AssetCol::TenantId.eq(tenant_id));
        if transaction.get_database_backend() == DbBackend::Sqlite {
            let locked = AssetEntity::update_many()
                .col_expr(
                    AssetCol::UpdatedAt,
                    sea_orm::sea_query::Expr::col(AssetCol::UpdatedAt),
                )
                .filter(AssetCol::TenantId.eq(tenant_id))
                .filter(AssetCol::Id.eq(media_id))
                .exec(transaction)
                .await?;
            if locked.rows_affected == 0 {
                return Ok(None);
            }
            Ok(query.one(transaction).await?)
        } else {
            Ok(query.lock_exclusive().one(transaction).await?)
        }
    }

    pub fn with_image_worker(mut self, image_worker: ImageWorker) -> Self {
        self.image_worker = image_worker;
        self
    }

    pub async fn usage_snapshot(&self, tenant_id: Uuid) -> Result<MediaUsageSnapshot> {
        load_media_usage_snapshot(&self.db, tenant_id).await
    }

    /// The profile flow is image-only, small, and permanently bound to the
    /// Profiles module and the authenticated uploader by the HTTP adapter.
    pub async fn upload_profile_image(
        &self,
        tenant_id: Uuid,
        uploader_id: Uuid,
        original_name: String,
        content_type: String,
        data: bytes::Bytes,
    ) -> Result<crate::OwnMediaImageChoice> {
        if uploader_id.is_nil() {
            return Err(MediaError::Forbidden);
        }
        let size = data.len() as u64;
        if size > crate::PROFILE_IMAGE_MAX_BYTES {
            return Err(MediaError::FileTooLarge {
                size,
                max: crate::PROFILE_IMAGE_MAX_BYTES,
            });
        }
        let verified = verify_media_type(&content_type, &data)?;
        if !matches!(
            verified.mime_type,
            "image/png" | "image/jpeg" | "image/webp"
        ) {
            return Err(MediaError::UnsupportedMimeType(
                verified.mime_type.to_string(),
            ));
        }
        let limits = ImageProcessingLimits {
            max_input_bytes: crate::PROFILE_IMAGE_MAX_BYTES as usize,
            max_width: 2048,
            max_height: 2048,
            max_pixels: 2048 * 2048,
            max_decoded_bytes: 32 * 1024 * 1024,
            ..ImageProcessingLimits::default()
        };
        let (image, _) = self
            .persist_upload(
                UploadInput {
                    tenant_id,
                    owner_module: Some("profiles".to_string()),
                    uploaded_by: Some(uploader_id),
                    original_name,
                    content_type: verified.mime_type.to_string(),
                    data,
                },
                None,
                None,
                None,
                limits,
            )
            .await?;
        Ok(crate::OwnMediaImageChoice {
            id: image.id,
            original_name: image.original_name,
        })
    }

    /// Validate, store, and record a new media upload.
    pub async fn upload(&self, input: UploadInput) -> Result<MediaItem> {
        self.persist_upload(input, None, None, None, ImageProcessingLimits::default())
            .await
            .map(|(item, _)| item)
    }

    /// Store an embedded localized import and settle the admitted receipt.
    pub(crate) async fn upload_localized_with_receipt(
        &self,
        input: UploadInput,
        translation: UpsertTranslationInput,
        lease: rustok_outbox_storage::idempotency::Lease,
    ) -> Result<crate::LocalizedMediaReceipt> {
        let locale = translation
            .clone()
            .normalize()
            .map_err(|error| MediaError::InvalidLocale(error.to_string()))?
            .locale
            .into_inner();
        let (item, localized) = self
            .persist_upload(
                input,
                None,
                Some((translation, locale.clone())),
                Some(lease),
                ImageProcessingLimits::default(),
            )
            .await?;
        let localized = localized.ok_or(MediaError::TranslationSourceNotFound {
            media_id: item.id,
            locale,
        })?;
        Ok(crate::LocalizedMediaReceipt {
            asset: item,
            translation: localized,
        })
    }

    // Persist the exact immutable identity before any object-store write.
    // A failed or cancelled PUT is not evidence that the object is absent.
    async fn write_unpublished_object(
        &self,
        tenant_id: Uuid,
        blob_id: Uuid,
        key: &ObjectKey,
        data: bytes::Bytes,
        mime_type: &str,
    ) -> Result<()> {
        let now = Utc::now().fixed_offset();
        WriteIntentActiveModel {
            id: Set(blob_id),
            tenant_id: Set(tenant_id),
            object_key: Set(key.to_string()),
            state: Set(OBJECT_WRITE_WRITING.to_string()),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&self.db)
        .await?;

        // Bound the caller's wait, not the provider's write lifetime.
        // Timeout leaves the intent in writing: a late PUT may still succeed.
        storage_io_before(
            OBJECT_WRITE_TIMEOUT,
            self.storage.objects.put_opts(
                key.as_path(),
                data.into(),
                object_store::PutOptions {
                    mode: PutMode::Create,
                    ..self.storage.put_options(mime_type)
                },
            ),
        )
        .await?;

        let confirmed = WriteIntentEntity::update_many()
            .col_expr(
                WriteIntentCol::State,
                sea_orm::sea_query::Expr::value(OBJECT_WRITE_WRITTEN),
            )
            .col_expr(
                WriteIntentCol::UpdatedAt,
                sea_orm::sea_query::Expr::value(Utc::now().fixed_offset()),
            )
            .filter(WriteIntentCol::Id.eq(blob_id))
            .filter(WriteIntentCol::TenantId.eq(tenant_id))
            .filter(WriteIntentCol::ObjectKey.eq(key.to_string()))
            .filter(WriteIntentCol::State.eq(OBJECT_WRITE_WRITING))
            .exec(&self.db)
            .await?;
        if confirmed.rows_affected != 1 {
            return Err(MediaError::Db(sea_orm::DbErr::Custom(
                "Media object write intent was not confirmed".to_string(),
            )));
        }
        Ok(())
    }

    // Removing the written intent and publishing its blob are one SQL
    // transaction. Cleanup competes for the same row; only one can win.
    async fn consume_object_write_intent(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        blob_id: Uuid,
        key: &str,
    ) -> Result<()> {
        let consumed = WriteIntentEntity::delete_many()
            .filter(WriteIntentCol::Id.eq(blob_id))
            .filter(WriteIntentCol::TenantId.eq(tenant_id))
            .filter(WriteIntentCol::ObjectKey.eq(key))
            .filter(WriteIntentCol::State.eq(OBJECT_WRITE_WRITTEN))
            .exec(transaction)
            .await?;
        if consumed.rows_affected != 1 {
            return Err(MediaError::Db(sea_orm::DbErr::Custom(
                "Media object publication lost its write intent".to_string(),
            )));
        }
        Ok(())
    }

    async fn abandon_written_object(
        &self,
        tenant_id: Uuid,
        blob_id: Uuid,
        key: &str,
    ) -> Result<()> {
        // On an ambiguous commit, this update either waits for publication
        // to settle or loses to the consumed intent. Never delete on a
        // missing blob query alone.
        WriteIntentEntity::update_many()
            .col_expr(
                WriteIntentCol::State,
                sea_orm::sea_query::Expr::value(OBJECT_WRITE_CLEANUP_PENDING),
            )
            .col_expr(
                WriteIntentCol::UpdatedAt,
                sea_orm::sea_query::Expr::value(Utc::now().fixed_offset()),
            )
            .filter(WriteIntentCol::Id.eq(blob_id))
            .filter(WriteIntentCol::TenantId.eq(tenant_id))
            .filter(WriteIntentCol::ObjectKey.eq(key))
            .filter(WriteIntentCol::State.eq(OBJECT_WRITE_WRITTEN))
            .exec(&self.db)
            .await?;
        Ok(())
    }

    async fn persist_upload(
        &self,
        input: UploadInput,
        upload_claim: Option<(&crate::entities::upload_session::Model, Uuid)>,
        translation: Option<(UpsertTranslationInput, String)>,
        receipt: Option<rustok_outbox_storage::idempotency::Lease>,
        image_limits: ImageProcessingLimits,
    ) -> Result<(MediaItem, Option<MediaTranslationItem>)> {
        if input.tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        let upload_session_id = upload_claim.map(|(session, _)| session.id);
        if let Some(upload_session_id) = upload_session_id
            && let Some(existing) = AssetEntity::find()
                .filter(AssetCol::TenantId.eq(input.tenant_id))
                .filter(AssetCol::UploadSessionId.eq(upload_session_id))
                .one(&self.db)
                .await?
        {
            return Ok((self.get(input.tenant_id, existing.id).await?, None));
        }
        let (size, verified) = validate_upload_policy(&input)?;
        let original_name = normalize_original_name(&input.original_name, verified.extension);
        let owner_module = normalize_owner_module(input.owner_module.as_deref())?;
        let asset_id = generate_id();
        let blob_id = generate_id();
        let now = Utc::now();
        let key = ObjectKey::chronological(
            "media",
            ObjectZone::Objects,
            ObjectScope::TenantModule {
                tenant_id: input.tenant_id,
                module: owner_module.clone(),
            },
            now,
            blob_id,
            verified.extension,
        )?;
        let checksum_sha256 = hex::encode(Sha256::digest(input.data.as_ref()));
        let dimensions = if verified.mime_type.starts_with("image/") {
            let (width, height) = self
                .image_worker
                .validate_upload(input.data.clone(), image_limits)
                .await?;
            Some((width as i32, height as i32))
        } else {
            None
        };
        if let Some((session, attempt_id)) = upload_claim {
            self.refresh_upload_claim(session, attempt_id).await?;
        }
        self.write_unpublished_object(
            input.tenant_id,
            blob_id,
            &key,
            input.data.clone(),
            verified.mime_type,
        )
        .await?;
        let path = key.to_string();

        let timestamp = now.fixed_offset();
        let locale = translation.as_ref().map(|(_, locale)| locale.clone());
        let persistence = async {
            let transaction = self.db.begin().await?;
            if let Some(lease) = receipt {
                rustok_outbox_storage::idempotency::lock_current(&transaction, lease).await?;
            }
            if let Some((session, attempt_id)) = upload_claim {
                let session_id = session.id;
                let now = Utc::now().fixed_offset();
                let completed = UploadSessionEntity::update_many()
                    .col_expr(
                        UploadSessionCol::State,
                        sea_orm::sea_query::Expr::value(UploadState::Completed.as_str()),
                    )
                    .col_expr(
                        UploadSessionCol::AttemptId,
                        sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
                    )
                    .col_expr(
                        UploadSessionCol::UpdatedAt,
                        sea_orm::sea_query::Expr::value(now),
                    )
                    .col_expr(
                        UploadSessionCol::CompletedAt,
                        sea_orm::sea_query::Expr::value(Some(now)),
                    )
                    .col_expr(
                        UploadSessionCol::LastError,
                        sea_orm::sea_query::Expr::value(Option::<String>::None),
                    )
                    .filter(UploadSessionCol::Id.eq(session_id))
                    .filter(UploadSessionCol::TenantId.eq(input.tenant_id))
                    .filter(UploadSessionCol::StagingKey.eq(&session.staging_key))
                    .filter(staging_owner_condition(session))
                    .filter(UploadSessionCol::State.eq(UploadState::Finalizing.as_str()))
                    .filter(UploadSessionCol::AttemptId.eq(attempt_id))
                    .filter(UploadSessionCol::ExpiresAt.gt(now))
                    .exec(&transaction)
                    .await?;
                if completed.rows_affected != 1 {
                    let current = UploadSessionEntity::find_by_id(session_id)
                        .filter(UploadSessionCol::TenantId.eq(input.tenant_id))
                        .one(&transaction)
                        .await?
                        .ok_or(MediaError::NotFound(session_id))?;
                    return Err(
                        if current.expires_at <= now
                            || current.state == UploadState::Expired.as_str()
                        {
                            MediaError::UploadSessionExpired(session_id)
                        } else {
                            MediaError::RenditionInProgress(session_id)
                        },
                    );
                }
            }
            self.consume_object_write_intent(&transaction, input.tenant_id, blob_id, &path)
                .await?;
            AssetActiveModel {
                id: Set(asset_id),
                tenant_id: Set(input.tenant_id),
                owner_module: Set(owner_module),
                uploaded_by: Set(input.uploaded_by),
                upload_session_id: Set(upload_session_id),
                active_blob_id: Set(None),
                original_name: Set(original_name),
                lifecycle_state: Set(AssetState::Active.as_str().to_string()),
                metadata: Set(serde_json::json!({})),
                created_at: Set(timestamp),
                updated_at: Set(timestamp),
                delete_requested_at: Set(None),
                deleted_at: Set(None),
            }
            .insert(&transaction)
            .await?;
            BlobActiveModel {
                id: Set(blob_id),
                tenant_id: Set(input.tenant_id),
                asset_id: Set(asset_id),
                object_key: Set(path.clone()),
                mime_type: Set(verified.mime_type.to_string()),
                size: Set(size as i64),
                checksum_sha256: Set(checksum_sha256),
                width: Set(dimensions.map(|(width, _)| width)),
                height: Set(dimensions.map(|(_, height)| height)),
                state: Set(BlobState::Ready.as_str().to_string()),
                created_at: Set(timestamp),
                ready_at: Set(Some(timestamp)),
                delete_requested_at: Set(None),
                deleted_at: Set(None),
                reconcile_attempts: Set(0),
                last_reconciled_at: Set(timestamp),
                last_error: Set(None),
            }
            .insert(&transaction)
            .await?;
            AssetEntity::update_many()
                .col_expr(
                    AssetCol::ActiveBlobId,
                    sea_orm::sea_query::Expr::value(blob_id),
                )
                .filter(AssetCol::Id.eq(asset_id))
                .exec(&transaction)
                .await?;
            let localized = match translation {
                Some((translation, _)) => Some(
                    self.upsert_translation_on(
                        &transaction,
                        input.tenant_id,
                        asset_id,
                        translation,
                    )
                    .await?,
                ),
                None => None,
            };
            let item = self.get_on(&transaction, input.tenant_id, asset_id).await?;
            if let Some(lease) = receipt {
                let receipt = crate::LocalizedMediaReceipt {
                    asset: item.clone(),
                    translation: localized.clone().ok_or_else(|| {
                        MediaError::OwnerOperation(rustok_api::PortError::invariant_violation(
                            "media.import_translation_missing",
                            "Localized import produced no translation",
                        ))
                    })?,
                };
                rustok_outbox_storage::idempotency::complete(&transaction, lease, &receipt).await?;
            }
            transaction.commit().await?;
            Ok::<_, MediaError>((item, localized))
        }
        .await;

        match persistence {
            Ok((item, localized)) => {
                rustok_telemetry::metrics::record_media_upload(
                    &input.tenant_id.to_string(),
                    &item.mime_type,
                    item.size as u64,
                );
                Ok((item, localized))
            }
            Err(error) => {
                match BlobEntity::find_by_id(blob_id)
                    .filter(BlobCol::TenantId.eq(input.tenant_id))
                    .filter(BlobCol::ObjectKey.eq(&path))
                    .one(&self.db)
                    .await
                {
                    Ok(Some(_)) => {
                        let item = self.get(input.tenant_id, asset_id).await?;
                        let localized = match locale {
                            Some(locale) => self
                                .get_translations(input.tenant_id, asset_id)
                                .await?
                                .into_iter()
                                .find(|translation| translation.locale == locale),
                            None => None,
                        };
                        return Ok((item, localized));
                    }
                    Ok(None) => {
                        if let Err(cleanup_error) = self
                            .abandon_written_object(input.tenant_id, blob_id, &path)
                            .await
                        {
                            tracing::error!(
                                path = %path,
                                error = %cleanup_error,
                                "Media object compensation remains in the durable write journal"
                            );
                        }
                    }
                    Err(verification_error) => {
                        tracing::error!(
                            path = %path,
                            error = %verification_error,
                            "Media commit outcome is unknown; preserving object for reconciliation"
                        );
                    }
                }
                Err(error)
            }
        }
    }

    pub fn supports_presigned_upload(&self) -> bool {
        self.storage.signer.is_some()
    }

    pub async fn prepare_upload_session(
        &self,
        input: PrepareUploadSessionInput,
    ) -> Result<PreparedUploadSession> {
        self.prepare_upload_session_with_id(generate_id(), input)
            .await
    }

    pub(crate) async fn prepare_upload_session_with_id(
        &self,
        id: Uuid,
        input: PrepareUploadSessionInput,
    ) -> Result<PreparedUploadSession> {
        if id.is_nil() {
            return Err(MediaError::NotFound(id));
        }
        if input.tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if !self.supports_presigned_upload() {
            return Err(MediaError::PresignedUploadUnavailable);
        }
        if input.expires_in < std::time::Duration::from_secs(2)
            || input.expires_in > std::time::Duration::from_secs(900)
        {
            return Err(MediaError::InvalidMediaContent {
                declared: input.content_type,
                reason: "upload session expiry must be between 2 seconds and 15 minutes"
                    .to_string(),
            });
        }
        if input.content_length == Some(0) {
            return Err(MediaError::InvalidMediaContent {
                declared: input.content_type,
                reason: "empty files are not allowed".to_string(),
            });
        }
        if input
            .content_length
            .is_some_and(|size| size > DEFAULT_MAX_SIZE)
        {
            return Err(MediaError::FileTooLarge {
                size: input.content_length.unwrap_or_default(),
                max: DEFAULT_MAX_SIZE,
            });
        }
        let content_type = normalize_upload_content_type(&input.content_type)?;

        let owner_module = normalize_owner_module(input.owner_module.as_deref())?;
        let original_name = normalize_original_name(&input.original_name, "bin");
        let expected_size = input.content_length.map(|size| size as i64);
        if input.actor_id.is_some_and(|id| id.is_nil()) {
            return Err(MediaError::Forbidden);
        }
        if let Some(existing) = UploadSessionEntity::find_by_id(id)
            .filter(UploadSessionCol::TenantId.eq(input.tenant_id))
            .one(&self.db)
            .await?
        {
            if existing.actor_id != input.actor_id {
                return Err(MediaError::Forbidden);
            }
            let path = self.validate_pending_upload_session(&existing)?;
            if existing.owner_module.as_deref().unwrap_or("general") != owner_module.as_str()
                || existing.original_name != original_name
                || existing.expected_mime_type != content_type
                || existing.expected_size != expected_size
            {
                return Err(MediaError::InvalidMediaContent {
                    declared: content_type,
                    reason: "upload session is bound to different upload metadata".to_string(),
                });
            }
            return self.sign_upload_session(&existing, &path).await;
        }

        let created_at = Utc::now();
        let expires_at = created_at
            + chrono::Duration::from_std(input.expires_in).map_err(|error| {
                MediaError::InvalidMediaContent {
                    declared: content_type.clone(),
                    reason: error.to_string(),
                }
            })?;
        let key = ObjectKey::chronological(
            "media",
            ObjectZone::Staging,
            ObjectScope::TenantModule {
                tenant_id: input.tenant_id,
                module: owner_module.clone(),
            },
            created_at,
            id,
            "upload",
        )?;
        let timestamp = created_at.fixed_offset();
        let session = UploadSessionActiveModel {
            id: Set(id),
            tenant_id: Set(input.tenant_id),
            actor_id: Set(input.actor_id),
            owner_module: Set(Some(owner_module)),
            staging_key: Set(key.to_string()),
            original_name: Set(original_name),
            expected_mime_type: Set(content_type),
            expected_size: Set(expected_size),
            state: Set(UploadState::Pending.as_str().to_string()),
            attempt_id: Set(None),
            created_at: Set(timestamp),
            updated_at: Set(timestamp),
            expires_at: Set(expires_at.fixed_offset()),
            completed_at: Set(None),
            staging_deleted_at: Set(None),
            last_error: Set(None),
        }
        .insert(&self.db)
        .await?;

        self.sign_upload_session(&session, key.as_path()).await
    }

    // A prepare receipt is a write capability, not a historical completion
    // receipt. Only a live pending session can expose its staging URL.
    pub(crate) fn validate_pending_upload_session(
        &self,
        session: &crate::entities::upload_session::Model,
    ) -> Result<Path> {
        if session.expires_at <= Utc::now().fixed_offset()
            || session.state == UploadState::Expired.as_str()
        {
            return Err(MediaError::UploadSessionExpired(session.id));
        }
        if session.state == UploadState::Finalizing.as_str() {
            return Err(MediaError::RenditionInProgress(session.id));
        }
        if session.state != UploadState::Pending.as_str() || session.staging_deleted_at.is_some() {
            return Err(MediaError::InvalidMediaContent {
                declared: session.expected_mime_type.clone(),
                reason: "only pending upload sessions can expose a staging URL".to_string(),
            });
        }
        owned_staging_path(session)
    }

    async fn sign_upload_session(
        &self,
        session: &crate::entities::upload_session::Model,
        staging_key: &Path,
    ) -> Result<PreparedUploadSession> {
        let id = session.id;
        let expires_at = session.expires_at.with_timezone(&Utc);
        let (lifetime, budget, advertised_expiry) =
            upload_signing_window(id, Utc::now(), expires_at)?;
        let signed = tokio::time::timeout(
            budget,
            self.storage.signed_upload_url(staging_key, lifetime),
        )
        .await;
        let signed = match signed {
            Ok(result) => result,
            Err(_) => {
                rustok_telemetry::metrics::record_media_upload_session("prepare_failed");
                return Err(staging_unavailable(
                    std::io::ErrorKind::TimedOut,
                    "upload URL signing timed out",
                ));
            }
        };
        match signed {
            Ok(Some(endpoint)) => {
                // Signing is asynchronous. Do not expose a newly signed URL
                // if finalization or cleanup won during that operation.
                let current = self
                    .require_upload_session_actor(session.tenant_id, id, session.actor_id)
                    .await?;
                let current_path = self.validate_pending_upload_session(&current)?;
                if current_path != *staging_key || current.expires_at != session.expires_at {
                    return Err(invalid_object_identity());
                }
                let now = Utc::now();
                // Timeout is monotonic; recheck the absolute wall-clock fence
                // before exposing the capability (including scheduler delay).
                if now >= advertised_expiry
                    || now + chrono::Duration::seconds(lifetime.as_secs() as i64) > expires_at
                {
                    rustok_telemetry::metrics::record_media_upload_session("prepare_failed");
                    return Err(staging_unavailable(
                        std::io::ErrorKind::TimedOut,
                        "upload URL signing exceeded session window",
                    ));
                }
                rustok_telemetry::metrics::record_media_upload_session("prepared");
                Ok(PreparedUploadSession {
                    id,
                    endpoint,
                    expires_at: advertised_expiry,
                })
            }
            Ok(None) => {
                rustok_telemetry::metrics::record_media_upload_session("prepare_failed");
                Err(MediaError::PresignedUploadUnavailable)
            }
            Err(error) => {
                rustok_telemetry::metrics::record_media_upload_session("prepare_failed");
                Err(error.into())
            }
        }
    }

    /// The port authenticates the actor separately from the tenant. A
    /// user-bound session is not a tenant-wide upload capability.
    pub(crate) async fn require_upload_session_actor(
        &self,
        tenant_id: Uuid,
        session_id: Uuid,
        actor_id: Option<Uuid>,
    ) -> Result<crate::entities::upload_session::Model> {
        let session = UploadSessionEntity::find_by_id(session_id)
            .filter(UploadSessionCol::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or(MediaError::NotFound(session_id))?;
        if session.actor_id != actor_id {
            return Err(MediaError::Forbidden);
        }
        Ok(session)
    }

    /// Trusted owner-local lifecycle entry point; external adapters must
    /// use the actor-authorized write port.
    pub async fn complete_upload_session(
        &self,
        tenant_id: Uuid,
        session_id: Uuid,
    ) -> Result<MediaItem> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if session_id.is_nil() {
            return Err(MediaError::NotFound(session_id));
        }
        let session = UploadSessionEntity::find_by_id(session_id)
            .filter(UploadSessionCol::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or(MediaError::NotFound(session_id))?;
        self.complete_upload_session_claim(session).await
    }

    pub(crate) async fn complete_upload_session_for_actor(
        &self,
        tenant_id: Uuid,
        session_id: Uuid,
        actor_id: Option<Uuid>,
    ) -> Result<MediaItem> {
        let session = self
            .require_upload_session_actor(tenant_id, session_id, actor_id)
            .await?;
        self.complete_upload_session_claim(session).await
    }

    async fn complete_upload_session_claim(
        &self,
        session: crate::entities::upload_session::Model,
    ) -> Result<MediaItem> {
        let tenant_id = session.tenant_id;
        let session_id = session.id;
        if let Some(asset) = AssetEntity::find()
            .filter(AssetCol::TenantId.eq(tenant_id))
            .filter(AssetCol::UploadSessionId.eq(session_id))
            .one(&self.db)
            .await?
        {
            rustok_telemetry::metrics::record_media_upload_session("reused");
            return self.get(tenant_id, asset.id).await;
        }
        let staging_path = owned_staging_path(&session)?;
        // Replay of a published asset above needs no body slot. Reject
        // excess new work before claiming a session or fetching its bytes.
        let _permit = try_staging_slot(&STAGING_FINALIZATION_SLOTS)?;
        let now = Utc::now().fixed_offset();
        let attempt_id = generate_id();
        let stale_before = now - chrono::Duration::seconds(UPLOAD_FINALIZATION_LEASE_SECONDS);
        let update_result = UploadSessionEntity::update_many()
            .col_expr(
                UploadSessionCol::State,
                sea_orm::sea_query::Expr::value(UploadState::Finalizing.as_str()),
            )
            .col_expr(
                UploadSessionCol::AttemptId,
                sea_orm::sea_query::Expr::value(attempt_id),
            )
            .col_expr(
                UploadSessionCol::LastError,
                sea_orm::sea_query::Expr::value(Option::<String>::None),
            )
            .col_expr(
                UploadSessionCol::UpdatedAt,
                sea_orm::sea_query::Expr::value(now),
            )
            .filter(UploadSessionCol::Id.eq(session_id))
            .filter(UploadSessionCol::TenantId.eq(tenant_id))
            .filter(UploadSessionCol::StagingKey.eq(&session.staging_key))
            .filter(staging_owner_condition(&session))
            .filter(
                Condition::any()
                    .add(UploadSessionCol::State.eq(UploadState::Pending.as_str()))
                    .add(
                        Condition::all()
                            .add(UploadSessionCol::State.eq(UploadState::Finalizing.as_str()))
                            .add(UploadSessionCol::UpdatedAt.lte(stale_before)),
                    ),
            )
            .filter(UploadSessionCol::ExpiresAt.gt(now))
            .exec(&self.db)
            .await?;

        if update_result.rows_affected == 0 {
            let current = UploadSessionEntity::find_by_id(session_id)
                .filter(UploadSessionCol::TenantId.eq(tenant_id))
                .one(&self.db)
                .await?
                .ok_or(MediaError::NotFound(session_id))?;
            if current.actor_id != session.actor_id {
                return Err(MediaError::Forbidden);
            }
            if let Some(asset) = AssetEntity::find()
                .filter(AssetCol::TenantId.eq(tenant_id))
                .filter(AssetCol::UploadSessionId.eq(session_id))
                .one(&self.db)
                .await?
            {
                rustok_telemetry::metrics::record_media_upload_session("reused");
                return self.get(tenant_id, asset.id).await;
            }
            if current.state == UploadState::Expired.as_str()
                || current.expires_at <= Utc::now().fixed_offset()
            {
                return Err(MediaError::UploadSessionExpired(session_id));
            }
            if current.state == UploadState::Finalizing.as_str() {
                return Err(MediaError::RenditionInProgress(session_id));
            }
            if current.state == UploadState::Failed.as_str() {
                return Err(MediaError::InvalidMediaContent {
                    declared: current.expected_mime_type,
                    reason: current
                        .last_error
                        .unwrap_or_else(|| "upload session has failed".to_string()),
                });
            }
            return Err(MediaError::Db(sea_orm::DbErr::Custom(
                "upload session has no admissible finalization state".to_string(),
            )));
        }

        let read = async {
            let result = self.storage.objects.get(&staging_path).await?;
            let staged_size = result.meta.size;
            if staged_size > DEFAULT_MAX_SIZE {
                return Err(MediaError::FileTooLarge {
                    size: staged_size,
                    max: DEFAULT_MAX_SIZE,
                });
            }
            if let Some(expected) = session.expected_size
                && i64::try_from(staged_size).ok() != Some(expected)
            {
                return Err(MediaError::InvalidMediaContent {
                    declared: session.expected_mime_type.clone(),
                    reason: format!("staged object has {staged_size} bytes; expected {expected}"),
                });
            }
            read_exact_media_body(result, staged_size, &session.expected_mime_type).await
        };
        let data = match read_staging_before(STAGING_READ_TIMEOUT, read).await {
            Ok(data) => data,
            Err(error) => {
                self.settle_upload_session_failure(tenant_id, session_id, attempt_id, &error)
                    .await;
                return Err(error);
            }
        };

        // Recheck after the staging read, before expensive image validation.
        if let Err(error) = self.refresh_upload_claim(&session, attempt_id).await {
            self.settle_upload_session_failure(tenant_id, session_id, attempt_id, &error)
                .await;
            return Err(error);
        }

        let item = match self
            .persist_upload(
                UploadInput {
                    tenant_id,
                    uploaded_by: session.actor_id,
                    original_name: session.original_name.clone(),
                    content_type: session.expected_mime_type.clone(),
                    data,
                    owner_module: session.owner_module.clone(),
                },
                Some((&session, attempt_id)),
                None,
                None,
                ImageProcessingLimits::default(),
            )
            .await
        {
            Ok((item, _)) => item,
            Err(error) => {
                self.settle_upload_session_failure(tenant_id, session_id, attempt_id, &error)
                    .await;
                return Err(error);
            }
        };
        rustok_telemetry::metrics::record_media_upload_session("completed");
        Ok(item)
    }

    // Refresh only the exact live claim, including after image validation.
    // An expired or replaced attempt must not begin a new immutable PUT.
    async fn refresh_upload_claim(
        &self,
        session: &crate::entities::upload_session::Model,
        attempt_id: Uuid,
    ) -> Result<()> {
        let tenant_id = session.tenant_id;
        let session_id = session.id;
        let now = Utc::now().fixed_offset();
        let refreshed = UploadSessionEntity::update_many()
            .col_expr(
                UploadSessionCol::UpdatedAt,
                sea_orm::sea_query::Expr::value(now),
            )
            .filter(UploadSessionCol::Id.eq(session_id))
            .filter(UploadSessionCol::TenantId.eq(tenant_id))
            .filter(UploadSessionCol::StagingKey.eq(&session.staging_key))
            .filter(staging_owner_condition(session))
            .filter(UploadSessionCol::State.eq(UploadState::Finalizing.as_str()))
            .filter(UploadSessionCol::AttemptId.eq(attempt_id))
            .filter(UploadSessionCol::ExpiresAt.gt(now))
            .exec(&self.db)
            .await;
        match refreshed {
            Ok(result) if result.rows_affected == 1 => Ok(()),
            Ok(_) if session.expires_at <= now => Err(MediaError::UploadSessionExpired(session_id)),
            Ok(_) => Err(MediaError::RenditionInProgress(session_id)),
            Err(error) => Err(error.into()),
        }
    }

    async fn settle_upload_session_failure(
        &self,
        tenant_id: Uuid,
        session_id: Uuid,
        attempt_id: Uuid,
        error: &MediaError,
    ) {
        // A missing staging object (upload still in progress), provider
        // failure, or uncertain DB outcome is retryable. The exact claim
        // must still own the row; a completed or replaced claim is untouched.
        let state = match error {
            MediaError::Storage(_) | MediaError::Db(_) | MediaError::RenditionInProgress(_) => {
                UploadState::Pending
            }
            MediaError::ImageProcessing(source) if source.is_operational() => UploadState::Pending,
            MediaError::UploadSessionExpired(_) => UploadState::Expired,
            _ => UploadState::Failed,
        };
        let result = UploadSessionEntity::update_many()
            .col_expr(
                UploadSessionCol::State,
                sea_orm::sea_query::Expr::value(state.as_str()),
            )
            .col_expr(
                UploadSessionCol::AttemptId,
                sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
            )
            .col_expr(
                UploadSessionCol::UpdatedAt,
                sea_orm::sea_query::Expr::value(Utc::now().fixed_offset()),
            )
            .col_expr(
                UploadSessionCol::LastError,
                sea_orm::sea_query::Expr::value(
                    error.to_string().chars().take(4_096).collect::<String>(),
                ),
            )
            .filter(UploadSessionCol::Id.eq(session_id))
            .filter(UploadSessionCol::TenantId.eq(tenant_id))
            .filter(UploadSessionCol::State.eq(UploadState::Finalizing.as_str()))
            .filter(UploadSessionCol::AttemptId.eq(attempt_id))
            .exec(&self.db)
            .await;
        if let Err(database_error) = result {
            tracing::error!(
                upload_session_id = %session_id,
                error = %database_error,
                "Failed to persist upload session failure state"
            );
        }
    }

    /// Build or return the immutable rendition identified by source blob and recipe digest.
    #[tracing::instrument(skip(self, input), fields(tenant_id = %input.tenant_id, asset_id = %input.asset_id))]
    pub async fn create_rendition(
        &self,
        input: CreateRenditionInput,
    ) -> Result<MediaRenditionItem> {
        if input.tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if input.asset_id.is_nil() {
            return Err(MediaError::NotFound(input.asset_id));
        }
        let purpose = normalize_rendition_purpose(&input.purpose)?;
        input
            .recipe
            .validate(crate::image::ImageProcessingLimits::default())?;
        let recipe_hash = input.recipe.digest()?;
        let transaction = self.db.begin().await?;
        let asset = self
            .lock_asset_for_write(&transaction, input.tenant_id, input.asset_id)
            .await?
            .filter(|asset| asset.lifecycle_state == AssetState::Active.as_str())
            .ok_or(MediaError::NotFound(input.asset_id))?;
        let source_blob_id = asset.active_blob_id.ok_or(MediaError::NotFound(asset.id))?;
        let source_blob = BlobEntity::find_by_id(source_blob_id)
            .filter(BlobCol::TenantId.eq(input.tenant_id))
            .filter(BlobCol::AssetId.eq(asset.id))
            .filter(BlobCol::State.eq(BlobState::Ready.as_str()))
            .one(&transaction)
            .await?
            .ok_or(MediaError::NotFound(asset.id))?;
        let source_path = owned_blob_path(&source_blob, &asset)?;
        if !source_blob.mime_type.starts_with("image/") {
            return Err(MediaError::UnsupportedMimeType(source_blob.mime_type));
        }

        let now = Utc::now().fixed_offset();
        let attempt_id = generate_id();
        let existing = RenditionEntity::find()
            .filter(RenditionCol::TenantId.eq(input.tenant_id))
            .filter(RenditionCol::AssetId.eq(asset.id))
            .filter(RenditionCol::SourceBlobId.eq(source_blob.id))
            .filter(RenditionCol::RecipeHash.eq(&recipe_hash))
            .one(&transaction)
            .await?;
        let claimed = if let Some(existing) = existing {
            if let Some(item) = self
                .ready_rendition_item_on(&transaction, &existing, &asset)
                .await?
            {
                transaction.commit().await?;
                return Ok(item);
            }
            let stale_before = now - chrono::Duration::minutes(RENDITION_PROCESSING_LEASE_MINUTES);
            if matches!(
                existing.state.as_str(),
                state if state == RenditionState::Pending.as_str()
                    || state == RenditionState::Processing.as_str()
            ) && existing.updated_at > stale_before
            {
                return Err(MediaError::RenditionInProgress(existing.id));
            }
            let claimed = RenditionEntity::update_many()
                .col_expr(
                    RenditionCol::State,
                    sea_orm::sea_query::Expr::value(RenditionState::Processing.as_str()),
                )
                .col_expr(
                    RenditionCol::AttemptId,
                    sea_orm::sea_query::Expr::value(attempt_id),
                )
                .col_expr(
                    RenditionCol::ResultBlobId,
                    sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
                )
                .col_expr(
                    RenditionCol::UpdatedAt,
                    sea_orm::sea_query::Expr::value(now),
                )
                .col_expr(
                    RenditionCol::LastError,
                    sea_orm::sea_query::Expr::value(Option::<String>::None),
                )
                .filter(RenditionCol::Id.eq(existing.id))
                .filter(RenditionCol::State.eq(existing.state))
                .filter(RenditionCol::UpdatedAt.eq(existing.updated_at))
                .exec(&transaction)
                .await?;
            if claimed.rows_affected != 1 {
                return Err(MediaError::RenditionInProgress(existing.id));
            }
            existing.id
        } else {
            let rendition_id = generate_id();
            RenditionActiveModel {
                id: Set(rendition_id),
                tenant_id: Set(input.tenant_id),
                asset_id: Set(asset.id),
                source_blob_id: Set(source_blob.id),
                result_blob_id: Set(None),
                recipe_hash: Set(recipe_hash.clone()),
                recipe: Set(serde_json::to_value(&input.recipe)?),
                purpose: Set(purpose),
                state: Set(RenditionState::Processing.as_str().to_string()),
                attempt_id: Set(Some(attempt_id)),
                created_at: Set(now),
                updated_at: Set(now),
                last_error: Set(None),
            }
            .insert(&transaction)
            .await?;
            rendition_id
        };
        // Read the persisted claim for stable rendition metadata. The
        // UUID, rather than a timestamp, fences publication and failure.
        let claim = RenditionEntity::find_by_id(claimed)
            .one(&transaction)
            .await?
            .ok_or(MediaError::NotFound(claimed))?;
        transaction.commit().await?;
        let rendition_id = claim.id;
        debug_assert_eq!(claim.attempt_id, Some(attempt_id));

        let output_format = input.recipe.output.extension();
        let processing_started = std::time::Instant::now();
        // Do not materialize the source while waiting for a worker slot.
        // The loader is lazy and uses the same deadline as image processing.
        let load_source = async {
            let expected = u64::try_from(source_blob.size)
                .ok()
                .filter(|size| (1..=DEFAULT_MAX_SIZE).contains(size))
                .ok_or_else(|| MediaError::InvalidMediaContent {
                    declared: source_blob.mime_type.clone(),
                    reason: "rendition source size is outside the media limit".to_string(),
                })?;
            let result = self.storage.objects.get(&source_path).await?;
            let source = read_exact_media_body(result, expected, &source_blob.mime_type).await?;
            if !hex::encode(Sha256::digest(&source))
                .eq_ignore_ascii_case(&source_blob.checksum_sha256)
            {
                return Err(MediaError::InvalidMediaContent {
                    declared: source_blob.mime_type.clone(),
                    reason: "rendition source does not match immutable blob metadata".to_string(),
                });
            }
            Ok::<_, MediaError>(source)
        };
        let output = match self
            .image_worker
            .process_loaded(load_source, input.recipe)
            .await
        {
            Ok(output) => output,
            Err(error) => {
                rustok_telemetry::metrics::record_media_rendition(
                    output_format,
                    "failed",
                    processing_started.elapsed().as_secs_f64(),
                );
                self.mark_rendition_failed(
                    input.tenant_id,
                    rendition_id,
                    attempt_id,
                    &error.to_string(),
                )
                .await;
                return Err(error);
            }
        };

        // Encoding may have outlived the claim or the source asset. Check
        // before creating another immutable object; publication repeats
        // the same fence because provider I/O is outside the transaction.
        let preparation = async {
            let transaction = self.db.begin().await?;
            self.require_current_rendition_source(&transaction, &asset, &source_blob)
                .await?;
            self.refresh_rendition_attempt_on(&transaction, &claim, attempt_id)
                .await?;
            transaction.commit().await?;
            let result_blob_id = generate_id();
            let created_at = Utc::now();
            let key = ObjectKey::chronological(
                "media",
                ObjectZone::Objects,
                ObjectScope::TenantModule {
                    tenant_id: input.tenant_id,
                    module: asset.owner_module.clone(),
                },
                created_at,
                result_blob_id,
                output.extension,
            )?;
            Ok::<_, MediaError>((result_blob_id, created_at, key))
        }
        .await;
        let (result_blob_id, created_at, key) = match preparation {
            Ok(prepared) => prepared,
            Err(error) => {
                self.mark_rendition_failed(
                    input.tenant_id,
                    rendition_id,
                    attempt_id,
                    &error.to_string(),
                )
                .await;
                rustok_telemetry::metrics::record_media_rendition(
                    output_format,
                    "failed",
                    processing_started.elapsed().as_secs_f64(),
                );
                return Err(error);
            }
        };
        let object_key = key.to_string();
        let size = output.bytes.len() as i64;
        let checksum_sha256 = hex::encode(Sha256::digest(&output.bytes));
        if let Err(error) = self
            .write_unpublished_object(
                input.tenant_id,
                result_blob_id,
                &key,
                output.bytes.into(),
                output.mime_type,
            )
            .await
        {
            rustok_telemetry::metrics::record_media_rendition(
                output_format,
                "failed",
                processing_started.elapsed().as_secs_f64(),
            );
            self.mark_rendition_failed(
                input.tenant_id,
                rendition_id,
                attempt_id,
                &error.to_string(),
            )
            .await;
            return Err(error);
        }

        let timestamp = created_at.fixed_offset();
        let persistence = async {
            let transaction = self.db.begin().await?;
            // Deletion, missing-source reconciliation and result publication
            // all serialize on the owner asset before changing its blobs.
            self.require_current_rendition_source(&transaction, &asset, &source_blob)
                .await?;
            self.refresh_rendition_attempt_on(&transaction, &claim, attempt_id)
                .await?;
            self.consume_object_write_intent(
                &transaction,
                input.tenant_id,
                result_blob_id,
                &object_key,
            )
            .await?;
            BlobActiveModel {
                id: Set(result_blob_id),
                tenant_id: Set(input.tenant_id),
                asset_id: Set(asset.id),
                object_key: Set(object_key.clone()),
                mime_type: Set(output.mime_type.to_string()),
                size: Set(size),
                checksum_sha256: Set(checksum_sha256),
                width: Set(Some(output.width as i32)),
                height: Set(Some(output.height as i32)),
                state: Set(BlobState::Ready.as_str().to_string()),
                created_at: Set(timestamp),
                ready_at: Set(Some(timestamp)),
                delete_requested_at: Set(None),
                deleted_at: Set(None),
                reconcile_attempts: Set(0),
                last_reconciled_at: Set(timestamp),
                last_error: Set(None),
            }
            .insert(&transaction)
            .await?;
            let published = RenditionEntity::update_many()
                .col_expr(
                    RenditionCol::ResultBlobId,
                    sea_orm::sea_query::Expr::value(result_blob_id),
                )
                .col_expr(
                    RenditionCol::State,
                    sea_orm::sea_query::Expr::value(RenditionState::Ready.as_str()),
                )
                .col_expr(
                    RenditionCol::UpdatedAt,
                    sea_orm::sea_query::Expr::value(Utc::now().fixed_offset()),
                )
                .col_expr(
                    RenditionCol::AttemptId,
                    sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
                )
                .filter(RenditionCol::Id.eq(rendition_id))
                .filter(RenditionCol::TenantId.eq(input.tenant_id))
                .filter(RenditionCol::State.eq(RenditionState::Processing.as_str()))
                .filter(RenditionCol::AttemptId.eq(attempt_id))
                .exec(&transaction)
                .await?;
            if published.rows_affected != 1 {
                return Err(MediaError::RenditionInProgress(rendition_id));
            }
            transaction.commit().await?;
            Ok::<_, MediaError>(())
        }
        .await;

        if let Err(error) = persistence {
            // A different worker's ready result does not prove that this
            // attempt's object was committed. Verify the exact result blob.
            match BlobEntity::find_by_id(result_blob_id)
                .filter(BlobCol::TenantId.eq(input.tenant_id))
                .filter(BlobCol::AssetId.eq(asset.id))
                .filter(BlobCol::ObjectKey.eq(&object_key))
                .one(&self.db)
                .await
            {
                Ok(Some(_)) => {
                    // Re-read the current owner under the same asset fence.
                    // A committed result does not imply the source is still
                    // available when recovering an ambiguous commit.
                    let transaction = self.db.begin().await?;
                    let current = self
                        .require_current_rendition_source(&transaction, &asset, &source_blob)
                        .await?;
                    let rendition = RenditionEntity::find_by_id(rendition_id)
                        .filter(RenditionCol::TenantId.eq(input.tenant_id))
                        .filter(RenditionCol::AssetId.eq(asset.id))
                        .filter(RenditionCol::SourceBlobId.eq(source_blob.id))
                        .filter(RenditionCol::RecipeHash.eq(&recipe_hash))
                        .one(&transaction)
                        .await?
                        .ok_or(MediaError::NotFound(rendition_id))?;
                    let item = if rendition.result_blob_id == Some(result_blob_id) {
                        self.ready_rendition_item_on(&transaction, &rendition, &current)
                            .await?
                    } else {
                        None
                    };
                    transaction.commit().await?;
                    return item.ok_or(error);
                }
                Ok(None) => {}
                Err(verification_error) => {
                    tracing::error!(
                        path = %object_key,
                        error = %verification_error,
                        "Rendition commit outcome is unknown; preserving object"
                    );
                    return Err(error);
                }
            }
            if let Err(cleanup_error) = self
                .abandon_written_object(input.tenant_id, result_blob_id, &object_key)
                .await
            {
                tracing::error!(
                    path = %object_key,
                    error = %cleanup_error,
                    "Rendition compensation remains in the durable write journal"
                );
            }
            self.mark_rendition_failed(
                input.tenant_id,
                rendition_id,
                attempt_id,
                &error.to_string(),
            )
            .await;
            rustok_telemetry::metrics::record_media_rendition(
                output_format,
                "failed",
                processing_started.elapsed().as_secs_f64(),
            );
            return Err(error);
        }

        rustok_telemetry::metrics::record_media_rendition(
            output_format,
            "ready",
            processing_started.elapsed().as_secs_f64(),
        );

        Ok(MediaRenditionItem {
            id: rendition_id,
            asset_id: asset.id,
            source_blob_id: source_blob.id,
            result_blob_id,
            purpose: claim.purpose,
            recipe_hash,
            mime_type: output.mime_type.to_string(),
            size,
            width: output.width as i32,
            height: output.height as i32,
            public_url: self.storage.public_url(key.as_path()).unwrap_or_default(),
            storage_path: object_key,
        })
    }

    // Caller holds or obtains the owner asset fence before touching a
    // rendition row. Compare immutable source metadata as well as readiness.
    async fn require_current_rendition_source(
        &self,
        transaction: &DatabaseTransaction,
        asset: &crate::entities::asset::Model,
        source: &blob::Model,
    ) -> Result<crate::entities::asset::Model> {
        let current = self
            .lock_asset_for_write(transaction, asset.tenant_id, asset.id)
            .await?
            .filter(|current| {
                current.lifecycle_state == AssetState::Active.as_str()
                    && current.active_blob_id == Some(source.id)
                    && current.owner_module == asset.owner_module
            })
            .ok_or(MediaError::NotFound(asset.id))?;
        let observed = BlobEntity::find_by_id(source.id)
            .filter(BlobCol::TenantId.eq(asset.tenant_id))
            .filter(BlobCol::AssetId.eq(asset.id))
            .filter(BlobCol::State.eq(BlobState::Ready.as_str()))
            .filter(BlobCol::ObjectKey.eq(&source.object_key))
            .filter(BlobCol::Size.eq(source.size))
            .filter(BlobCol::ChecksumSha256.eq(&source.checksum_sha256))
            .filter(BlobCol::MimeType.eq(&source.mime_type))
            .one(transaction)
            .await?
            .ok_or(MediaError::NotFound(asset.id))?;
        owned_blob_path(&observed, &current)?;
        Ok(current)
    }

    async fn refresh_rendition_attempt_on(
        &self,
        transaction: &DatabaseTransaction,
        claim: &crate::entities::rendition::Model,
        attempt_id: Uuid,
    ) -> Result<()> {
        let refreshed = RenditionEntity::update_many()
            .col_expr(
                RenditionCol::UpdatedAt,
                sea_orm::sea_query::Expr::value(Utc::now().fixed_offset()),
            )
            .filter(RenditionCol::Id.eq(claim.id))
            .filter(RenditionCol::TenantId.eq(claim.tenant_id))
            .filter(RenditionCol::AssetId.eq(claim.asset_id))
            .filter(RenditionCol::SourceBlobId.eq(claim.source_blob_id))
            .filter(RenditionCol::RecipeHash.eq(&claim.recipe_hash))
            .filter(RenditionCol::State.eq(RenditionState::Processing.as_str()))
            .filter(RenditionCol::AttemptId.eq(attempt_id))
            .filter(RenditionCol::ResultBlobId.is_null())
            .exec(transaction)
            .await?;
        if refreshed.rows_affected != 1 {
            return Err(MediaError::RenditionInProgress(claim.id));
        }
        Ok(())
    }

    async fn ready_rendition_item_on(
        &self,
        connection: &impl ConnectionTrait,
        rendition: &crate::entities::rendition::Model,
        asset: &crate::entities::asset::Model,
    ) -> Result<Option<MediaRenditionItem>> {
        if rendition.state != RenditionState::Ready.as_str() {
            return Ok(None);
        }
        let Some(result_blob_id) = rendition.result_blob_id else {
            return Ok(None);
        };
        let Some(blob) = BlobEntity::find_by_id(result_blob_id)
            .filter(BlobCol::TenantId.eq(rendition.tenant_id))
            .filter(BlobCol::AssetId.eq(rendition.asset_id))
            .filter(BlobCol::State.eq(BlobState::Ready.as_str()))
            .one(connection)
            .await?
        else {
            return Ok(None);
        };
        let path = owned_blob_path(&blob, asset)?;
        // Corrupt ready metadata is not a valid rendition and must not be
        // silently replaced: preserve the existing result for operator repair.
        let width = blob.width.filter(|width| *width > 0);
        let height = blob.height.filter(|height| *height > 0);
        if result_blob_id == rendition.source_blob_id
            || blob.size <= 0
            || !blob.mime_type.starts_with("image/")
            || width.is_none()
            || height.is_none()
        {
            return Err(MediaError::Db(sea_orm::DbErr::Custom(
                "ready Media rendition has invalid result metadata".to_string(),
            )));
        }
        Ok(Some(MediaRenditionItem {
            id: rendition.id,
            asset_id: rendition.asset_id,
            source_blob_id: rendition.source_blob_id,
            result_blob_id,
            purpose: rendition.purpose.clone(),
            recipe_hash: rendition.recipe_hash.clone(),
            mime_type: blob.mime_type,
            size: blob.size,
            width: width.ok_or_else(invalid_object_identity)?,
            height: height.ok_or_else(invalid_object_identity)?,
            public_url: self.storage.public_url(&path).unwrap_or_default(),
            storage_path: blob.object_key,
        }))
    }

    async fn mark_rendition_failed(
        &self,
        tenant_id: Uuid,
        rendition_id: Uuid,
        attempt_id: Uuid,
        error: &str,
    ) {
        let result = RenditionEntity::update_many()
            .col_expr(
                RenditionCol::State,
                sea_orm::sea_query::Expr::value(RenditionState::Failed.as_str()),
            )
            .col_expr(
                RenditionCol::UpdatedAt,
                sea_orm::sea_query::Expr::value(Utc::now().fixed_offset()),
            )
            .col_expr(
                RenditionCol::LastError,
                sea_orm::sea_query::Expr::value(error.chars().take(4_096).collect::<String>()),
            )
            .col_expr(
                RenditionCol::AttemptId,
                sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
            )
            .filter(RenditionCol::Id.eq(rendition_id))
            .filter(RenditionCol::TenantId.eq(tenant_id))
            .filter(RenditionCol::State.eq(RenditionState::Processing.as_str()))
            .filter(RenditionCol::AttemptId.eq(attempt_id))
            .exec(&self.db)
            .await;
        if let Err(database_error) = result {
            tracing::error!(
                rendition_id = %rendition_id,
                error = %database_error,
                "Failed to persist rendition failure state"
            );
        }
    }

    pub async fn get(&self, tenant_id: Uuid, id: Uuid) -> Result<MediaItem> {
        self.get_on(&self.db, tenant_id, id).await
    }

    async fn get_on(
        &self,
        db: &impl ConnectionTrait,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<MediaItem> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if id.is_nil() {
            return Err(MediaError::NotFound(id));
        }
        let (asset, blob) = AssetEntity::find_by_id(id)
            .filter(AssetCol::TenantId.eq(tenant_id))
            .filter(AssetCol::LifecycleState.eq(AssetState::Active.as_str()))
            .find_also_related(BlobEntity)
            .one(db)
            .await?
            .ok_or(MediaError::NotFound(id))?;
        let blob = blob.ok_or(MediaError::NotFound(id))?;
        self.to_item(asset, blob)
    }

    /// Returns the opaque base-resource revision used by translation CAS.
    pub async fn translation_resource_revision(
        &self,
        tenant_id: Uuid,
        media_id: Uuid,
    ) -> Result<String> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if media_id.is_nil() {
            return Err(MediaError::NotFound(media_id));
        }
        let asset = AssetEntity::find_by_id(media_id)
            .filter(AssetCol::TenantId.eq(tenant_id))
            .filter(AssetCol::LifecycleState.eq(AssetState::Active.as_str()))
            .one(&self.db)
            .await?
            .ok_or(MediaError::NotFound(media_id))?;
        Ok(media_resource_revision(&asset))
    }

    pub async fn list(
        &self,
        tenant_id: Uuid,
        limit: u64,
        offset: u64,
    ) -> Result<(Vec<MediaItem>, u64)> {
        self.list_with_filters(tenant_id, limit, offset, false, None)
            .await
    }

    /// Match the optional literal original filename and active/ready image scope
    /// before both counting and paging. The general library does not set either filter.
    pub async fn list_with_filters(
        &self,
        tenant_id: Uuid,
        limit: u64,
        offset: u64,
        public_images_only: bool,
        filename_search: Option<&str>,
    ) -> Result<(Vec<MediaItem>, u64)> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        let limit = std::cmp::min(limit, 1000);
        let mut query = AssetEntity::find()
            .filter(AssetCol::TenantId.eq(tenant_id))
            .filter(AssetCol::LifecycleState.eq(AssetState::Active.as_str()))
            .order_by_desc(AssetCol::CreatedAt)
            .order_by_desc(AssetCol::Id)
            .filter(active_blob_filter(tenant_id, public_images_only));

        if let Some(search) = filename_search
            .map(str::trim)
            .filter(|term| !term.is_empty())
        {
            query = query.filter(filename_search_condition(search)?);
        }

        let total = query.clone().count(&self.db).await?;
        if limit == 0 || offset >= total {
            return Ok((Vec::new(), total));
        }
        let rows = query
            .find_also_related(BlobEntity)
            .limit(limit)
            .offset(offset)
            .all(&self.db)
            .await?;
        Ok((
            rows.into_iter()
                .filter_map(|(asset, blob)| blob.map(|blob| self.to_item(asset, blob)))
                .collect::<Result<Vec<_>>>()?,
            total,
        ))
    }

    /// Return the newest ready images uploaded by the actor in this tenant.
    /// The caller must pass the verified actor, not a requested uploader ID.
    pub async fn list_own_ready_images(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
    ) -> Result<Vec<rustok_media_ports::OwnMediaImageChoice>> {
        let rows = own_ready_image_query(tenant_id, actor_id)?
            .order_by_desc(AssetCol::CreatedAt)
            .order_by_desc(AssetCol::Id)
            .limit(50)
            .all(&self.db)
            .await?;
        Ok(rows
            .into_iter()
            .map(|asset| rustok_media_ports::OwnMediaImageChoice {
                id: asset.id,
                original_name: asset.original_name,
            })
            .collect())
    }

    /// Check the same eligibility used by self-service selection at write time.
    pub async fn get_own_ready_image(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        image_id: Uuid,
    ) -> Result<MediaItem> {
        let (asset, blob) = own_ready_image_query(tenant_id, actor_id)?
            .filter(AssetCol::Id.eq(image_id))
            .find_also_related(BlobEntity)
            .one(&self.db)
            .await?
            .ok_or(MediaError::NotFound(image_id))?;
        self.to_item(asset, blob.ok_or(MediaError::NotFound(image_id))?)
    }

    pub async fn list_by_module(
        &self,
        tenant_id: Uuid,
        module: &str,
        limit: u64,
        offset: u64,
    ) -> Result<(Vec<MediaItem>, u64)> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        let limit = std::cmp::min(limit, 1000);
        let normalized = normalize_owner_module(Some(module))?;
        let query = AssetEntity::find()
            .filter(AssetCol::TenantId.eq(tenant_id))
            .filter(AssetCol::OwnerModule.eq(normalized))
            .filter(AssetCol::LifecycleState.eq(AssetState::Active.as_str()))
            .filter(active_blob_filter(tenant_id, false))
            .order_by_desc(AssetCol::CreatedAt)
            .order_by_desc(AssetCol::Id);

        let total = query.clone().count(&self.db).await?;
        if limit == 0 || offset >= total {
            return Ok((Vec::new(), total));
        }
        let rows = query
            .find_also_related(BlobEntity)
            .limit(limit)
            .offset(offset)
            .all(&self.db)
            .await?;
        Ok((
            rows.into_iter()
                .filter_map(|(asset, blob)| blob.map(|blob| self.to_item(asset, blob)))
                .collect::<Result<Vec<_>>>()?,
            total,
        ))
    }

    pub async fn purge_module_media(&self, tenant_id: Uuid, module: &str) -> Result<u64> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        let normalized = normalize_owner_module(Some(module))?;
        const PAGE_SIZE: u64 = 100;
        let query = AssetEntity::find()
            .filter(AssetCol::TenantId.eq(tenant_id))
            .filter(AssetCol::OwnerModule.eq(normalized))
            .filter(AssetCol::LifecycleState.ne(AssetState::Deleted.as_str()))
            .select_only()
            .column(AssetCol::Id);

        // Bound the traversal to the initial maximum ID. This is not a
        // snapshot: callers must stop new module writes for complete cleanup.
        let Some(last_id) = query
            .clone()
            .order_by_desc(AssetCol::Id)
            .into_tuple::<Uuid>()
            .one(&self.db)
            .await?
        else {
            return Ok(0);
        };

        let mut count = 0u64;
        let mut after = None;
        loop {
            let mut page = query
                .clone()
                .filter(AssetCol::Id.lte(last_id))
                .order_by_asc(AssetCol::Id)
                .limit(PAGE_SIZE);
            if let Some(id) = after {
                page = page.filter(AssetCol::Id.gt(id));
            }
            let ids = page.into_tuple::<Uuid>().all(&self.db).await?;
            if ids.is_empty() {
                break;
            }
            // Advance even when physical deletion remains pending. A later
            // invocation or reconciliation can retry those tombstones.
            for id in ids {
                self.delete(tenant_id, id).await?;
                count += 1;
                after = Some(id);
            }
        }
        Ok(count)
    }

    pub async fn get_asset_summary(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        alt: Option<String>,
    ) -> Result<MediaAssetSummary> {
        let item = self.get(tenant_id, id).await?;
        Ok(MediaAssetSummary::from_media_item(&item, alt))
    }

    pub async fn list_asset_summaries(
        &self,
        tenant_id: Uuid,
        limit: u64,
        offset: u64,
    ) -> Result<(Vec<MediaAssetSummary>, u64)> {
        let (items, total) = self.list(tenant_id, limit, offset).await?;
        Ok((
            items
                .iter()
                .map(|item| MediaAssetSummary::from_media_item(item, None))
                .collect(),
            total,
        ))
    }

    pub async fn lookup_asset_references_exact(
        &self,
        tenant_id: Uuid,
        request: crate::MediaAssetReferenceLookupRequest,
    ) -> Result<crate::MediaAssetReferenceLookupResult> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        let owner_module = normalize_owner_module(Some(&request.owner_module))?;
        let references = AssetReferenceEntity::find()
            .filter(AssetReferenceCol::TenantId.eq(tenant_id))
            .filter(AssetReferenceCol::OwnerModule.eq(&owner_module))
            .filter(AssetReferenceCol::ReferenceId.is_in(request.reference_ids))
            .order_by_asc(AssetReferenceCol::ReferenceId)
            .all(&self.db)
            .await?
            .into_iter()
            .map(|row| MediaAssetReference {
                media_id: row.media_id,
                tenant_id: row.tenant_id,
                owner_module: row.owner_module,
                reference_id: row.reference_id,
            })
            .collect();

        Ok(crate::MediaAssetReferenceLookupResult { references })
    }

    pub async fn list_asset_references_page(
        &self,
        tenant_id: Uuid,
        request: crate::MediaAssetReferenceListRequest,
    ) -> Result<crate::MediaAssetReferenceListPage> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        let page_limit = std::cmp::min(request.limit, 1000);
        let owner_module = normalize_owner_module(Some(&request.owner_module))?;
        let mut query = AssetReferenceEntity::find()
            .filter(AssetReferenceCol::TenantId.eq(tenant_id))
            .filter(AssetReferenceCol::OwnerModule.eq(&owner_module))
            .order_by_asc(AssetReferenceCol::ReferenceId)
            .limit(page_limit.saturating_add(1));

        if let Some(after_reference_id) = request.after_reference_id {
            query = query.filter(AssetReferenceCol::ReferenceId.gt(after_reference_id));
        }

        let rows = query.all(&self.db).await?;
        let has_more = rows.len() > page_limit as usize;
        let references = rows
            .into_iter()
            .take(page_limit as usize)
            .map(|row| MediaAssetReference {
                media_id: row.media_id,
                tenant_id: row.tenant_id,
                owner_module: row.owner_module,
                reference_id: row.reference_id,
            })
            .collect::<Vec<_>>();

        Ok(crate::MediaAssetReferenceListPage {
            next_reference_id: references.last().map(|reference| reference.reference_id),
            references,
            has_more,
        })
    }

    /// Serialize Taxonomy generation admission and retirement even when a
    /// hold has not yet been created. The exact tuple is immutable; the row
    /// remains after asset or tenant deletion. Other namespaces retain their
    /// existing reference lifecycle.
    async fn lock_taxonomy_reference_generation(
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        media_id: Uuid,
        reference_id: Uuid,
    ) -> Result<bool> {
        let backend = transaction.get_database_backend();
        let values = vec![reference_id.into(), tenant_id.into(), media_id.into()];
        let result = transaction.execute_raw(Statement::from_sql_and_values(backend,
            "INSERT INTO media_taxonomy_reference_generations (reference_id,tenant_id,media_id,retired)
             VALUES ($1,$2,$3,FALSE)
             ON CONFLICT(reference_id) DO UPDATE SET reference_id=excluded.reference_id
             WHERE media_taxonomy_reference_generations.tenant_id=excluded.tenant_id
               AND media_taxonomy_reference_generations.media_id=excluded.media_id",
            values,
        )).await?;
        if result.rows_affected() != 1 {
            return Err(MediaError::AssetReferenceConflict(reference_id));
        }
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                "SELECT retired FROM media_taxonomy_reference_generations
             WHERE reference_id=$1 AND tenant_id=$2 AND media_id=$3",
                vec![reference_id.into(), tenant_id.into(), media_id.into()],
            ))
            .await?
            .ok_or_else(|| {
                MediaError::Db(sea_orm::DbErr::Custom(
                    "Taxonomy reference generation lock did not produce an exact row".into(),
                ))
            })?;
        Ok(row.try_get("", "retired")?)
    }

    pub async fn retain_asset_reference(
        &self,
        tenant_id: Uuid,
        media_id: Uuid,
        input: MediaAssetReferenceInput,
    ) -> Result<MediaAssetReference> {
        let transaction = self.db.begin().await?;
        let result = self
            .retain_asset_reference_on(&transaction, tenant_id, media_id, input)
            .await?;
        transaction.commit().await?;
        Ok(result)
    }

    pub(crate) async fn retain_asset_reference_on(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        media_id: Uuid,
        input: MediaAssetReferenceInput,
    ) -> Result<MediaAssetReference> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if media_id.is_nil() {
            return Err(MediaError::NotFound(media_id));
        }
        let owner_module = normalize_owner_module(Some(&input.owner_module))?;
        if input.reference_id.is_nil() {
            return Err(MediaError::InvalidAssetReferenceId);
        }

        if owner_module == crate::TAXONOMY_MEDIA_REFERENCE_OWNER
            && Self::lock_taxonomy_reference_generation(
                transaction,
                tenant_id,
                media_id,
                input.reference_id,
            )
            .await?
        {
            return Err(MediaError::AssetReferenceConflict(input.reference_id));
        }

        if let Some(existing) = AssetReferenceEntity::find_by_id(input.reference_id)
            .one(transaction)
            .await?
        {
            // INVARIANT: In-memory verification ensures existing reference is not held across tenant, media, or module boundaries before returning existing hold.
            if existing.tenant_id != tenant_id
                || existing.media_id != media_id
                || existing.owner_module != owner_module
            {
                return Err(MediaError::AssetReferenceConflict(input.reference_id));
            }
            return Ok(MediaAssetReference {
                media_id: existing.media_id,
                tenant_id: existing.tenant_id,
                owner_module: existing.owner_module,
                reference_id: existing.reference_id,
            });
        }

        let asset = AssetEntity::find_by_id(media_id)
            .filter(AssetCol::TenantId.eq(tenant_id))
            .one(transaction)
            .await?
            .ok_or(MediaError::NotFound(media_id))?;
        if asset.lifecycle_state != AssetState::Active.as_str() {
            return Err(MediaError::AssetReferenceNotAdmissible(media_id));
        }

        let locked = AssetEntity::update_many()
            .col_expr(
                AssetCol::UpdatedAt,
                sea_orm::sea_query::Expr::col(AssetCol::UpdatedAt),
            )
            .filter(AssetCol::TenantId.eq(tenant_id))
            .filter(AssetCol::Id.eq(media_id))
            .filter(AssetCol::LifecycleState.eq(AssetState::Active.as_str()))
            .exec(transaction)
            .await?;
        if locked.rows_affected != 1 {
            return Err(MediaError::AssetReferenceNotAdmissible(media_id));
        }

        let active_blob_id = asset
            .active_blob_id
            .ok_or(MediaError::AssetReferenceNotAdmissible(media_id))?;
        let active_blob = BlobEntity::find_by_id(active_blob_id)
            .filter(BlobCol::TenantId.eq(tenant_id))
            .filter(BlobCol::AssetId.eq(media_id))
            .one(transaction)
            .await?
            .ok_or(MediaError::AssetReferenceNotAdmissible(media_id))?;
        if active_blob.state != BlobState::Ready.as_str() {
            return Err(MediaError::AssetReferenceNotAdmissible(media_id));
        }

        AssetReferenceEntity::insert(AssetReferenceActiveModel {
            reference_id: Set(input.reference_id),
            tenant_id: Set(tenant_id),
            media_id: Set(media_id),
            owner_module: Set(owner_module.clone()),
            created_at: Set(Utc::now().fixed_offset()),
        })
        .on_conflict(
            sea_orm::sea_query::OnConflict::column(AssetReferenceCol::ReferenceId)
                .do_nothing()
                .to_owned(),
        )
        .exec(transaction)
        .await?;

        let existing = AssetReferenceEntity::find_by_id(input.reference_id)
            .one(transaction)
            .await?
            .ok_or_else(|| {
                MediaError::Db(sea_orm::DbErr::Custom(
                    "media asset reference insert did not produce a durable hold".to_string(),
                ))
            })?;
        // INVARIANT: In-memory verification ensures newly acquired or conflict-held reference belongs to this tenant, media, and owner module.
        if existing.tenant_id != tenant_id
            || existing.media_id != media_id
            || existing.owner_module != owner_module
        {
            return Err(MediaError::AssetReferenceConflict(input.reference_id));
        }

        Ok(MediaAssetReference {
            media_id: existing.media_id,
            tenant_id: existing.tenant_id,
            owner_module: existing.owner_module,
            reference_id: existing.reference_id,
        })
    }

    pub async fn release_asset_reference(
        &self,
        tenant_id: Uuid,
        media_id: Uuid,
        input: MediaAssetReferenceInput,
    ) -> Result<()> {
        let transaction = self.db.begin().await?;
        self.release_asset_reference_on(&transaction, tenant_id, media_id, input)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub(crate) async fn release_asset_reference_on(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        media_id: Uuid,
        input: MediaAssetReferenceInput,
    ) -> Result<()> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if media_id.is_nil() {
            return Err(MediaError::NotFound(media_id));
        }
        let owner_module = normalize_owner_module(Some(&input.owner_module))?;
        if input.reference_id.is_nil() {
            return Err(MediaError::InvalidAssetReferenceId);
        }

        let taxonomy = owner_module == crate::TAXONOMY_MEDIA_REFERENCE_OWNER;
        if taxonomy {
            Self::lock_taxonomy_reference_generation(
                transaction,
                tenant_id,
                media_id,
                input.reference_id,
            )
            .await?;
        }

        // Authorize the mutation itself, not a preceding read. A concurrent
        // release and reuse of the reference UUID must not remove a new
        // holder in a different tenant, asset or module.
        let deleted = AssetReferenceEntity::delete_many()
            .filter(AssetReferenceCol::ReferenceId.eq(input.reference_id))
            .filter(AssetReferenceCol::TenantId.eq(tenant_id))
            .filter(AssetReferenceCol::MediaId.eq(media_id))
            .filter(AssetReferenceCol::OwnerModule.eq(owner_module))
            .exec(transaction)
            .await?;
        // Preserve conflict reporting for an identity held by another owner,
        // and idempotent success when the reference is already absent.
        if deleted.rows_affected != 1
            && AssetReferenceEntity::find_by_id(input.reference_id)
                .one(transaction)
                .await?
                .is_some()
        {
            return Err(MediaError::AssetReferenceConflict(input.reference_id));
        }
        if taxonomy {
            let result = transaction
                .execute_raw(Statement::from_sql_and_values(
                    transaction.get_database_backend(),
                    "UPDATE media_taxonomy_reference_generations SET retired=TRUE
                 WHERE reference_id=$1 AND tenant_id=$2 AND media_id=$3",
                    vec![input.reference_id.into(), tenant_id.into(), media_id.into()],
                ))
                .await?;
            if result.rows_affected() != 1 {
                return Err(MediaError::AssetReferenceConflict(input.reference_id));
            }
        }
        Ok(())
    }

    // Called under the owner asset write fence. Keep result_blob_id as
    // historical evidence, but invalidate every live claim and ready result.
    async fn invalidate_asset_renditions(
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        asset_id: Uuid,
        reason: &str,
    ) -> Result<()> {
        RenditionEntity::update_many()
            .col_expr(
                RenditionCol::State,
                sea_orm::sea_query::Expr::value(RenditionState::Failed.as_str()),
            )
            .col_expr(
                RenditionCol::AttemptId,
                sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
            )
            .col_expr(
                RenditionCol::LastError,
                sea_orm::sea_query::Expr::value(reason),
            )
            .col_expr(
                RenditionCol::UpdatedAt,
                sea_orm::sea_query::Expr::value(Utc::now().fixed_offset()),
            )
            .filter(RenditionCol::TenantId.eq(tenant_id))
            .filter(RenditionCol::AssetId.eq(asset_id))
            .filter(RenditionCol::State.is_in([
                RenditionState::Pending.as_str(),
                RenditionState::Processing.as_str(),
                RenditionState::Ready.as_str(),
            ]))
            .exec(transaction)
            .await?;
        Ok(())
    }

    #[tracing::instrument(skip(self), fields(tenant_id = %tenant_id, id = %id))]
    pub async fn delete(&self, tenant_id: Uuid, id: Uuid) -> Result<()> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if id.is_nil() {
            return Err(MediaError::NotFound(id));
        }
        let transaction = self.db.begin().await?;
        let asset = self
            .lock_asset_for_write(&transaction, tenant_id, id)
            .await?
            .ok_or(MediaError::NotFound(id))?;
        if asset.lifecycle_state == AssetState::Deleted.as_str() {
            Self::invalidate_asset_renditions(&transaction, tenant_id, id, "owner asset deleted")
                .await?;
            transaction.commit().await?;
            return Ok(());
        }
        let retained = AssetReferenceEntity::find()
            .filter(AssetReferenceCol::TenantId.eq(tenant_id))
            .filter(AssetReferenceCol::MediaId.eq(id))
            .count(&transaction)
            .await?;
        if retained > 0 {
            return Err(MediaError::AssetReferenced(id));
        }
        if asset.lifecycle_state == AssetState::DeletePending.as_str() {
            Self::invalidate_asset_renditions(&transaction, tenant_id, id, "owner asset deleted")
                .await?;
            transaction.commit().await?;
            self.reconcile_asset_deletion(tenant_id, id).await?;
            return Ok(());
        }
        if asset.lifecycle_state != AssetState::Active.as_str()
            && asset.lifecycle_state != AssetState::Failed.as_str()
        {
            return Err(MediaError::NotFound(id));
        }
        let now = Utc::now().fixed_offset();
        let mut active: AssetActiveModel = asset.into();
        active.lifecycle_state = Set(AssetState::DeletePending.as_str().to_string());
        active.active_blob_id = Set(None);
        active.updated_at = Set(now);
        active.delete_requested_at = Set(Some(now));
        let updated_asset = active
            .update(&transaction)
            .await
            .map_err(|error| map_asset_reference_delete_error(error, id))?;
        Self::invalidate_asset_renditions(&transaction, tenant_id, id, "owner asset deleted")
            .await?;
        BlobEntity::update_many()
            .col_expr(
                BlobCol::State,
                sea_orm::sea_query::Expr::value(BlobState::DeletePending.as_str()),
            )
            .col_expr(
                BlobCol::DeleteRequestedAt,
                sea_orm::sea_query::Expr::value(now),
            )
            .filter(BlobCol::TenantId.eq(tenant_id))
            .filter(BlobCol::AssetId.eq(id))
            .filter(BlobCol::State.ne(BlobState::Deleted.as_str()))
            .exec(&transaction)
            .await?;
        let translations = TransEntity::find()
            .filter(TransCol::TenantId.eq(tenant_id))
            .filter(TransCol::AssetId.eq(id))
            .all(&transaction)
            .await?;
        let resource_revision = media_resource_revision(&updated_asset);
        for translation in translations {
            record_translation_change_in_transaction(
                &transaction,
                TranslationChangeEvidence {
                    tenant_id,
                    media_id: id,
                    locale: &translation.locale,
                    resource_revision: &resource_revision,
                    target_revision: translation.revision,
                    operation: "delete",
                    lifecycle: "deleted",
                },
            )
            .await?;
        }
        transaction.commit().await?;
        rustok_telemetry::metrics::record_media_delete(&tenant_id.to_string());
        self.reconcile_asset_deletion(tenant_id, id).await?;
        Ok(())
    }

    pub async fn upsert_translation(
        &self,
        tenant_id: Uuid,
        media_id: Uuid,
        input: UpsertTranslationInput,
    ) -> Result<MediaTranslationItem> {
        let transaction = self.db.begin().await?;
        let result = self
            .upsert_translation_on(&transaction, tenant_id, media_id, input)
            .await?;
        transaction.commit().await?;
        Ok(result)
    }

    pub(crate) async fn upsert_translation_on(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        media_id: Uuid,
        input: UpsertTranslationInput,
    ) -> Result<MediaTranslationItem> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if media_id.is_nil() {
            return Err(MediaError::NotFound(media_id));
        }
        let asset = self
            .lock_asset_for_write(transaction, tenant_id, media_id)
            .await?
            .filter(|asset| asset.lifecycle_state == AssetState::Active.as_str())
            .ok_or(MediaError::NotFound(media_id))?;
        let input = input
            .normalize()
            .map_err(|err| MediaError::InvalidLocale(err.to_string()))?;
        let locale = input.locale.into_inner();

        let existing = TransEntity::find()
            .filter(TransCol::TenantId.eq(tenant_id))
            .filter(TransCol::AssetId.eq(media_id))
            .filter(TransCol::Locale.eq(&locale))
            .one(transaction)
            .await?;

        let model = if let Some(existing) = existing {
            let next_revision =
                next_translation_revision(media_id, &existing.locale, existing.revision)?;
            let mut active: TranslationActiveModel = existing.into();
            active.revision = Set(next_revision);
            active.title = Set(input.title);
            active.alt_text = Set(input.alt_text);
            active.caption = Set(input.caption);
            active.update(transaction).await?
        } else {
            TranslationActiveModel {
                id: Set(generate_id()),
                tenant_id: Set(tenant_id),
                asset_id: Set(media_id),
                locale: Set(locale),
                revision: Set(1),
                title: Set(input.title),
                alt_text: Set(input.alt_text),
                caption: Set(input.caption),
            }
            .insert(transaction)
            .await?
        };

        let item = MediaTranslationItem {
            id: model.id,
            media_id: model.asset_id,
            locale: model.locale,
            revision: model.revision,
            title: model.title,
            alt_text: model.alt_text,
            caption: model.caption,
        };
        let resource_revision = media_resource_revision(&asset);
        record_translation_change_in_transaction(
            transaction,
            TranslationChangeEvidence {
                tenant_id,
                media_id,
                locale: &item.locale,
                resource_revision: &resource_revision,
                target_revision: item.revision,
                operation: "upsert",
                lifecycle: "active",
            },
        )
        .await?;
        Ok(item)
    }

    pub async fn apply_exact_translation(
        &self,
        tenant_id: Uuid,
        media_id: Uuid,
        input: ApplyExactMediaTranslationInput,
    ) -> Result<MediaTranslationItem> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if media_id.is_nil() {
            return Err(MediaError::NotFound(media_id));
        }
        let resource_revision = input.expected_resource_revision.clone();
        let target_locale = input.target.locale.as_str().to_string();
        let transaction = self.db.begin().await?;
        let translation = self
            .apply_exact_translation_in_transaction(&transaction, tenant_id, media_id, input)
            .await?;
        record_translation_change_in_transaction(
            &transaction,
            TranslationChangeEvidence {
                tenant_id,
                media_id,
                locale: &target_locale,
                resource_revision: &resource_revision,
                target_revision: translation.revision,
                operation: "upsert",
                lifecycle: "active",
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(translation)
    }

    pub(crate) async fn apply_exact_translation_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        media_id: Uuid,
        input: ApplyExactMediaTranslationInput,
    ) -> Result<MediaTranslationItem> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if media_id.is_nil() {
            return Err(MediaError::NotFound(media_id));
        }
        if input.source_locale == input.target.locale {
            return Err(MediaError::InvalidLocale(input.source_locale.into_inner()));
        }
        if input.expected_source_revision <= 0 {
            return Err(MediaError::InvalidTranslationRevision(
                input.expected_source_revision,
            ));
        }
        if input
            .expected_target_revision
            .is_some_and(|revision| revision <= 0)
        {
            return Err(MediaError::InvalidTranslationRevision(
                input.expected_target_revision.unwrap_or_default(),
            ));
        }

        let source_locale = input.source_locale.into_inner();
        let target_locale = input.target.locale.into_inner();
        let backend = self.db.get_database_backend();

        let asset = self
            .lock_asset_for_write(transaction, tenant_id, media_id)
            .await?
            .filter(|asset| asset.lifecycle_state == AssetState::Active.as_str())
            .ok_or(MediaError::NotFound(media_id))?;
        if media_resource_revision(&asset) != input.expected_resource_revision {
            return Err(MediaError::ResourceRevisionConflict { media_id });
        }

        let locale_query = || {
            TransEntity::find()
                .filter(TransCol::TenantId.eq(tenant_id))
                .filter(TransCol::AssetId.eq(media_id))
                .filter(TransCol::Locale.is_in([source_locale.clone(), target_locale.clone()]))
                .order_by_asc(TransCol::Locale)
        };
        let locked_translations = match backend {
            DbBackend::Sqlite => locale_query().all(transaction).await?,
            _ => locale_query().lock_exclusive().all(transaction).await?,
        };

        let source = locked_translations
            .iter()
            .find(|translation| translation.locale == source_locale)
            .ok_or_else(|| MediaError::TranslationSourceNotFound {
                media_id,
                locale: source_locale.clone(),
            })?;
        if source.revision != input.expected_source_revision {
            return Err(MediaError::TranslationRevisionConflict {
                media_id,
                locale: source_locale,
            });
        }

        let target = locked_translations
            .into_iter()
            .find(|translation| translation.locale == target_locale);
        let model = match target {
            Some(target) => {
                if input.expected_target_revision != Some(target.revision) {
                    return Err(MediaError::TranslationRevisionConflict {
                        media_id,
                        locale: target_locale,
                    });
                }
                let next_revision =
                    next_translation_revision(media_id, &target.locale, target.revision)?;
                let mut active: TranslationActiveModel = target.into();
                active.revision = Set(next_revision);
                active.title = Set(input.target.title);
                active.alt_text = Set(input.target.alt_text);
                active.caption = Set(input.target.caption);
                active.update(transaction).await?
            }
            None => {
                if input.expected_target_revision.is_some() {
                    return Err(MediaError::TranslationRevisionConflict {
                        media_id,
                        locale: target_locale,
                    });
                }
                let insert = TranslationActiveModel {
                    id: Set(generate_id()),
                    tenant_id: Set(tenant_id),
                    asset_id: Set(media_id),
                    locale: Set(target_locale.clone()),
                    revision: Set(1),
                    title: Set(input.target.title),
                    alt_text: Set(input.target.alt_text),
                    caption: Set(input.target.caption),
                }
                .insert(transaction)
                .await;
                match insert {
                    Ok(model) => model,
                    Err(error)
                        if matches!(
                            error.sql_err(),
                            Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
                        ) =>
                    {
                        return Err(MediaError::TranslationRevisionConflict {
                            media_id,
                            locale: target_locale,
                        });
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        };

        Ok(MediaTranslationItem {
            id: model.id,
            media_id: model.asset_id,
            locale: model.locale,
            revision: model.revision,
            title: model.title,
            alt_text: model.alt_text,
            caption: model.caption,
        })
    }

    pub async fn get_translations(
        &self,
        tenant_id: Uuid,
        media_id: Uuid,
    ) -> Result<Vec<MediaTranslationItem>> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        if media_id.is_nil() {
            return Err(MediaError::NotFound(media_id));
        }
        let _ = self.get(tenant_id, media_id).await?;
        let rows = TransEntity::find()
            .filter(TransCol::TenantId.eq(tenant_id))
            .filter(TransCol::AssetId.eq(media_id))
            .order_by_asc(TransCol::Locale)
            .all(&self.db)
            .await?;
        Ok(rows
            .into_iter()
            .map(|model| MediaTranslationItem {
                id: model.id,
                media_id: model.asset_id,
                locale: model.locale,
                revision: model.revision,
                title: model.title,
                alt_text: model.alt_text,
                caption: model.caption,
            })
            .collect())
    }

    /// Operator-only, read-only inventory; never authorizes deletion.
    pub async fn inventory_storage(
        &self,
        tenant_id: Uuid,
        sample_limit: u64,
    ) -> Result<crate::storage_inventory::MediaStorageInventory> {
        crate::storage_inventory::inventory(&self.db, &self.storage, tenant_id, sample_limit, false)
            .await
    }

    /// Operator-only inventory with sequential, bounded body verification of listed Ready blobs.
    pub async fn verify_storage_checksums(
        &self,
        tenant_id: Uuid,
        sample_limit: u64,
    ) -> Result<crate::storage_inventory::MediaStorageInventory> {
        crate::storage_inventory::inventory(&self.db, &self.storage, tenant_id, sample_limit, true)
            .await
    }

    /// Offline/operator diagnostic of every tenant Ready blob and active
    /// asset link, including references absent from a Storage listing.
    /// Writers and provider requests must be fenced by the caller.
    pub async fn verify_ready_storage_references(
        &self,
        tenant_id: Uuid,
    ) -> Result<crate::storage_inventory::MediaReadyReferenceVerification> {
        crate::storage_inventory::verify_ready_references(&self.db, &self.storage, tenant_id).await
    }

    #[tracing::instrument(skip(self), fields(tenant_id = %tenant_id, limit = limit))]
    pub async fn reconcile_storage(
        &self,
        tenant_id: Uuid,
        limit: u64,
    ) -> Result<MediaReconciliationReport> {
        if tenant_id.is_nil() {
            return Err(MediaError::NilTenantId);
        }
        let limit = limit.clamp(1, 1000);
        let rows = self.reconciliation_rows(Some(tenant_id), limit).await?;

        let mut report = self.reconcile_storage_rows(rows).await?;
        self.finalize_delete_pending_assets(Some(tenant_id), limit)
            .await?;
        report.merge(
            self.reconcile_upload_sessions(Some(tenant_id), limit)
                .await?,
        );
        report.merge(
            self.reconcile_object_write_intents(Some(tenant_id), limit)
                .await?,
        );
        record_reconciliation_metrics(&report);
        Ok(report)
    }

    #[tracing::instrument(skip(self), fields(limit = limit))]
    pub async fn reconcile_storage_all_tenants(
        &self,
        limit: u64,
    ) -> Result<MediaReconciliationReport> {
        let limit = limit.clamp(1, 1000);
        let rows = self.reconciliation_rows(None, limit).await?;

        let mut report = self.reconcile_storage_rows(rows).await?;
        self.finalize_delete_pending_assets(None, limit).await?;
        report.merge(self.reconcile_upload_sessions(None, limit).await?);
        report.merge(self.reconcile_object_write_intents(None, limit).await?);
        record_reconciliation_metrics(&report);
        Ok(report)
    }

    async fn reconcile_asset_deletion(&self, tenant_id: Uuid, asset_id: Uuid) -> Result<()> {
        let rows = BlobEntity::find()
            .filter(BlobCol::TenantId.eq(tenant_id))
            .filter(BlobCol::AssetId.eq(asset_id))
            .filter(BlobCol::State.eq(BlobState::DeletePending.as_str()))
            .all(&self.db)
            .await?;
        self.reconcile_storage_rows(rows).await?;
        self.finalize_asset_deletion(tenant_id, asset_id).await?;
        Ok(())
    }

    async fn reconcile_object_write_intents(
        &self,
        tenant_id: Option<Uuid>,
        limit: u64,
    ) -> Result<MediaReconciliationReport> {
        let cutoff = Utc::now().fixed_offset()
            - chrono::Duration::minutes(OBJECT_WRITE_PUBLICATION_GRACE_MINUTES);
        let mut query = WriteIntentEntity::find()
            .filter(
                Condition::any()
                    .add(WriteIntentCol::State.eq(OBJECT_WRITE_CLEANUP_PENDING))
                    .add(
                        Condition::all()
                            .add(WriteIntentCol::State.eq(OBJECT_WRITE_WRITTEN))
                            .add(WriteIntentCol::UpdatedAt.lte(cutoff)),
                    ),
            )
            .order_by_asc(WriteIntentCol::UpdatedAt)
            .order_by_asc(WriteIntentCol::Id)
            .limit(limit);
        if let Some(tenant_id) = tenant_id {
            query = query.filter(WriteIntentCol::TenantId.eq(tenant_id));
        }
        let mut report = MediaReconciliationReport::default();
        for intent in query.all(&self.db).await? {
            report.inspected += 1;
            let claimed = WriteIntentEntity::update_many()
                .col_expr(
                    WriteIntentCol::State,
                    sea_orm::sea_query::Expr::value(OBJECT_WRITE_CLEANUP_PENDING),
                )
                .col_expr(
                    WriteIntentCol::UpdatedAt,
                    sea_orm::sea_query::Expr::value(std::cmp::max(
                        Utc::now().fixed_offset(),
                        intent
                            .updated_at
                            .checked_add_signed(chrono::Duration::microseconds(1))
                            .unwrap_or(intent.updated_at),
                    )),
                )
                .filter(WriteIntentCol::Id.eq(intent.id))
                .filter(WriteIntentCol::TenantId.eq(intent.tenant_id))
                .filter(WriteIntentCol::State.eq(&intent.state))
                .filter(WriteIntentCol::ObjectKey.eq(&intent.object_key))
                .filter(WriteIntentCol::UpdatedAt.eq(intent.updated_at))
                .exec(&self.db)
                .await?;
            if claimed.rows_affected != 1 {
                continue;
            }

            // Defense in depth for old/corrupt metadata: the intent must
            // still describe an owner-generated key and no blob may own it.
            let path = canonical_write_intent_path(intent.tenant_id, intent.id, &intent.object_key);
            let published = BlobEntity::find()
                .filter(
                    Condition::any()
                        .add(BlobCol::Id.eq(intent.id))
                        .add(BlobCol::ObjectKey.eq(&intent.object_key)),
                )
                .one(&self.db)
                .await?
                .is_some();
            let Some(path) = path.filter(|_| !published) else {
                tracing::error!(intent_id = %intent.id, "Media write intent conflicts with owner metadata; preserving object");
                report.retry_later += 1;
                continue;
            };
            match self.delete_and_confirm_absence(&path).await {
                Ok(()) => {
                    let removed = WriteIntentEntity::delete_many()
                        .filter(WriteIntentCol::Id.eq(intent.id))
                        .filter(WriteIntentCol::TenantId.eq(intent.tenant_id))
                        .filter(WriteIntentCol::ObjectKey.eq(&intent.object_key))
                        .filter(WriteIntentCol::State.eq(OBJECT_WRITE_CLEANUP_PENDING))
                        .exec(&self.db)
                        .await?;
                    if removed.rows_affected == 1 {
                        report.deletions_completed += 1;
                    }
                }
                Err(error) => {
                    tracing::warn!(intent_id = %intent.id, error = %error, "Media unpublished object cleanup will retry");
                    report.retry_later += 1;
                }
            }
        }
        // "writing" means PUT outcome unknown (including process death).
        // It is deliberately not reclaimable by elapsed time alone.
        Ok(report)
    }

    async fn reconciliation_rows(
        &self,
        tenant_id: Option<Uuid>,
        limit: u64,
    ) -> Result<Vec<blob::Model>> {
        // A shared oldest-observation queue admits both deletion work and
        // integrity checks even with limit=1 and persistent backend failures.
        let mut query = BlobEntity::find()
            .filter(
                BlobCol::State
                    .is_in([BlobState::DeletePending.as_str(), BlobState::Ready.as_str()]),
            )
            .order_by_asc(BlobCol::LastReconciledAt)
            .order_by_asc(BlobCol::CreatedAt)
            .order_by_asc(BlobCol::Id)
            .limit(limit);
        if let Some(tenant_id) = tenant_id {
            query = query.filter(BlobCol::TenantId.eq(tenant_id));
        }
        Ok(query.all(&self.db).await?)
    }

    // A DELETE acknowledgement is not an observation of absence. The
    // metadata remains retryable if the provider still exposes the key.
    async fn delete_and_confirm_absence(&self, path: &Path) -> object_store::Result<()> {
        match storage_io_before(RECONCILIATION_IO_TIMEOUT, self.storage.objects.delete(path)).await
        {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
            Err(error) => return Err(error),
        }
        match storage_io_before(RECONCILIATION_IO_TIMEOUT, self.storage.objects.head(path)).await {
            Err(object_store::Error::NotFound { .. }) => Ok(()),
            Ok(_) => Err(object_store::Error::Generic {
                store: "Media",
                source: Box::new(std::io::Error::other(
                    "object remains visible after deletion",
                )),
            }),
            Err(error) => Err(error),
        }
    }

    async fn record_blob_reconciliation_retry(
        &self,
        row: &blob::Model,
        error: &object_store::Error,
    ) -> Result<bool> {
        let updated = BlobEntity::update_many()
            .col_expr(
                BlobCol::ReconcileAttempts,
                sea_orm::sea_query::Expr::value(row.reconcile_attempts.saturating_add(1)),
            )
            .col_expr(
                BlobCol::LastReconciledAt,
                sea_orm::sea_query::Expr::value(next_reconciliation_time(row)),
            )
            .col_expr(
                BlobCol::LastError,
                sea_orm::sea_query::Expr::value(Some(
                    error.to_string().chars().take(4_096).collect::<String>(),
                )),
            )
            .filter(reconciliation_snapshot(row))
            .exec(&self.db)
            .await?;
        Ok(updated.rows_affected == 1)
    }

    async fn reconcile_storage_rows(
        &self,
        rows: Vec<blob::Model>,
    ) -> Result<MediaReconciliationReport> {
        let mut report = MediaReconciliationReport::default();
        // Batch owner metadata lookups instead of one query per blob. Use
        // bounded IN lists for both SQLite and PostgreSQL.
        let mut owners = std::collections::HashMap::new();
        for batch in rows.chunks(100) {
            for asset in AssetEntity::find()
                .filter(AssetCol::Id.is_in(batch.iter().map(|row| row.asset_id)))
                .all(&self.db)
                .await?
            {
                owners.insert(asset.id, asset);
            }
        }
        for row in rows {
            report.inspected += 1;
            let path = match owners
                .get(&row.asset_id)
                .ok_or_else(invalid_object_identity)
                .and_then(|asset| owned_blob_path(&row, asset))
            {
                Ok(path) => path,
                Err(_) => {
                    let error = object_store::Error::Generic {
                        store: "Media",
                        source: Box::new(std::io::Error::other(
                            "Media object key does not match owner identity",
                        )),
                    };
                    if self.record_blob_reconciliation_retry(&row, &error).await? {
                        report.retry_later += 1;
                        tracing::warn!(blob_id = %row.id, "Media reconciliation rejected invalid object identity");
                    }
                    continue;
                }
            };
            if row.state == BlobState::DeletePending.as_str() {
                match self.delete_and_confirm_absence(&path).await {
                    Ok(()) => {
                        let now = next_reconciliation_time(&row);
                        let updated = BlobEntity::update_many()
                            .col_expr(
                                BlobCol::State,
                                sea_orm::sea_query::Expr::value(BlobState::Deleted.as_str()),
                            )
                            .col_expr(
                                BlobCol::DeletedAt,
                                sea_orm::sea_query::Expr::value(Some(now)),
                            )
                            .col_expr(
                                BlobCol::LastReconciledAt,
                                sea_orm::sea_query::Expr::value(now),
                            )
                            .col_expr(
                                BlobCol::LastError,
                                sea_orm::sea_query::Expr::value(Option::<String>::None),
                            )
                            .filter(reconciliation_snapshot(&row))
                            .exec(&self.db)
                            .await?;
                        if updated.rows_affected == 1 {
                            report.deletions_completed += 1;
                        }
                    }
                    Err(error) => {
                        if self.record_blob_reconciliation_retry(&row, &error).await? {
                            report.retry_later += 1;
                            tracing::warn!(
                                path = %row.object_key,
                                error = %error,
                                "Media object deletion remains pending"
                            );
                        }
                    }
                }
                continue;
            }

            let probe =
                storage_io_before(RECONCILIATION_IO_TIMEOUT, self.storage.objects.head(&path))
                    .await
                    .and_then(|meta| {
                        verify_reconciled_size(row.size, meta.size)?;
                        Ok(meta)
                    });
            match classify_reconciliation_probe(&probe) {
                MediaReconciliationDecision::Healthy => {
                    let updated = BlobEntity::update_many()
                        .col_expr(
                            BlobCol::LastReconciledAt,
                            sea_orm::sea_query::Expr::value(next_reconciliation_time(&row)),
                        )
                        .col_expr(
                            BlobCol::LastError,
                            sea_orm::sea_query::Expr::value(Option::<String>::None),
                        )
                        .filter(reconciliation_snapshot(&row))
                        .exec(&self.db)
                        .await?;
                    if updated.rows_affected == 1 {
                        report.healthy += 1;
                    }
                }
                MediaReconciliationDecision::MarkMissing => {
                    let asset_id = row.asset_id;
                    let blob_id = row.id;
                    let tenant_id = row.tenant_id;
                    let transaction = self.db.begin().await?;
                    // Deletion acquires the asset before its blobs. Reuse that
                    // order and never overwrite a newer lifecycle transition
                    // with a stale object-store probe.
                    let asset = self
                        .lock_asset_for_write(&transaction, tenant_id, asset_id)
                        .await?
                        .ok_or(MediaError::NotFound(asset_id))?;
                    let updated = BlobEntity::update_many()
                        .col_expr(
                            BlobCol::State,
                            sea_orm::sea_query::Expr::value(BlobState::Failed.as_str()),
                        )
                        .col_expr(
                            BlobCol::ReconcileAttempts,
                            sea_orm::sea_query::Expr::value(
                                row.reconcile_attempts.saturating_add(1),
                            ),
                        )
                        .col_expr(
                            BlobCol::LastError,
                            sea_orm::sea_query::Expr::value(Some(
                                "object missing from storage".to_string(),
                            )),
                        )
                        .col_expr(
                            BlobCol::LastReconciledAt,
                            sea_orm::sea_query::Expr::value(next_reconciliation_time(&row)),
                        )
                        .filter(reconciliation_snapshot(&row))
                        .exec(&transaction)
                        .await?;
                    if updated.rows_affected != 1 {
                        transaction.commit().await?;
                        continue;
                    }
                    if asset.active_blob_id == Some(blob_id) {
                        let now = Utc::now().fixed_offset();
                        let update = AssetEntity::update_many()
                            .col_expr(
                                AssetCol::LifecycleState,
                                sea_orm::sea_query::Expr::value(AssetState::Failed.as_str()),
                            )
                            .col_expr(AssetCol::UpdatedAt, sea_orm::sea_query::Expr::value(now))
                            .filter(AssetCol::Id.eq(asset_id))
                            .filter(AssetCol::TenantId.eq(tenant_id))
                            .filter(AssetCol::LifecycleState.eq(AssetState::Active.as_str()))
                            .exec(&transaction)
                            .await?;
                        if update.rows_affected == 1 {
                            Self::invalidate_asset_renditions(
                                &transaction,
                                tenant_id,
                                asset_id,
                                "owner source object missing from storage",
                            )
                            .await?;
                            let updated_asset = AssetEntity::find_by_id(asset_id)
                                .filter(AssetCol::TenantId.eq(tenant_id))
                                .one(&transaction)
                                .await?
                                .ok_or(MediaError::NotFound(asset_id))?;
                            let translations = TransEntity::find()
                                .filter(TransCol::TenantId.eq(tenant_id))
                                .filter(TransCol::AssetId.eq(asset_id))
                                .all(&transaction)
                                .await?;
                            let resource_revision = media_resource_revision(&updated_asset);
                            for translation in translations {
                                record_translation_change_in_transaction(
                                    &transaction,
                                    TranslationChangeEvidence {
                                        tenant_id,
                                        media_id: asset_id,
                                        locale: &translation.locale,
                                        resource_revision: &resource_revision,
                                        target_revision: translation.revision,
                                        operation: "unavailable",
                                        lifecycle: "unavailable",
                                    },
                                )
                                .await?;
                            }
                        }
                    } else {
                        RenditionEntity::update_many()
                            .col_expr(
                                RenditionCol::State,
                                sea_orm::sea_query::Expr::value(RenditionState::Failed.as_str()),
                            )
                            .col_expr(
                                RenditionCol::ResultBlobId,
                                sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
                            )
                            .col_expr(
                                RenditionCol::AttemptId,
                                sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
                            )
                            .col_expr(
                                RenditionCol::LastError,
                                sea_orm::sea_query::Expr::value(
                                    "rendition object missing from storage",
                                ),
                            )
                            .col_expr(
                                RenditionCol::UpdatedAt,
                                sea_orm::sea_query::Expr::value(Utc::now().fixed_offset()),
                            )
                            .filter(RenditionCol::TenantId.eq(tenant_id))
                            .filter(RenditionCol::AssetId.eq(asset_id))
                            .filter(RenditionCol::State.eq(RenditionState::Ready.as_str()))
                            .filter(RenditionCol::ResultBlobId.eq(blob_id))
                            .exec(&transaction)
                            .await?;
                    }
                    transaction.commit().await?;
                    report.missing_marked += 1;
                }
                MediaReconciliationDecision::RetryLater => {
                    if let Err(error) = probe
                        && self.record_blob_reconciliation_retry(&row, &error).await?
                    {
                        report.retry_later += 1;
                        tracing::warn!(
                            path = %row.object_key,
                            error = %error,
                            "Media storage reconciliation will retry"
                        );
                    }
                }
            }
        }

        Ok(report)
    }

    async fn finalize_delete_pending_assets(
        &self,
        tenant_id: Option<Uuid>,
        limit: u64,
    ) -> Result<()> {
        let mut query = AssetEntity::find()
            .filter(asset_deletion_ready())
            .order_by_asc(AssetCol::DeleteRequestedAt)
            .order_by_asc(AssetCol::Id)
            .limit(limit);
        if let Some(tenant_id) = tenant_id {
            query = query.filter(AssetCol::TenantId.eq(tenant_id));
        }
        let pending_assets = query.all(&self.db).await?;
        for asset in pending_assets {
            self.finalize_asset_deletion(asset.tenant_id, asset.id)
                .await?;
        }
        Ok(())
    }

    async fn finalize_asset_deletion(&self, tenant_id: Uuid, asset_id: Uuid) -> Result<()> {
        let now = Utc::now().fixed_offset();
        AssetEntity::update_many()
            .col_expr(
                AssetCol::LifecycleState,
                sea_orm::sea_query::Expr::value(AssetState::Deleted.as_str()),
            )
            .col_expr(AssetCol::DeletedAt, sea_orm::sea_query::Expr::value(now))
            .col_expr(AssetCol::UpdatedAt, sea_orm::sea_query::Expr::value(now))
            .filter(AssetCol::TenantId.eq(tenant_id))
            .filter(AssetCol::Id.eq(asset_id))
            .filter(asset_deletion_ready())
            .exec(&self.db)
            .await?;
        Ok(())
    }

    async fn reconcile_upload_sessions(
        &self,
        tenant_id: Option<Uuid>,
        limit: u64,
    ) -> Result<MediaReconciliationReport> {
        let now = Utc::now().fixed_offset();
        // A signed PUT can recreate staging until expiry. Old early cleanup
        // markers are not proof of post-expiry cleanup.
        let needs_cleanup = || {
            Condition::any()
                .add(UploadSessionCol::StagingDeletedAt.is_null())
                .add(
                    sea_orm::sea_query::Expr::col(UploadSessionCol::StagingDeletedAt)
                        .lt(sea_orm::sea_query::Expr::col(UploadSessionCol::ExpiresAt)),
                )
        };
        let mut query = UploadSessionEntity::find()
            .filter(UploadSessionCol::ExpiresAt.lte(now))
            .filter(needs_cleanup())
            .order_by_asc(UploadSessionCol::UpdatedAt)
            .order_by_asc(UploadSessionCol::ExpiresAt)
            .order_by_asc(UploadSessionCol::Id)
            .limit(limit);
        if let Some(tenant_id) = tenant_id {
            query = query.filter(UploadSessionCol::TenantId.eq(tenant_id));
        }
        let sessions = query.all(&self.db).await?;
        let mut report = MediaReconciliationReport::default();

        for candidate in sessions {
            report.upload_sessions_inspected += 1;
            let transaction = self.db.begin().await?;
            let locked = UploadSessionEntity::update_many()
                .col_expr(
                    UploadSessionCol::UpdatedAt,
                    sea_orm::sea_query::Expr::col(UploadSessionCol::UpdatedAt),
                )
                .filter(UploadSessionCol::Id.eq(candidate.id))
                .filter(UploadSessionCol::TenantId.eq(candidate.tenant_id))
                .filter(UploadSessionCol::ExpiresAt.lte(now))
                .filter(needs_cleanup())
                .exec(&transaction)
                .await?;
            if locked.rows_affected != 1 {
                transaction.commit().await?;
                continue;
            }
            let session = UploadSessionEntity::find_by_id(candidate.id)
                .filter(UploadSessionCol::TenantId.eq(candidate.tenant_id))
                .one(&transaction)
                .await?
                .ok_or(MediaError::NotFound(candidate.id))?;
            let path = match owned_staging_path(&session) {
                Ok(path) => path,
                Err(_) => {
                    UploadSessionEntity::update_many()
                        .col_expr(
                            UploadSessionCol::UpdatedAt,
                            sea_orm::sea_query::Expr::value(std::cmp::max(
                                Utc::now().fixed_offset(),
                                session.updated_at,
                            )),
                        )
                        .col_expr(
                            UploadSessionCol::LastError,
                            sea_orm::sea_query::Expr::value(Some(
                                "Media staging key does not match owner identity".to_string(),
                            )),
                        )
                        .filter(UploadSessionCol::Id.eq(session.id))
                        .filter(UploadSessionCol::TenantId.eq(session.tenant_id))
                        .exec(&transaction)
                        .await?;
                    transaction.commit().await?;
                    report.retry_later += 1;
                    tracing::warn!(upload_session_id = %session.id, "Media staging cleanup rejected invalid object identity");
                    continue;
                }
            };
            let completed = AssetEntity::find()
                .filter(AssetCol::TenantId.eq(session.tenant_id))
                .filter(AssetCol::UploadSessionId.eq(session.id))
                .one(&transaction)
                .await?
                .is_some();
            let state = if completed {
                UploadState::Completed
            } else if session.state == UploadState::Failed.as_str() {
                UploadState::Failed
            } else if session.state == UploadState::Completed.as_str() {
                // Preserve inconsistent completion evidence for an operator.
                // Rotate it behind other candidates instead of aborting the
                // whole batch or treating the staging object as disposable.
                let next = session
                    .updated_at
                    .checked_add_signed(chrono::Duration::microseconds(1))
                    .unwrap_or(session.updated_at);
                UploadSessionEntity::update_many()
                    .col_expr(
                        UploadSessionCol::UpdatedAt,
                        sea_orm::sea_query::Expr::value(std::cmp::max(
                            Utc::now().fixed_offset(),
                            next,
                        )),
                    )
                    .col_expr(
                        UploadSessionCol::LastError,
                        sea_orm::sea_query::Expr::value(
                            "completed media upload session has no asset",
                        ),
                    )
                    .filter(UploadSessionCol::Id.eq(session.id))
                    .filter(UploadSessionCol::TenantId.eq(session.tenant_id))
                    .exec(&transaction)
                    .await?;
                transaction.commit().await?;
                report.retry_later += 1;
                tracing::error!(upload_session_id = %session.id, "Completed media upload session has no asset; preserving staging");
                continue;
            } else {
                UploadState::Expired
            };
            UploadSessionEntity::update_many()
                .col_expr(
                    UploadSessionCol::State,
                    sea_orm::sea_query::Expr::value(state.as_str()),
                )
                .col_expr(
                    UploadSessionCol::AttemptId,
                    sea_orm::sea_query::Expr::value(Option::<Uuid>::None),
                )
                .col_expr(
                    UploadSessionCol::UpdatedAt,
                    sea_orm::sea_query::Expr::value(std::cmp::max(
                        Utc::now().fixed_offset(),
                        session.updated_at,
                    )),
                )
                .col_expr(
                    UploadSessionCol::CompletedAt,
                    sea_orm::sea_query::Expr::value(
                        completed.then_some(session.completed_at.unwrap_or(now)),
                    ),
                )
                .filter(UploadSessionCol::Id.eq(session.id))
                .filter(UploadSessionCol::TenantId.eq(session.tenant_id))
                .exec(&transaction)
                .await?;
            transaction.commit().await?;

            // No object-store I/O while holding the SQL write fence.
            match self.delete_and_confirm_absence(&path).await {
                Ok(()) => {
                    let deleted = UploadSessionEntity::update_many()
                        .col_expr(
                            UploadSessionCol::StagingDeletedAt,
                            sea_orm::sea_query::Expr::value(Some(Utc::now().fixed_offset())),
                        )
                        .filter(UploadSessionCol::Id.eq(session.id))
                        .filter(UploadSessionCol::TenantId.eq(session.tenant_id))
                        .filter(UploadSessionCol::StagingKey.eq(&session.staging_key))
                        .filter(staging_owner_condition(&session))
                        .filter(needs_cleanup())
                        .exec(&self.db)
                        .await?;
                    if deleted.rows_affected == 1 {
                        report.staging_objects_deleted += 1;
                        if state == UploadState::Expired {
                            report.upload_sessions_expired += 1;
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(upload_session_id = %session.id, error = %error, "Media staging cleanup will retry");
                    report.retry_later += 1;
                }
            }
        }

        Ok(report)
    }

    fn to_item(
        &self,
        asset: crate::entities::asset::Model,
        blob: blob::Model,
    ) -> Result<MediaItem> {
        media_item_from_storage(&self.storage, asset, blob)
    }
}

fn own_ready_image_query(tenant_id: Uuid, actor_id: Uuid) -> Result<sea_orm::Select<AssetEntity>> {
    if tenant_id.is_nil() {
        return Err(MediaError::NilTenantId);
    }
    if actor_id.is_nil() {
        return Err(MediaError::Forbidden);
    }
    Ok(AssetEntity::find()
        .filter(AssetCol::TenantId.eq(tenant_id))
        .filter(AssetCol::UploadedBy.eq(actor_id))
        .filter(AssetCol::LifecycleState.eq(AssetState::Active.as_str()))
        .filter(active_blob_filter(tenant_id, true)))
}

fn active_blob_filter(tenant_id: Uuid, ready_images_only: bool) -> sea_orm::sea_query::SimpleExpr {
    use sea_orm::sea_query::{Expr, Query};

    // Count and page only assets whose active blob belongs to that exact
    // asset and tenant. Older blobs cannot make an asset eligible.
    let mut active_blobs = Query::select()
        .column(BlobCol::Id)
        .from(BlobEntity)
        .and_where(BlobCol::TenantId.eq(tenant_id))
        .and_where(Expr::col((BlobEntity, BlobCol::AssetId)).equals((AssetEntity, AssetCol::Id)))
        .to_owned();
    if ready_images_only {
        active_blobs
            .and_where(BlobCol::State.eq(BlobState::Ready.as_str()))
            .and_where(BlobCol::MimeType.like("image/%"));
    }
    AssetCol::ActiveBlobId.in_subquery(active_blobs)
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use chrono::Utc;
    use uuid::Uuid;

    use super::{
        MediaReconciliationDecision, MediaReconciliationReport, classify_reconciliation_probe,
        normalize_original_name, validate_upload_policy, verify_media_type,
    };
    use crate::{
        dto::{DEFAULT_MAX_SIZE, UploadInput},
        error::MediaError,
    };

    fn upload_input(content_type: &str, data: Vec<u8>) -> UploadInput {
        UploadInput {
            tenant_id: Uuid::new_v4(),
            uploaded_by: None,
            original_name: "asset.bin".to_string(),
            content_type: content_type.to_string(),
            data: Bytes::from(data),
            owner_module: None,
        }
    }

    #[tokio::test]
    async fn staging_admission_and_read_timeout_are_retryable() {
        let slots = tokio::sync::Semaphore::new(1);
        let permit = super::try_staging_slot(&slots).unwrap();
        assert!(matches!(
            super::try_staging_slot(&slots),
            Err(MediaError::Storage(_))
        ));
        let result = super::read_staging_before(
            std::time::Duration::from_millis(20),
            std::future::pending::<crate::Result<()>>(),
        )
        .await;
        assert!(matches!(result, Err(MediaError::Storage(_))));
        drop(permit);
        assert!(super::try_staging_slot(&slots).is_ok());
    }

    #[tokio::test]
    async fn storage_timeout_is_retryable_not_missing() {
        let result = super::storage_io_before(
            std::time::Duration::from_millis(20),
            std::future::pending::<object_store::Result<object_store::ObjectMeta>>(),
        )
        .await;
        assert_eq!(
            classify_reconciliation_probe(&result),
            MediaReconciliationDecision::RetryLater
        );
        let error =
            crate::ports::media_error_to_port_error(MediaError::Storage(result.unwrap_err()));
        assert!(error.retryable);
        assert_eq!(error.kind, rustok_api::PortErrorKind::Unavailable);
        assert!(super::verify_reconciled_size(6, 6).is_ok());
        for (expected, actual) in [(6, 5), (6, 7), (0, 0), (-1, 0)] {
            assert!(super::verify_reconciled_size(expected, actual).is_err());
        }
    }

    #[tokio::test]
    async fn bounded_media_read_rejects_untrusted_body_length_and_range() {
        use object_store::{ObjectStoreExt, memory::InMemory, path::Path};

        let store = InMemory::new();
        let path = Path::from("media-test");
        store
            .put(&path, Bytes::from_static(b"data").into())
            .await
            .unwrap();
        let exact = store.get(&path).await.unwrap();
        assert_eq!(
            super::read_exact_media_body(exact, 4, "image/png")
                .await
                .unwrap(),
            Bytes::from_static(b"data"),
        );

        for expected in [3, 5] {
            let mut result = store.get(&path).await.unwrap();
            result.meta.size = expected;
            result.range = 0..expected;
            assert!(matches!(
                super::read_exact_media_body(result, expected, "image/png").await,
                Err(MediaError::InvalidMediaContent { .. })
            ));
        }

        let mut result = store.get(&path).await.unwrap();
        result.range = 1..4;
        assert!(matches!(
            super::read_exact_media_body(result, 4, "image/png").await,
            Err(MediaError::InvalidMediaContent { .. })
        ));

        let result = store.get(&path).await.unwrap();
        assert!(matches!(
            super::read_exact_media_body(result, DEFAULT_MAX_SIZE + 1, "image/png").await,
            Err(MediaError::FileTooLarge { .. })
        ));
    }

    #[test]
    fn reconciliation_report_helpers_expose_operability_state() {
        let empty = MediaReconciliationReport::default();
        assert!(empty.is_empty());
        assert!(empty.completed_without_retry());
        assert!(!empty.should_retry());
        assert_eq!(empty.changed_records(), 0);

        let report = MediaReconciliationReport {
            inspected: 3,
            healthy: 1,
            missing_marked: 1,
            deletions_completed: 0,
            retry_later: 1,
            ..MediaReconciliationReport::default()
        };

        assert!(!report.is_empty());
        assert_eq!(report.changed_records(), 1);
        assert!(!report.completed_without_retry());
        assert!(report.should_retry());
    }

    #[test]
    fn validate_upload_policy_accepts_supported_signature() {
        let input = upload_input("image/png", b"\x89PNG\r\n\x1a\nrest".to_vec());
        let (size, media_type) = validate_upload_policy(&input).expect("valid PNG");
        assert_eq!(size, input.data.len() as u64);
        assert_eq!(media_type.mime_type, "image/png");
        assert_eq!(media_type.extension, "png");
    }

    #[test]
    fn validate_upload_policy_rejects_unsupported_or_spoofed_content() {
        let html = upload_input("image/png", b"<html><script>alert(1)</script>".to_vec());
        assert!(matches!(
            validate_upload_policy(&html),
            Err(MediaError::InvalidMediaContent { .. })
        ));

        let svg = upload_input("image/svg+xml", b"<svg onload='alert(1)'>".to_vec());
        assert!(matches!(
            validate_upload_policy(&svg),
            Err(MediaError::UnsupportedMimeType(_))
        ));
    }

    #[test]
    fn validate_upload_policy_rejects_payloads_over_limit() {
        let input = upload_input("application/pdf", vec![0_u8; DEFAULT_MAX_SIZE as usize + 1]);
        let error = validate_upload_policy(&input).expect_err("oversized upload must be rejected");
        assert!(matches!(
            error,
            MediaError::FileTooLarge { size, max }
                if size == DEFAULT_MAX_SIZE + 1 && max == DEFAULT_MAX_SIZE
        ));
    }

    #[test]
    fn upload_signing_reserves_time_within_the_persisted_expiry() {
        use std::time::Duration;
        let id = Uuid::new_v4();
        let now = chrono::DateTime::<Utc>::from_timestamp(1_800_000_000, 500_000_000).unwrap();
        let expires_at = now + chrono::Duration::milliseconds(120_400);
        let (lifetime, budget, advertised) =
            super::upload_signing_window(id, now, expires_at).unwrap();
        assert_eq!(lifetime, Duration::from_secs(115));
        assert_eq!(budget, Duration::from_millis(5_400));
        assert_eq!(advertised, now + chrono::Duration::milliseconds(114_500));
        assert!(advertised < expires_at);
        assert!(matches!(
            super::upload_signing_window(id, now, now + chrono::Duration::milliseconds(999)),
            Err(MediaError::UploadSessionExpired(expired)) if expired == id
        ));
        assert!(super::upload_signing_window(id, now, now).is_err());
        let (lifetime, budget, _) =
            super::upload_signing_window(id, now, now + chrono::Duration::milliseconds(1_500))
                .unwrap();
        assert_eq!(lifetime, Duration::from_secs(1));
        assert_eq!(budget, Duration::from_millis(500));
    }

    #[test]
    fn iso_bmff_brand_validation_stays_inside_the_declared_box() {
        let mut data = b"\0\0\0\x10ftypisom\0\0\0\0".to_vec();
        data.extend_from_slice(b"\0\0\0\x0cmdatqt  ");
        assert!(verify_media_type("video/mp4", &data).is_ok());
        assert!(matches!(
            verify_media_type("video/quicktime", &data),
            Err(MediaError::InvalidMediaContent { .. })
        ));
        assert!(verify_media_type("video/mp4", b"\0\0\0\x20ftypisom").is_err());
        assert!(verify_media_type("audio/mp4", b"\0\0\0\x08ftyp").is_err());
        assert!(verify_media_type("video/mp4", b"\0\0\0\x11ftypisom\0\0\0\0x").is_err());
        assert!(verify_media_type("video/quicktime", b"\0\0\0\x14ftypisom\0\0\0\0qt  ").is_ok());
        assert!(super::is_iso_bmff_brand(
            b"\0\0\0\x01ftyp\0\0\0\0\0\0\0\x18avif\0\0\0\0",
            &[b"avif"]
        ));
    }

    #[test]
    fn content_type_parameters_are_normalized() {
        let media_type = verify_media_type("application/pdf; charset=binary", b"%PDF-1.7\n")
            .expect("PDF signature");
        assert_eq!(media_type.mime_type, "application/pdf");
    }

    #[test]
    fn uploaded_display_name_cannot_preserve_path_components() {
        assert_eq!(normalize_original_name("../../evil.png", "png"), "evil.png");
        assert_eq!(
            normalize_original_name("..\\..\\evil.png", "png"),
            "evil.png"
        );
        assert_eq!(normalize_original_name("...", "jpg"), "upload.jpg");
    }

    #[test]
    fn row_locator_requires_exact_identity_zone_and_creation_date() {
        use rustok_storage::{ObjectKey, ObjectScope, ObjectZone};
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        let now = Utc::now();
        for scope in [
            ObjectScope::Tenant(tenant),
            ObjectScope::TenantModule {
                tenant_id: tenant,
                module: "general".into(),
            },
        ] {
            let key =
                ObjectKey::chronological("media", ObjectZone::Staging, scope, now, id, "upload")
                    .unwrap();
            let raw = key.to_string();
            let date = now.fixed_offset();
            assert_eq!(
                super::canonical_row_path(tenant, id, ObjectZone::Staging, date, &raw),
                Some(key.into_path()),
            );
            assert!(
                super::canonical_row_path(Uuid::new_v4(), id, ObjectZone::Staging, date, &raw,)
                    .is_none()
            );
            assert!(
                super::canonical_row_path(tenant, Uuid::new_v4(), ObjectZone::Staging, date, &raw,)
                    .is_none()
            );
            assert!(
                super::canonical_row_path(tenant, id, ObjectZone::Objects, date, &raw,).is_none()
            );
            assert!(
                super::canonical_row_path(
                    tenant,
                    id,
                    ObjectZone::Staging,
                    date - chrono::Duration::days(1),
                    &raw,
                )
                .is_none()
            );
            assert!(
                super::canonical_row_path(
                    tenant,
                    id,
                    ObjectZone::Staging,
                    date,
                    &raw.replace(".upload", ".png"),
                )
                .is_none()
            );
        }
    }

    #[test]
    fn write_intent_cleanup_requires_exact_canonical_key() {
        use rustok_storage::{ObjectKey, ObjectScope, ObjectZone};
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        let key = ObjectKey::chronological(
            "media",
            ObjectZone::Objects,
            ObjectScope::TenantModule {
                tenant_id: tenant,
                module: "general".to_string(),
            },
            Utc::now(),
            id,
            "png",
        )
        .unwrap();
        let raw = key.to_string();
        assert_eq!(
            super::canonical_write_intent_path(tenant, id, &raw),
            Some(key.into_path())
        );
        assert!(super::canonical_write_intent_path(Uuid::new_v4(), id, &raw).is_none());
        assert!(super::canonical_write_intent_path(tenant, Uuid::new_v4(), &raw).is_none());
        assert!(
            super::canonical_write_intent_path(
                tenant,
                id,
                &raw.replace("/general/", "/general/extra/")
            )
            .is_none()
        );
        assert!(
            super::canonical_write_intent_path(tenant, id, &raw.replace("/objects/", "/staging/"))
                .is_none()
        );
    }

    #[test]
    fn reconciliation_marks_missing_objects_without_deleting_evidence() {
        assert_eq!(
            classify_reconciliation_probe(&Err(object_store::Error::NotFound {
                path: "missing".to_string(),
                source: Box::new(std::io::Error::new(std::io::ErrorKind::NotFound, "missing",)),
            })),
            MediaReconciliationDecision::MarkMissing
        );
    }

    #[test]
    fn reconciliation_keeps_readable_objects_and_retries_transient_errors() {
        assert_eq!(
            classify_reconciliation_probe(&Ok(object_store::ObjectMeta {
                location: object_store::path::Path::from("media/object"),
                last_modified: Utc::now(),
                size: 6,
                e_tag: None,
                version: None,
            })),
            MediaReconciliationDecision::Healthy
        );
        assert_eq!(
            classify_reconciliation_probe(&Err(object_store::Error::Generic {
                store: "test",
                source: Box::new(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout",)),
            })),
            MediaReconciliationDecision::RetryLater
        );
    }

    #[test]
    fn owner_module_normalization() {
        use super::normalize_owner_module;

        assert_eq!(normalize_owner_module(None).unwrap(), "general");
        assert_eq!(normalize_owner_module(Some("")).unwrap(), "general");
        assert_eq!(normalize_owner_module(Some("   ")).unwrap(), "general");
        assert_eq!(normalize_owner_module(Some("Blog")).unwrap(), "blog");
        assert_eq!(
            normalize_owner_module(Some("blog_posts")).unwrap(),
            "blog-posts"
        );
        assert_eq!(
            normalize_owner_module(Some("forum-attachments")).unwrap(),
            "forum-attachments"
        );
        assert!(normalize_owner_module(Some("invalid/module")).is_err());
        assert!(normalize_owner_module(Some("-leading-dash")).is_err());
        assert!(normalize_owner_module(Some(&"a".repeat(65))).is_err());
    }

    #[tokio::test]
    async fn nil_tenant_id_is_consistently_rejected() {
        use sea_orm::Database;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        assert!(matches!(
            super::load_media_usage_snapshot(&db, Uuid::nil()).await,
            Err(MediaError::NilTenantId)
        ));
    }
}
