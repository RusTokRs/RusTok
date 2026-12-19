use std::{future::Future, time::Duration};

use axum::{
    Json,
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, Query, State, multipart::MultipartError},
    http::{
        HeaderMap, Response, StatusCode,
        header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, ETAG, IF_NONE_MATCH, VARY},
    },
};
use rustok_api::{
    Action, AuthContext, HostRuntimeContext, Permission, PortError, PortErrorKind, Resource,
    TenantContext, has_effective_permission,
};
use rustok_storage::StorageRuntime;
use rustok_web::{HttpError, HttpResult};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    time::Instant,
};
use uuid::Uuid;

use crate::{
    MediaError, MediaPublicImageService, MediaService, UploadInput,
    dto::{DEFAULT_MAX_SIZE, MediaItem, MediaTranslationItem, UpsertTranslationInput},
};

const MULTIPART_OVERHEAD_BYTES: u64 = 1024 * 1024;
const PROFILE_IMAGE_BODY_LIMIT: usize = crate::PROFILE_IMAGE_MAX_BYTES as usize + 8 * 1024;
const PUBLIC_IMAGE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";
const PUBLIC_IMAGE_VARY: &str = "X-Tenant-ID, X-Tenant-Slug";

// Independent ingress/egress budgets are process-wide, not per router,
// service instance or tenant. Do not queue unbounded body-bearing requests.
static HTTP_UPLOAD_SLOTS: Semaphore = Semaphore::const_new(2);
static HTTP_IMAGE_SLOTS: Semaphore = Semaphore::const_new(4);
const MULTIPART_READ_TIMEOUT: Duration = Duration::from_secs(120);
const PUBLIC_IMAGE_READ_TIMEOUT: Duration = Duration::from_secs(30);

fn try_body_slot(slots: &'static Semaphore) -> HttpResult<SemaphorePermit<'static>> {
    slots.try_acquire().map_err(|_| {
        HttpError::service_unavailable("media_body_busy", "Media body capacity is busy")
            .with_retryable(true)
    })
}

async fn read_multipart_before<T>(
    deadline: Instant,
    read: impl Future<Output = T>,
) -> HttpResult<T> {
    tokio::time::timeout_at(deadline, read).await.map_err(|_| {
        HttpError::new(
            StatusCode::REQUEST_TIMEOUT,
            "media_upload_read_timeout",
            "Media upload body read timed out",
        )
        .with_retryable(true)
    })
}

fn multipart_error(error: MultipartError) -> HttpError {
    match error.status() {
        StatusCode::PAYLOAD_TOO_LARGE => HttpError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "media_file_too_large",
            "Media upload request exceeds the body size limit",
        ),
        status if status.is_server_error() => {
            tracing::warn!(error = %error, "Media multipart body could not be read");
            HttpError::internal("Media upload body could not be read").with_retryable(true)
        }
        _ => HttpError::bad_request("media_bad_request", "Expected exactly one file"),
    }
}

// Validate the complete single-file envelope before allowing owner persistence.
async fn read_single_file(
    multipart: &mut Multipart,
    deadline: Instant,
) -> HttpResult<(String, String, bytes::Bytes)> {
    let invalid = || HttpError::bad_request("media_bad_request", "Expected exactly one file");
    let field = read_multipart_before(deadline, multipart.next_field())
        .await?
        .map_err(multipart_error)?
        .ok_or_else(invalid)?;
    if field.name() != Some("file") {
        return Err(invalid());
    }
    let file_name = field.file_name().ok_or_else(invalid)?.to_string();
    let mime = field.content_type().ok_or_else(invalid)?.to_string();
    let data = read_multipart_before(deadline, field.bytes())
        .await?
        .map_err(multipart_error)?;
    if read_multipart_before(deadline, multipart.next_field())
        .await?
        .map_err(multipart_error)?
        .is_some()
    {
        return Err(invalid());
    }
    Ok((file_name, mime, data))
}

