use std::{collections::BTreeMap, sync::Arc};

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{
        Response as HttpResponse, StatusCode,
        header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE},
    },
    response::{IntoResponse, Response},
};
use rustok_api::{
    AuthContext, HostRuntimeContext, Permission, RequestContext, TenantContext, graphql::ErrorCode,
    has_any_effective_permission,
};
use rustok_core::ModuleRuntimeExtensions;
use rustok_core::events::TransactionalEventBus;
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    SeoApplicationServices, SeoBulkJobRecord, SeoBulkJobStatus, SeoCrossLinkSuggestionRecord,
    SeoDiagnosticCountRecord, SeoDiagnosticSeverity, SeoDiagnosticsSummaryRecord, SeoError,
    SeoIndexDeliveryStatusRecord, SeoIndexRepairReplayInput, SeoIndexRepairReplayResultRecord,
    SeoPageContext, SeoSitemapJobRecord, SeoSitemapStatusRecord, SeoTargetCapabilityKind,
    SeoTargetRegistryEntry, SeoTargetSlug,
};

#[derive(Debug, Deserialize)]
pub struct SeoPageContextQuery {
    pub route: String,
}

#[derive(Debug, Deserialize)]
pub struct SeoTargetsQuery {
    pub capability: Option<SeoTargetCapabilityKind>,
}

#[derive(Debug, Deserialize)]
pub struct SeoCrossLinkSuggestionsQuery {
    pub locale: Option<String>,
    pub per_target_limit: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct SeoDiagnosticsQuery {
    pub locale: Option<String>,
    pub severity: Option<SeoDiagnosticSeverity>,
    pub code: Option<String>,
    pub target_kind: Option<SeoTargetSlug>,
    pub limit: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct SeoSitemapJobsQuery {
    pub limit: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct SeoBulkJobsQuery {
    pub limit: Option<i32>,
    pub status: Option<SeoBulkJobStatus>,
}

#[derive(Debug, Deserialize)]
pub struct SeoIndexTrackingQuery {
    pub target_type: Option<String>,
}

pub type SeoHttpResult<T> = std::result::Result<T, SeoHttpError>;

#[derive(Clone)]
pub struct SeoHttpRuntime {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    extensions: Arc<ModuleRuntimeExtensions>,
}

impl SeoHttpRuntime {
    fn service(&self) -> SeoHttpResult<SeoApplicationServices> {
        SeoApplicationServices::from_runtime_extensions(
            self.db.clone(),
            self.event_bus.clone(),
            self.extensions.as_ref(),
        )
        .map_err(map_seo_http_error)
    }
}

impl SeoHttpRuntime {
    fn from_host(runtime: &HostRuntimeContext) -> Result<Self, SeoError> {
        let event_bus = runtime
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                SeoError::configuration(
                    "SEO HTTP routes require TransactionalEventBus in HostRuntimeContext",
                )
            })?;
        let extensions = runtime
            .shared_get::<Arc<ModuleRuntimeExtensions>>()
            .ok_or_else(|| {
                SeoError::configuration(
                    "SEO HTTP routes require ModuleRuntimeExtensions in HostRuntimeContext",
                )
            })?;
        Ok(Self {
            db: runtime.db_clone(),
            event_bus,
            extensions,
        })
    }
}

#[derive(Debug)]
pub struct SeoHttpError {
    status: StatusCode,
    code: ErrorCode,
    message: String,
}

#[derive(Debug, Serialize)]
struct SeoRestErrorExtensions<'a> {
    code: &'a str,
}

#[derive(Debug, Serialize)]
struct SeoRestErrorItem<'a> {
    message: &'a str,
    extensions: SeoRestErrorExtensions<'a>,
}

#[derive(Debug, Serialize)]
struct SeoRestErrorEnvelope<'a> {
    errors: Vec<SeoRestErrorItem<'a>>,
}

impl SeoHttpError {
    fn new(status: StatusCode, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    fn bad_user_input(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, ErrorCode::BadUserInput, message)
    }

    fn internal_error(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::InternalError,
            message,
        )
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, ErrorCode::NotFound, message)
    }

    fn permission_denied(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, ErrorCode::PermissionDenied, message)
    }

    fn envelope(&self) -> SeoRestErrorEnvelope<'_> {
        SeoRestErrorEnvelope {
            errors: vec![SeoRestErrorItem {
                message: self.message.as_str(),
                extensions: SeoRestErrorExtensions {
                    code: self.code.as_str(),
                },
            }],
        }
    }
}

impl IntoResponse for SeoHttpError {
    fn into_response(self) -> Response {
        (self.status, Json(self.envelope())).into_response()
    }
}

pub async fn page_context_json(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    request: RequestContext,
    admission: Option<axum::Extension<rustok_api::SiteLocaleAdmission>>,
    Query(query): Query<SeoPageContextQuery>,
) -> SeoHttpResult<Json<SeoPageContext>> {
    let service = runtime.service()?;
    let context = service
        .routing()
        .resolve_page_context_for_request(
            &tenant,
            request.locale.as_str(),
            query.route.as_str(),
            Some(&request),
            admission.as_ref().map(|value| &value.0),
        )
        .await
        .map_err(map_seo_http_error)?
        .ok_or_else(|| SeoHttpError::not_found("SEO page context not found"))?;
    Ok(Json(context))
}

pub async fn robots_txt(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
) -> SeoHttpResult<Response> {
    let service = runtime.service()?;
    ensure_public_seo_enabled(&service, tenant.id).await?;
    let body = service
        .sitemaps()
        .render_robots(&tenant)
        .await
        .map_err(map_seo_http_error)?;
    Ok(([(CONTENT_TYPE, "text/plain; charset=utf-8")], body).into_response())
}

pub async fn sitemap_index(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
) -> SeoHttpResult<Response> {
    let service = runtime.service()?;
    ensure_public_seo_enabled(&service, tenant.id).await?;
    let settings = service
        .settings()
        .load_settings(tenant.id)
        .await
        .map_err(map_seo_http_error)?;
    if !settings.sitemap_enabled || !settings.submodule_sitemaps_enabled {
        return Err(SeoHttpError::not_found("SEO sitemap index is disabled"));
    }

    // Public sitemap delivery is read-only. Generation is an operator action and must be queued
    // through the explicitly authorized GraphQL or native admin entry point.
    let file = service
        .sitemaps()
        .public_sitemap_index(&tenant)
        .await
        .map_err(map_seo_http_error)?
        .ok_or_else(|| SeoHttpError::not_found("SEO sitemap index not found"))?;

    Ok((
        [
            (CONTENT_TYPE, "application/xml; charset=utf-8"),
            (CACHE_CONTROL, "no-store"),
        ],
        file,
    )
        .into_response())
}

pub async fn sitemap_file(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    Path(name): Path<String>,
) -> SeoHttpResult<Response> {
    let service = runtime.service()?;
    ensure_public_seo_enabled(&service, tenant.id).await?;
    let file = service
        .sitemaps()
        .public_sitemap_file(&tenant, name.as_str())
        .await
        .map_err(map_seo_http_error)?
        .ok_or_else(|| SeoHttpError::not_found("SEO sitemap file not found"))?;

    Ok((
        [
            (CONTENT_TYPE, "application/xml; charset=utf-8"),
            (CACHE_CONTROL, "no-store"),
        ],
        file,
    )
        .into_response())
}

pub async fn diagnostics_json(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Query(query): Query<SeoDiagnosticsQuery>,
) -> SeoHttpResult<Json<SeoDiagnosticsSummaryRecord>> {
    let service = runtime.service()?;
    ensure_seo_module_enabled(&service, tenant.id).await?;
    ensure_seo_permission(
        &auth,
        &[Permission::SEO_READ, Permission::SEO_MANAGE],
        "seo:read or seo:manage required",
    )?;

    let summary = service
        .operations()
        .diagnostics_summary(&tenant, query.locale.as_deref())
        .await
        .map_err(map_seo_http_error)?;

    Ok(Json(apply_diagnostics_filters(summary, &query)))
}