// If-None-Match uses weak comparison for GET, including repeated field lines.
// Commas inside an opaque entity tag are not list separators.
fn matches_if_none_match(headers: &HeaderMap, etag: &str) -> bool {
    headers.get_all(IF_NONE_MATCH).iter().any(|value| {
        let value = value.as_bytes().trim_ascii();
        if value == b"*" {
            return true;
        }
        let mut quoted = false;
        value
            .split(|byte| {
                if *byte == b'"' {
                    quoted = !quoted;
                }
                *byte == b',' && !quoted
            })
            .any(|candidate| {
                let candidate = candidate.trim_ascii();
                candidate.strip_prefix(b"W/").unwrap_or(candidate) == etag.as_bytes()
            })
    })
}

// The transport can retain or clone Bytes after the handler returns.
// Attach admission to the backing allocation, not just to the handler.
struct AdmittedImageBytes {
    bytes: bytes::Bytes,
    _permit: SemaphorePermit<'static>,
}

impl AsRef<[u8]> for AdmittedImageBytes {
    fn as_ref(&self) -> &[u8] {
        self.bytes.as_ref()
    }
}

fn admitted_image_bytes(bytes: bytes::Bytes, permit: SemaphorePermit<'static>) -> bytes::Bytes {
    bytes::Bytes::from_owner(AdmittedImageBytes {
        bytes,
        _permit: permit,
    })
}

#[derive(Clone)]
pub struct MediaHttpRuntime {
    db: sea_orm::DatabaseConnection,
    storage: StorageRuntime,
}

impl MediaHttpRuntime {
    fn db_clone(&self) -> sea_orm::DatabaseConnection {
        self.db.clone()
    }

    fn storage(&self) -> StorageRuntime {
        self.storage.clone()
    }
}

impl MediaHttpRuntime {
    fn from_host(runtime: &HostRuntimeContext) -> Result<Self, MediaError> {
        let storage = runtime
            .shared_get::<StorageRuntime>()
            .ok_or(MediaError::MissingStorageRuntime)?;
        Ok(Self {
            db: runtime.db_clone(),
            storage,
        })
    }
}