pub async fn sitemap_status_json(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
) -> SeoHttpResult<Json<SeoSitemapStatusRecord>> {
    let service = runtime.service()?;
    ensure_seo_module_enabled(&service, tenant.id).await?;
    ensure_seo_permission(
        &auth,
        &[Permission::SEO_READ, Permission::SEO_GENERATE],
        "seo:read or seo:generate required",
    )?;

    let status = service
        .sitemaps()
        .sitemap_status(&tenant)
        .await
        .map_err(map_seo_http_error)?;
    Ok(Json(status))
}

pub async fn sitemap_jobs_json(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Query(query): Query<SeoSitemapJobsQuery>,
) -> SeoHttpResult<Json<Vec<SeoSitemapJobRecord>>> {
    let service = runtime.service()?;
    ensure_seo_module_enabled(&service, tenant.id).await?;
    ensure_seo_permission(
        &auth,
        &[Permission::SEO_READ, Permission::SEO_GENERATE],
        "seo:read or seo:generate required",
    )?;

    let jobs = service
        .sitemaps()
        .list_sitemap_jobs(tenant.id, query.limit.unwrap_or(20).clamp(1, 100) as usize)
        .await
        .map_err(map_seo_http_error)?;
    Ok(Json(jobs))
}

pub async fn sitemap_job_json(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(job_id): Path<Uuid>,
) -> SeoHttpResult<Json<SeoSitemapJobRecord>> {
    let service = runtime.service()?;
    ensure_seo_module_enabled(&service, tenant.id).await?;
    ensure_seo_permission(
        &auth,
        &[Permission::SEO_READ, Permission::SEO_GENERATE],
        "seo:read or seo:generate required",
    )?;

    let job = service
        .sitemaps()
        .sitemap_job(tenant.id, job_id)
        .await
        .map_err(map_seo_http_error)?
        .ok_or_else(|| SeoHttpError::not_found("SEO sitemap job not found"))?;
    Ok(Json(job))
}

pub async fn bulk_jobs_json(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Query(query): Query<SeoBulkJobsQuery>,
) -> SeoHttpResult<Json<Vec<SeoBulkJobRecord>>> {
    let service = runtime.service()?;
    ensure_seo_module_enabled(&service, tenant.id).await?;
    ensure_seo_permission(&auth, &[Permission::SEO_MANAGE], "seo:manage required")?;

    let jobs = service
        .bulk()
        .list_bulk_jobs(
            tenant.id,
            query.limit.unwrap_or(20).clamp(1, 100) as usize,
            query.status,
        )
        .await
        .map_err(map_seo_http_error)?;

    Ok(Json(jobs))
}

pub async fn bulk_job_json(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(job_id): Path<Uuid>,
) -> SeoHttpResult<Json<SeoBulkJobRecord>> {
    let service = runtime.service()?;
    ensure_seo_module_enabled(&service, tenant.id).await?;
    ensure_seo_permission(&auth, &[Permission::SEO_MANAGE], "seo:manage required")?;

    let job = service
        .bulk()
        .bulk_job(tenant.id, job_id)
        .await
        .map_err(map_seo_http_error)?
        .ok_or_else(|| SeoHttpError::not_found("SEO bulk job not found"))?;

    Ok(Json(job))
}

pub async fn index_tracking_json(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Query(query): Query<SeoIndexTrackingQuery>,
) -> SeoHttpResult<Json<SeoIndexDeliveryStatusRecord>> {
    let service = runtime.service()?;
    ensure_seo_module_enabled(&service, tenant.id).await?;
    ensure_seo_permission(&auth, &[Permission::SEO_MANAGE], "seo:manage required")?;

    let summary = service
        .operations()
        .index_delivery_status(tenant.id, query.target_type.as_deref())
        .await
        .map_err(map_seo_http_error)?;

    Ok(Json(summary))
}

pub async fn index_repair_replay_json(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Json(input): Json<SeoIndexRepairReplayInput>,
) -> SeoHttpResult<Json<SeoIndexRepairReplayResultRecord>> {
    let service = runtime.service()?;
    ensure_seo_module_enabled(&service, tenant.id).await?;
    ensure_seo_permission(&auth, &[Permission::SEO_MANAGE], "seo:manage required")?;

    let limit = input.limit.clamp(1, 500) as usize;
    let result = service
        .operations()
        .run_index_repair_replay(
            tenant.id,
            input.target_type.as_deref(),
            limit,
            input.replay_historical,
        )
        .await
        .map_err(map_seo_http_error)?;

    Ok(Json(result))
}

pub async fn bulk_artifact_download(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path((job_id, artifact_id)): Path<(Uuid, Uuid)>,
) -> SeoHttpResult<HttpResponse<axum::body::Body>> {
    ensure_seo_permission(&auth, &[Permission::SEO_MANAGE], "seo:manage required")?;

    let service = runtime.service()?;
    ensure_seo_module_enabled(&service, tenant.id).await?;
    let artifact = service
        .bulk()
        .bulk_artifact(tenant.id, job_id, artifact_id)
        .await
        .map_err(map_seo_http_error)?
        .ok_or_else(|| SeoHttpError::not_found("SEO bulk artifact not found"))?;

    HttpResponse::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, artifact.mime_type)
        .header(
            CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", artifact.file_name),
        )
        .body(axum::body::Body::from(artifact.content))
        .map_err(|err| {
            SeoHttpError::internal_error(format!(
                "failed to build SEO bulk artifact response: {err}"
            ))
        })
}

pub async fn targets_json(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Query(query): Query<SeoTargetsQuery>,
) -> SeoHttpResult<Json<Vec<SeoTargetRegistryEntry>>> {
    let service = runtime.service()?;
    ensure_seo_module_enabled(&service, tenant.id).await?;
    ensure_seo_permission(&auth, &[Permission::SEO_MANAGE], "seo:manage required")?;
    Ok(Json(
        service.routing().target_registry_entries(query.capability),
    ))
}

pub async fn cross_link_suggestions_json(
    State(runtime): State<SeoHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Query(query): Query<SeoCrossLinkSuggestionsQuery>,
) -> SeoHttpResult<Json<Vec<SeoCrossLinkSuggestionRecord>>> {
    let service = runtime.service()?;
    ensure_seo_module_enabled(&service, tenant.id).await?;
    ensure_seo_permission(
        &auth,
        &[Permission::SEO_READ, Permission::SEO_MANAGE],
        "seo:read or seo:manage required",
    )?;

    let suggestions = service
        .routing()
        .cross_link_suggestions(
            &tenant,
            query.locale.as_deref(),
            query.per_target_limit.map(|value| value.max(1) as usize),
        )
        .await
        .map_err(map_seo_http_error)?;

    Ok(Json(suggestions))
}

pub fn axum_router(runtime: &HostRuntimeContext) -> Result<axum::Router, SeoError> {
    use axum::routing::get;

    let state = SeoHttpRuntime::from_host(runtime)?;
    Ok(axum::Router::new()
        .route("/robots.txt", get(robots_txt))
        .route("/sitemap.xml", get(sitemap_index))
        .route("/sitemaps/{name}", get(sitemap_file))
        .nest("/api/seo", api_routes())
        .with_state(state))
}

fn api_routes() -> axum::Router<SeoHttpRuntime> {
    use axum::routing::{get, post};

    axum::Router::new()
        .route("/page-context", get(page_context_json))
        .route("/diagnostics", get(diagnostics_json))
        .route("/targets", get(targets_json))
        .route("/cross-link-suggestions", get(cross_link_suggestions_json))
        .route("/sitemaps/status", get(sitemap_status_json))
        .route("/sitemaps/jobs", get(sitemap_jobs_json))
        .route("/sitemaps/jobs/{job_id}", get(sitemap_job_json))
        .route("/bulk/jobs", get(bulk_jobs_json))
        .route("/bulk/jobs/{job_id}", get(bulk_job_json))
        .route("/index/tracking", get(index_tracking_json))
        .route("/index/repair-replay", post(index_repair_replay_json))
        .route(
            "/bulk/jobs/{job_id}/artifacts/{artifact_id}",
            get(bulk_artifact_download),
        )
}