fn media_error(error: MediaError) -> HttpError {
    match error {
        MediaError::OwnerOperation(error) => rustok_web::port_error_to_http_error(error),
        MediaError::NotFound(_) => HttpError::not_found("media_not_found", "Media asset not found"),
        MediaError::Forbidden => HttpError::forbidden("media_access_denied", "Access denied"),
        MediaError::UnsupportedMimeType(content_type) => HttpError::bad_request(
            "unsupported_media_type",
            format!("Unsupported media type: {content_type}"),
        ),
        MediaError::InvalidMediaContent { declared, reason } => HttpError::bad_request(
            "invalid_media_content",
            format!("Invalid {declared} upload: {reason}"),
        ),
        MediaError::FileTooLarge { size, max } => HttpError::bad_request(
            "media_file_too_large",
            format!("File too large: {size} bytes (max {max} bytes)"),
        ),
        error @ (MediaError::Storage(_) | MediaError::StorageKey(_) | MediaError::Db(_)) => {
            let error = crate::ports::media_error_to_port_error(error);
            HttpError::internal(error.message).with_retryable(error.retryable)
        }
        MediaError::InvalidFilenameSearch => HttpError::bad_request(
            "invalid_media_filename_search",
            MediaError::InvalidFilenameSearch.to_string(),
        ),
        MediaError::InvalidLocale(locale) => {
            HttpError::bad_request("invalid_media_locale", format!("Invalid locale: {locale}"))
        }
        MediaError::InvalidTranslationRevision(revision) => HttpError::bad_request(
            "invalid_media_translation_revision",
            format!("Invalid media translation revision: {revision}"),
        ),
        MediaError::TranslationSourceNotFound { .. } => HttpError::not_found(
            "media_translation_source_not_found",
            "Exact source media translation was not found",
        ),
        MediaError::TranslationRevisionConflict { .. } => HttpError::new(
            StatusCode::CONFLICT,
            "media_translation_revision_conflict",
            "Media translation changed; reload exact locale state and retry",
        ),
        MediaError::ResourceRevisionConflict { .. } => HttpError::new(
            StatusCode::CONFLICT,
            "media_resource_revision_conflict",
            "Media asset changed; reload exact locale state and retry",
        ),
        MediaError::TranslationRevisionExhausted { .. } => {
            HttpError::internal("Media translation revision is exhausted")
        }
        MediaError::InvalidRenditionPurpose(purpose) => HttpError::bad_request(
            "invalid_rendition_purpose",
            format!("Invalid rendition purpose: {purpose}"),
        ),
        MediaError::InvalidOwnerModule(module) => HttpError::bad_request(
            "invalid_owner_module",
            format!("Invalid owner module: {module}"),
        ),
        MediaError::AssetReferenceNotAdmissible(id) => HttpError::new(
            StatusCode::CONFLICT,
            "media_asset_reference_not_admissible",
            format!("Media asset {id} cannot currently accept an owner reference"),
        ),
        MediaError::AssetReferenced(id) => HttpError::new(
            StatusCode::CONFLICT,
            "media_asset_referenced",
            format!("Media asset {id} is still retained by an owner reference"),
        ),
        MediaError::NilTenantId => {
            HttpError::bad_request("invalid_tenant_id", "Tenant ID cannot be nil")
        }
        MediaError::InvalidAssetReferenceId => HttpError::bad_request(
            "invalid_asset_reference_id",
            "Media asset reference identity is invalid",
        ),
        MediaError::AssetReferenceConflict(id) => HttpError::new(
            StatusCode::CONFLICT,
            "media_asset_reference_conflict",
            format!(
                "Media asset reference identity {id} is already bound to another asset or owner"
            ),
        ),
        MediaError::RenditionInProgress(id) => HttpError::new(
            StatusCode::CONFLICT,
            "media_rendition_in_progress",
            format!("Rendition is already being processed: {id}"),
        )
        .with_retryable(true),
        MediaError::UploadSessionExpired(id) => HttpError::new(
            StatusCode::CONFLICT,
            "media_upload_session_expired",
            format!("Upload session has expired: {id}"),
        ),
        MediaError::PresignedUploadUnavailable => HttpError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "media_presigned_upload_unavailable",
            "Presigned upload is unavailable for the configured storage backend",
        )
        .with_retryable(true),
        error @ MediaError::ImageProcessing(_) => {
            let error = crate::ports::media_error_to_port_error(error);
            let status = match error.kind {
                PortErrorKind::Timeout => StatusCode::GATEWAY_TIMEOUT,
                PortErrorKind::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::BAD_REQUEST,
            };
            HttpError::new(status, error.code, error.message).with_retryable(error.retryable)
        }
        error @ MediaError::Json(_) => {
            let error = crate::ports::media_error_to_port_error(error);
            HttpError::internal(error.message).with_retryable(error.retryable)
        }
        MediaError::MissingStorageRuntime => {
            HttpError::internal("media HTTP routes require StorageRuntime in HostRuntimeContext")
        }
    }
}

fn public_image_error(error: PortError) -> HttpError {
    (match error.kind {
        PortErrorKind::Validation | PortErrorKind::NotFound | PortErrorKind::Forbidden => {
            HttpError::not_found("media_public_image_not_found", "Media image not found")
        }
        PortErrorKind::Conflict
        | PortErrorKind::Unavailable
        | PortErrorKind::Timeout
        | PortErrorKind::InvariantViolation => {
            HttpError::internal("Media image is temporarily unavailable".to_string())
        }
    })
    .with_retryable(error.retryable)
}

fn require_media_permission(
    tenant: &TenantContext,
    auth: &AuthContext,
    action: Action,
) -> HttpResult<()> {
    if tenant.id.is_nil() || auth.tenant_id.is_nil() || auth.tenant_id != tenant.id {
        return Err(HttpError::forbidden(
            "media_access_denied",
            "Authenticated principal is not bound to the current tenant",
        ));
    }

    let permission = Permission::new(Resource::Media, action);
    if !has_effective_permission(&auth.permissions, &permission) {
        return Err(HttpError::forbidden(
            "media_access_denied",
            format!("Permission required: {permission}"),
        ));
    }

    Ok(())
}