async fn ensure_public_seo_enabled(
    service: &SeoApplicationServices,
    tenant_id: Uuid,
) -> SeoHttpResult<()> {
    if !service
        .settings()
        .is_enabled(tenant_id)
        .await
        .map_err(map_seo_http_error)?
    {
        return Err(SeoHttpError::not_found("SEO module is disabled"));
    }
    Ok(())
}

fn ensure_seo_permission(
    auth: &AuthContext,
    permissions: &[Permission],
    message: &str,
) -> SeoHttpResult<()> {
    if !has_any_effective_permission(&auth.permissions, permissions) {
        return Err(SeoHttpError::permission_denied(message));
    }
    Ok(())
}

async fn ensure_seo_module_enabled(
    service: &SeoApplicationServices,
    tenant_id: Uuid,
) -> SeoHttpResult<()> {
    if service
        .settings()
        .is_enabled(tenant_id)
        .await
        .map_err(map_seo_http_error)?
    {
        Ok(())
    } else {
        Err(SeoHttpError::not_found(
            "SEO module is not enabled for this tenant",
        ))
    }
}

fn map_seo_http_error(error: SeoError) -> SeoHttpError {
    match error {
        SeoError::Validation(message) => SeoHttpError::bad_user_input(message),
        SeoError::Configuration(message) => {
            tracing::warn!(message = %message, "SEO runtime wiring is incomplete");
            SeoHttpError::internal_error(message)
        }
        SeoError::NotFound => SeoHttpError::not_found("SEO record not found"),
        SeoError::PermissionDenied => SeoHttpError::permission_denied("Permission denied"),
        SeoError::Database(error) => {
            tracing::warn!(error = %error, "SEO HTTP handler failed");
            SeoHttpError::internal_error(error.to_string())
        }
    }
}

fn apply_diagnostics_filters(
    summary: SeoDiagnosticsSummaryRecord,
    query: &SeoDiagnosticsQuery,
) -> SeoDiagnosticsSummaryRecord {
    let code_filter = query
        .code
        .as_ref()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());

    let mut issues = summary
        .issues
        .into_iter()
        .filter(|issue| {
            if let Some(severity) = query.severity
                && issue.severity != severity
            {
                return false;
            }
            if let Some(code) = code_filter.as_deref()
                && issue.code.to_ascii_lowercase() != code
            {
                return false;
            }
            if let Some(target_kind) = query.target_kind.as_ref()
                && issue.target_kind != *target_kind
            {
                return false;
            }
            true
        })
        .collect::<Vec<_>>();

    if let Some(limit) = query.limit {
        issues.truncate(limit.clamp(1, 500) as usize);
    }

    let issue_count = issues.len() as i32;
    let error_count = issues
        .iter()
        .filter(|issue| issue.severity == SeoDiagnosticSeverity::Error)
        .count() as i32;
    let warning_count = issues
        .iter()
        .filter(|issue| issue.severity == SeoDiagnosticSeverity::Warning)
        .count() as i32;

    SeoDiagnosticsSummaryRecord {
        locale: summary.locale,
        total_targets: summary.total_targets,
        readiness_score: summary.readiness_score,
        issue_count,
        error_count,
        warning_count,
        generated_count: summary.generated_count,
        explicit_count: summary.explicit_count,
        fallback_count: summary.fallback_count,
        issue_counts_by_code: count_issue_keys(issues.iter().map(|issue| issue.code.as_str())),
        issue_counts_by_target_kind: count_issue_keys(
            issues.iter().map(|issue| issue.target_kind.as_str()),
        ),
        issues,
    }
}