#[derive(Deserialize)]
pub struct ListParams {
    #[serde(default = "default_limit")]
    pub limit: u64,
    #[serde(default)]
    pub offset: u64,
    #[serde(default, alias = "publicImagesOnly")]
    pub public_images_only: bool,
    #[serde(alias = "filenameSearch")]
    pub filename_search: Option<String>,
}

fn default_limit() -> u64 {
    20
}

#[derive(Serialize)]
pub struct MediaListResponse {
    pub items: Vec<MediaItem>,
    pub total: u64,
}

#[derive(Debug, Deserialize, Default)]
pub struct UploadQuery {
    pub module: Option<String>,
}

/// Upload exactly one media file using multipart/form-data with a `file` field.
pub async fn upload(
    State(runtime): State<MediaHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Query(query): Query<UploadQuery>,
    mut multipart: Multipart,
) -> HttpResult<(StatusCode, Json<MediaItem>)> {
    require_media_permission(&tenant, &auth, Action::Create)?;
    let _permit = try_body_slot(&HTTP_UPLOAD_SLOTS)?;
    let deadline = Instant::now() + MULTIPART_READ_TIMEOUT;
    let service = MediaService::new(runtime.db_clone(), runtime.storage());

    let (file_name, content_type, data) = read_single_file(&mut multipart, deadline).await?;
    let item = service
        .upload(UploadInput {
            tenant_id: tenant.id,
            owner_module: query.module,
            uploaded_by: auth.human_user_id(),
            original_name: file_name,
            content_type,
            data,
        })
        .await
        .map_err(media_error)?;

    Ok((StatusCode::CREATED, Json(item)))
}

/// Accept one small profile image from a human who already has Media create.
async fn upload_profile_image(
    State(runtime): State<MediaHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    mut multipart: Multipart,
) -> HttpResult<impl axum::response::IntoResponse> {
    require_media_permission(&tenant, &auth, Action::Create)?;
    let owner = auth.human_user_id().ok_or_else(|| {
        HttpError::forbidden(
            "media_access_denied",
            "A profile image requires a human uploader",
        )
    })?;
    for module in ["media", "profiles"] {
        let enabled = rustok_api::is_tenant_module_enabled(&runtime.db, tenant.id, module)
            .await
            .map_err(|_| {
                HttpError::service_unavailable(
                    "media_unavailable",
                    "Module availability could not be verified",
                )
            })?;
        if !enabled {
            return Err(HttpError::forbidden(
                "media_access_denied",
                "Profile image upload is unavailable",
            ));
        }
    }

    let _permit = try_body_slot(&HTTP_UPLOAD_SLOTS)?;
    let deadline = Instant::now() + MULTIPART_READ_TIMEOUT;
    let (file_name, mime, data) = read_single_file(&mut multipart, deadline).await?;
    let item = MediaService::new(runtime.db_clone(), runtime.storage())
        .upload_profile_image(tenant.id, owner, file_name, mime, data)
        .await
        .map_err(media_error)?;
    Ok((
        StatusCode::CREATED,
        [(CACHE_CONTROL, "no-store")],
        Json(item),
    ))
}

/// List media assets for the current tenant.
pub async fn list(
    State(runtime): State<MediaHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Query(params): Query<ListParams>,
) -> HttpResult<Json<MediaListResponse>> {
    require_media_permission(&tenant, &auth, Action::List)?;
    let service = MediaService::new(runtime.db_clone(), runtime.storage());
    let limit = params.limit.clamp(1, 100);
    let (items, total) = service
        .list_with_filters(
            tenant.id,
            limit,
            params.offset,
            params.public_images_only,
            params.filename_search.as_deref(),
        )
        .await
        .map_err(media_error)?;

    Ok(Json(MediaListResponse { items, total }))
}

/// Get a single media asset by ID.
pub async fn get_media(
    State(runtime): State<MediaHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<MediaItem>> {
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "media_bad_request",
            "media ID cannot be nil",
        ));
    }
    require_media_permission(&tenant, &auth, Action::Read)?;
    let service = MediaService::new(runtime.db_clone(), runtime.storage());
    let item = service.get(tenant.id, id).await.map_err(media_error)?;
    Ok(Json(item))
}

/// Serve an immutable public image through a Media-owned capability URL.
pub async fn public_image(
    State(runtime): State<MediaHttpRuntime>,
    tenant: TenantContext,
    headers: HeaderMap,
    Path((id, checksum_sha256)): Path<(Uuid, String)>,
) -> HttpResult<Response<Body>> {
    if id.is_nil() || tenant.id.is_nil() {
        return Err(HttpError::not_found(
            "media_public_image_not_found",
            "Media image not found",
        ));
    }
    let permit = try_body_slot(&HTTP_IMAGE_SLOTS)?;
    let service = MediaPublicImageService::new(runtime.db_clone(), runtime.storage());
    let image = tokio::time::timeout(
        PUBLIC_IMAGE_READ_TIMEOUT,
        service.read_public_image(tenant.id, id, &checksum_sha256),
    )
    .await
    .map_err(|_| {
        HttpError::service_unavailable(
            "media_public_image_read_timeout",
            "Media image is temporarily unavailable",
        )
        .with_retryable(true)
    })?
    .map_err(public_image_error)?;
    let etag = image.etag();

    if matches_if_none_match(&headers, &etag) {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(ETAG, etag)
            .header(CACHE_CONTROL, PUBLIC_IMAGE_CACHE_CONTROL)
            .header(VARY, PUBLIC_IMAGE_VARY)
            .body(Body::empty())
            .map_err(|_| HttpError::internal("Failed to build media image response".to_string()));
    }

    let content_length = image.bytes.len().to_string();
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, image.mime_type)
        .header(CONTENT_LENGTH, content_length)
        .header(ETAG, etag)
        .header(CACHE_CONTROL, PUBLIC_IMAGE_CACHE_CONTROL)
        .header(VARY, PUBLIC_IMAGE_VARY)
        .header("x-content-type-options", "nosniff")
        .body(Body::from(admitted_image_bytes(image.bytes, permit)))
        .map_err(|_| HttpError::internal("Failed to build media image response".to_string()))
}