fn count_issue_keys<'a>(keys: impl Iterator<Item = &'a str>) -> Vec<SeoDiagnosticCountRecord> {
    let mut counts = BTreeMap::<String, i32>::new();
    for key in keys {
        *counts.entry(key.to_string()).or_insert(0) += 1;
    }

    let mut result = counts
        .into_iter()
        .map(|(key, count)| SeoDiagnosticCountRecord { key, count })
        .collect::<Vec<_>>();
    result.sort_by(|left, right| {
        right
            .count
            .cmp(&left.count)
            .then_with(|| left.key.cmp(&right.key))
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SeoDiagnosticIssueRecord, SeoTargetSlug};
    use axum::body::to_bytes;
    use serde_json::json;

    #[test]
    fn apply_diagnostics_filters_recomputes_issue_aggregates() {
        let summary = SeoDiagnosticsSummaryRecord {
            locale: "en-US".to_string(),
            total_targets: 10,
            readiness_score: 85,
            issue_count: 2,
            error_count: 1,
            warning_count: 1,
            generated_count: 4,
            explicit_count: 3,
            fallback_count: 3,
            issue_counts_by_code: vec![],
            issue_counts_by_target_kind: vec![],
            issues: vec![
                SeoDiagnosticIssueRecord {
                    code: "missing_title".to_string(),
                    severity: SeoDiagnosticSeverity::Error,
                    target_kind: SeoTargetSlug::new("page").expect("slug"),
                    target_id: Uuid::from_u128(1),
                    target_label: "Page A".to_string(),
                    route: "/a".to_string(),
                    locale: "en-US".to_string(),
                    message: "title missing".to_string(),
                    canonical_url: Some("/a".to_string()),
                    source: "fallback".to_string(),
                },
                SeoDiagnosticIssueRecord {
                    code: "missing_description".to_string(),
                    severity: SeoDiagnosticSeverity::Warning,
                    target_kind: SeoTargetSlug::new("product").expect("slug"),
                    target_id: Uuid::from_u128(2),
                    target_label: "Product B".to_string(),
                    route: "/b".to_string(),
                    locale: "en-US".to_string(),
                    message: "description missing".to_string(),
                    canonical_url: Some("/b".to_string()),
                    source: "generated".to_string(),
                },
            ],
        };

        let filtered = apply_diagnostics_filters(
            summary,
            &SeoDiagnosticsQuery {
                locale: None,
                severity: Some(SeoDiagnosticSeverity::Error),
                code: None,
                target_kind: None,
                limit: None,
            },
        );

        assert_eq!(filtered.issue_count, 1);
        assert_eq!(filtered.error_count, 1);
        assert_eq!(filtered.warning_count, 0);
        assert_eq!(filtered.issue_counts_by_code.len(), 1);
        assert_eq!(filtered.issue_counts_by_code[0].key, "missing_title");
        assert_eq!(filtered.issue_counts_by_target_kind.len(), 1);
        assert_eq!(filtered.issue_counts_by_target_kind[0].key, "page");
    }

    #[tokio::test]
    async fn seo_http_error_response_uses_graphql_compatible_envelope() {
        let response = SeoHttpError::permission_denied("seo:manage required").into_response();

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("error response body should serialize");
        let payload: serde_json::Value =
            serde_json::from_slice(body.as_ref()).expect("error response should be valid json");

        assert_eq!(
            payload,
            json!({
                "errors": [{
                    "message": "seo:manage required",
                    "extensions": { "code": "PERMISSION_DENIED" }
                }]
            })
        );
    }

    #[test]
    fn map_seo_http_error_maps_validation_to_bad_user_input_code() {
        let error = map_seo_http_error(SeoError::validation("invalid target locale"));

        assert_eq!(error.status, StatusCode::BAD_REQUEST);
        assert_eq!(error.code.as_str(), ErrorCode::BadUserInput.as_str());
        assert_eq!(error.message, "invalid target locale");
    }
}