/// Delete a media asset.
pub async fn delete_media(
    State(runtime): State<MediaHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<StatusCode> {
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "media_bad_request",
            "media ID cannot be nil",
        ));
    }
    require_media_permission(&tenant, &auth, Action::Delete)?;
    let service = MediaService::new(runtime.db_clone(), runtime.storage());
    service.delete(tenant.id, id).await.map_err(media_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Upsert localized media metadata for a locale.
pub async fn upsert_translation(
    State(runtime): State<MediaHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path((id, locale)): Path<(Uuid, String)>,
    Json(body): Json<UpsertTranslationInput>,
) -> HttpResult<Json<MediaTranslationItem>> {
    if id.is_nil() {
        return Err(HttpError::bad_request(
            "media_bad_request",
            "media ID cannot be nil",
        ));
    }
    require_media_permission(&tenant, &auth, Action::Update)?;
    let service = MediaService::new(runtime.db_clone(), runtime.storage());
    let translation = service
        .upsert_translation(tenant.id, id, UpsertTranslationInput { locale, ..body })
        .await
        .map_err(media_error)?;

    Ok(Json(translation))
}

pub fn axum_router(runtime: &HostRuntimeContext) -> Result<axum::Router, MediaError> {
    use axum::routing::{get, post, put};

    let state = MediaHttpRuntime::from_host(runtime)?;
    let body_limit = DEFAULT_MAX_SIZE.saturating_add(MULTIPART_OVERHEAD_BYTES) as usize;
    Ok(axum::Router::new()
        .route("/api/media", get(list).post(upload))
        .route("/api/media/", get(list).post(upload))
        .route(
            "/api/media/profile-images",
            post(upload_profile_image).layer(DefaultBodyLimit::max(PROFILE_IMAGE_BODY_LIMIT)),
        )
        .route(
            "/api/media/public/images/{id}/{checksum_sha256}",
            get(public_image),
        )
        .route("/api/media/{id}", get(get_media).delete(delete_media))
        .route(
            "/api/media/{id}/translations/{locale}",
            put(upsert_translation),
        )
        .layer(DefaultBodyLimit::max(body_limit))
        .with_state(state))
}

#[cfg(test)]
mod tests {
    use super::{PUBLIC_IMAGE_VARY, media_error, require_media_permission};
    use rustok_api::{Action, AuthContext, Permission, Resource, TenantContext};
    use uuid::Uuid;

    #[test]
    fn rest_list_filters_default_and_accept_both_transport_spellings() {
        let defaults: super::ListParams = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(defaults.limit, 20);
        assert_eq!(defaults.offset, 0);
        assert!(!defaults.public_images_only);
        assert!(defaults.filename_search.is_none());
        for input in [
            serde_json::json!({"public_images_only": true, "filename_search": "a%b"}),
            serde_json::json!({"publicImagesOnly": true, "filenameSearch": "a%b"}),
        ] {
            let params: super::ListParams = serde_json::from_value(input).unwrap();
            assert!(params.public_images_only);
            assert_eq!(params.filename_search.as_deref(), Some("a%b"));
        }
    }

    #[test]
    fn http_media_database_error_does_not_expose_diagnostics() {
        let response = media_error(crate::MediaError::Db(sea_orm::DbErr::Custom(
            "private diagnostic".to_string(),
        )));
        let body = response.body();
        assert_eq!(body.code, "internal_error");
        assert_eq!(
            body.message,
            "the requested capability is temporarily unavailable"
        );
    }

    fn tenant(id: Uuid) -> TenantContext {
        TenantContext {
            id,
            name: "Tenant".to_string(),
            slug: "tenant".to_string(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".to_string(),
            is_active: true,
        }
    }

    fn auth(tenant_id: Uuid, permissions: Vec<Permission>) -> AuthContext {
        AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions,
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        }
    }

    #[test]
    fn media_rest_requires_effective_permission_and_matching_tenant() {
        let tenant_id = Uuid::new_v4();
        let manage = Permission::new(Resource::Media, Action::Manage);
        assert!(
            require_media_permission(
                &tenant(tenant_id),
                &auth(tenant_id, vec![manage]),
                Action::Delete,
            )
            .is_ok()
        );
        assert!(
            require_media_permission(
                &tenant(tenant_id),
                &auth(tenant_id, Vec::new()),
                Action::Read,
            )
            .is_err()
        );
        assert!(
            require_media_permission(
                &tenant(tenant_id),
                &auth(Uuid::new_v4(), vec![manage]),
                Action::Read,
            )
            .is_err()
        );
    }

    #[test]
    fn response_bytes_hold_slot_until_last_transport_clone_is_dropped() {
        static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let permit = super::try_body_slot(&SLOTS).unwrap();
        assert!(super::try_body_slot(&SLOTS).is_err());
        let bytes = super::admitted_image_bytes(bytes::Bytes::from_static(b"image"), permit);
        let transport = bytes.clone();
        drop(bytes);
        assert_eq!(transport.as_ref(), b"image");
        assert!(super::try_body_slot(&SLOTS).is_err());
        drop(transport);
        assert!(super::try_body_slot(&SLOTS).is_ok());
    }

    #[tokio::test]
    async fn multipart_deadline_rejects_a_stalled_body() {
        let result = super::read_multipart_before(
            tokio::time::Instant::now() + std::time::Duration::from_millis(20),
            std::future::pending::<()>(),
        )
        .await;
        assert!(result.is_err());
    }

    #[test]
    fn conditional_get_matches_weak_and_repeated_entity_tags() {
        use axum::http::{HeaderMap, HeaderValue, header::IF_NONE_MATCH};

        let etag = "\"sha256-current\"";
        let mut headers = HeaderMap::new();
        assert!(!super::matches_if_none_match(&headers, etag));
        headers.append(
            IF_NONE_MATCH,
            HeaderValue::from_static("\"other,tag\", W/\"old\""),
        );
        assert!(!super::matches_if_none_match(&headers, etag));
        headers.append(
            IF_NONE_MATCH,
            HeaderValue::from_static("W/\"sha256-current\""),
        );
        assert!(super::matches_if_none_match(&headers, etag));
        headers.insert(
            IF_NONE_MATCH,
            HeaderValue::from_static("\"sha256-current\""),
        );
        assert!(super::matches_if_none_match(&headers, etag));
        headers.insert(IF_NONE_MATCH, HeaderValue::from_static("*"));
        assert!(super::matches_if_none_match(&headers, etag));
        headers.insert(
            IF_NONE_MATCH,
            HeaderValue::from_static("\"W/sha256-current\""),
        );
        assert!(!super::matches_if_none_match(&headers, etag));
    }

    #[tokio::test]
    async fn single_file_upload_rejects_extra_or_incomplete_parts() {
        use axum::{
            body::Body,
            extract::{FromRequest, Multipart},
            http::Request,
        };

        let file = "--media-test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\nimage\r\n";
        let other =
            "--media-test\r\nContent-Disposition: form-data; name=\"other\"\r\n\r\nvalue\r\n";
        let closing = "--media-test--\r\n";
        for (body, valid) in [
            (format!("{file}{closing}"), true),
            (format!("{file}{file}{closing}"), false),
            (format!("{file}{other}{closing}"), false),
            (format!("{other}{file}{closing}"), false),
            (file.to_string(), false),
            (closing.to_string(), false),
        ] {
            let request = Request::builder()
                .header("content-type", "multipart/form-data; boundary=media-test")
                .body(Body::from(body))
                .unwrap();
            let mut multipart = Multipart::from_request(request, &()).await.unwrap();
            let result = super::read_single_file(
                &mut multipart,
                tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            )
            .await;
            assert_eq!(result.is_ok(), valid);
            if valid {
                let (name, mime, bytes) = result.unwrap();
                assert_eq!(name, "a.png");
                assert_eq!(mime, "image/png");
                assert_eq!(bytes.as_ref(), b"image");
            }
        }
    }

    #[tokio::test]
    async fn multipart_body_limit_preserves_payload_too_large_status() {
        use axum::{
            body::Body,
            extract::{FromRequest, Multipart},
            http::Request,
            response::IntoResponse,
        };

        // Multipart's default 2 MiB limit applies even without a route layer.
        let mut body = b"--media-test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\n".to_vec();
        body.extend(std::iter::repeat_n(b'x', 2 * 1024 * 1024));
        body.extend_from_slice(b"\r\n--media-test--\r\n");
        let request = Request::builder()
            .header("content-type", "multipart/form-data; boundary=media-test")
            .body(Body::from(body))
            .unwrap();
        let mut multipart = Multipart::from_request(request, &()).await.unwrap();
        let error = super::read_single_file(
            &mut multipart,
            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .await
        .expect_err("oversized multipart body must fail");
        assert_eq!(error.body().code, "media_file_too_large");
        assert_eq!(
            error.into_response().status(),
            axum::http::StatusCode::PAYLOAD_TOO_LARGE
        );
    }

    #[test]
    fn public_image_vary_contains_tenant_id_and_slug() {
        assert!(PUBLIC_IMAGE_VARY.contains("X-Tenant-ID"));
        assert!(PUBLIC_IMAGE_VARY.contains("X-Tenant-Slug"));
    }

    #[test]
    fn media_rest_rejects_nil_tenant() {
        let manage = Permission::new(Resource::Media, Action::Manage);
        assert!(
            require_media_permission(
                &tenant(Uuid::nil()),
                &auth(Uuid::nil(), vec![manage]),
                Action::Read,
            )
            .is_err()
        );
        assert!(
            require_media_permission(
                &tenant(Uuid::new_v4()),
                &auth(Uuid::nil(), vec![manage]),
                Action::Read,
            )
            .is_err()
        );
    }
}
