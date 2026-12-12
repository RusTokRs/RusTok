use leptos::prelude::*;

#[cfg(feature = "ssr")]
use rustok_seo::SeoBulkApplyMode;
#[cfg(feature = "ssr")]
use rustok_seo::SeoTargetCapabilityKind;
#[cfg(feature = "ssr")]
use rustok_seo::{SeoApplicationServices, SharedSeoDefaultsAdminWriter};
use rustok_seo::{
    SeoBulkApplyInput, SeoBulkExportInput, SeoBulkImportInput, SeoBulkJobRecord, SeoBulkJobStatus,
    SeoBulkListInput, SeoBulkPage, SeoBulkSelectionInput, SeoBulkSelectionPreviewRecord,
    SeoDiagnosticsSummaryRecord, SeoIndexDeliveryStatusRecord, SeoIndexRepairReplayInput,
    SeoIndexRepairReplayResultRecord, SeoModuleSettings, SeoRedirectInput, SeoRedirectRecord,
    SeoRobotsPreviewRecord, SeoSitemapStatusRecord, SeoTargetRegistryEntry,
};

#[cfg(feature = "ssr")]
use rustok_core::ModuleRuntimeExtensions;
#[cfg(feature = "ssr")]
use uuid::Uuid;

#[cfg(feature = "ssr")]
fn require_permission(
    auth: &rustok_api::AuthContext,
    required: &[rustok_api::Permission],
    message: &str,
) -> Result<(), ServerFnError> {
    if rustok_api::has_any_effective_permission(&auth.permissions, required) {
        Ok(())
    } else {
        Err(ServerFnError::new(message))
    }
}

#[cfg(feature = "ssr")]
fn map_seo_error(err: rustok_seo::SeoError) -> ServerFnError {
    match err {
        rustok_seo::SeoError::Validation(msg) => ServerFnError::new(msg),
        rustok_seo::SeoError::Configuration(msg) => {
            ServerFnError::new(format!("Configuration error: {msg}"))
        }
        rustok_seo::SeoError::NotFound => ServerFnError::new("SEO target not found"),
        rustok_seo::SeoError::PermissionDenied => ServerFnError::new("Permission denied"),
        rustok_seo::SeoError::Database(db_err) => {
            tracing::error!(%db_err, "SEO database operation failed");
            ServerFnError::new("Internal database error")
        }
    }
}

#[cfg(feature = "ssr")]
pub(super) async fn seo_service_from_context() -> Result<
    (
        SeoApplicationServices,
        rustok_api::AuthContext,
        rustok_api::TenantContext,
    ),
    ServerFnError,
> {
    use leptos::prelude::expect_context;
    use rustok_api::HostRuntimeContext;
    use rustok_core::events::TransactionalEventBus;

    let runtime_ctx = expect_context::<HostRuntimeContext>();
    let auth = leptos_axum::extract::<rustok_api::AuthContext>()
        .await
        .map_err(ServerFnError::new)?;
    let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
        .await
        .map_err(ServerFnError::new)?;

    if auth.tenant_id != tenant.id {
        return Err(ServerFnError::new("Permission denied: tenant mismatch"));
    }

    Ok((
        {
            let event_bus = runtime_ctx
                .shared_get::<TransactionalEventBus>()
                .ok_or_else(|| {
                    ServerFnError::new(
                        "SEO native transport requires TransactionalEventBus in host runtime context",
                    )
                })?;
            let extensions = runtime_ctx
                .shared_get::<std::sync::Arc<ModuleRuntimeExtensions>>()
                .ok_or_else(|| {
                    ServerFnError::new(
                        "SEO runtime extensions are not initialized; host bootstrap must insert ModuleRuntimeExtensions",
                    )
                })?;
            SeoApplicationServices::from_runtime_extensions(
                runtime_ctx.db_clone(),
                event_bus,
                &extensions,
            )
            .map_err(map_seo_error)?
        },
        auth,
        tenant,
    ))
}

#[server(prefix = "/api/fn", endpoint = "seo/redirects")]
pub(super) async fn seo_redirects_native() -> Result<Vec<SeoRedirectRecord>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_READ],
            "seo:read required",
        )?;

        service
            .redirects()
            .list_redirects(tenant.id)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "seo/redirects requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/upsert-redirect")]
pub(super) async fn seo_upsert_redirect_native(
    input: SeoRedirectInput,
) -> Result<SeoRedirectRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_UPDATE],
            "seo:update required",
        )?;

        service
            .redirects()
            .upsert_redirect(&tenant, input)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = input;
        Err(ServerFnError::new(
            "seo/upsert-redirect requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/sitemap-status")]
pub(super) async fn seo_sitemap_status_native() -> Result<SeoSitemapStatusRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[
                rustok_api::Permission::SEO_READ,
                rustok_api::Permission::SEO_GENERATE,
            ],
            "seo:read or seo:generate required",
        )?;

        service
            .sitemaps()
            .sitemap_status(&tenant)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "seo/sitemap-status requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/generate-sitemaps")]
pub(super) async fn seo_generate_sitemaps_native() -> Result<SeoSitemapStatusRecord, ServerFnError>
{
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_GENERATE],
            "seo:generate required",
        )?;

        service
            .sitemaps()
            .generate_sitemaps(&tenant)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "seo/generate-sitemaps requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/settings")]
pub(super) async fn seo_settings_native() -> Result<SeoModuleSettings, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_READ],
            "seo:read required",
        )?;

        service
            .settings()
            .load_settings(tenant.id)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "seo/settings requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/save-settings")]
pub(super) async fn seo_save_settings_native(
    input: SeoModuleSettings,
) -> Result<SeoModuleSettings, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<rustok_api::AuthContext>()
            .await
            .map_err(|_| ServerFnError::new("SEO settings access denied"))?;
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(|_| ServerFnError::new("SEO settings access denied"))?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_UPDATE],
            "seo:update required",
        )?;

        let writer = runtime_ctx
            .shared_get::<SharedSeoDefaultsAdminWriter>()
            .ok_or_else(|| ServerFnError::new("SEO settings are unavailable"))?;
        writer
            .0
            .save_defaults(&tenant, &auth, input)
            .await
            .map_err(|error| ServerFnError::new(error.message))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = input;
        Err(ServerFnError::new(
            "seo/save-settings requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/robots-preview")]
pub(super) async fn seo_robots_preview_native() -> Result<SeoRobotsPreviewRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_READ],
            "seo:read required",
        )?;

        service
            .sitemaps()
            .robots_preview(&tenant)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "seo/robots-preview requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/diagnostics")]
pub(super) async fn seo_diagnostics_native(
    locale: Option<String>,
) -> Result<SeoDiagnosticsSummaryRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[
                rustok_api::Permission::SEO_READ,
                rustok_api::Permission::SEO_MANAGE,
            ],
            "seo:read or seo:manage required",
        )?;

        service
            .operations()
            .diagnostics_summary(&tenant, locale.as_deref())
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = locale;
        Err(ServerFnError::new(
            "seo/diagnostics requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/bulk-items")]
pub(super) async fn seo_bulk_items_native(
    input: SeoBulkListInput,
) -> Result<SeoBulkPage, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_MANAGE],
            "seo:manage required",
        )?;

        service
            .bulk()
            .list_bulk_items(&tenant, input)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = input;
        Err(ServerFnError::new(
            "seo/bulk-items requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/bulk-targets")]
pub(super) async fn seo_bulk_targets_native() -> Result<Vec<SeoTargetRegistryEntry>, ServerFnError>
{
    #[cfg(feature = "ssr")]
    {
        let (service, auth, _tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_MANAGE],
            "seo:manage required",
        )?;

        Ok(service
            .routing()
            .target_registry_entries(Some(SeoTargetCapabilityKind::Bulk)))
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "seo/bulk-targets requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/bulk-selection-preview")]
pub(super) async fn seo_bulk_selection_preview_native(
    input: SeoBulkSelectionInput,
) -> Result<SeoBulkSelectionPreviewRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_MANAGE],
            "seo:manage required",
        )?;

        service
            .bulk()
            .preview_bulk_selection_count(&tenant, input)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = input;
        Err(ServerFnError::new(
            "seo/bulk-selection-preview requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/bulk-jobs")]
pub(super) async fn seo_bulk_jobs_native(
    limit: Option<i32>,
    status: Option<SeoBulkJobStatus>,
) -> Result<Vec<SeoBulkJobRecord>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_MANAGE],
            "seo:manage required",
        )?;

        service
            .bulk()
            .list_bulk_jobs(
                tenant.id,
                limit.unwrap_or(20).clamp(1, 100) as usize,
                status,
            )
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (limit, status);
        Err(ServerFnError::new(
            "seo/bulk-jobs requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/bulk-job")]
pub(super) async fn seo_bulk_job_native(
    job_id: String,
) -> Result<Option<SeoBulkJobRecord>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_MANAGE],
            "seo:manage required",
        )?;
        let job_id = Uuid::parse_str(job_id.as_str())
            .map_err(|_| ServerFnError::new("Invalid bulk job ID"))?;

        service
            .bulk()
            .bulk_job(tenant.id, job_id)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = job_id;
        Err(ServerFnError::new(
            "seo/bulk-job requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn require_bulk_write_permissions(
    auth: &rustok_api::AuthContext,
    publish_after_write: bool,
) -> Result<(), ServerFnError> {
    require_permission(
        auth,
        &[rustok_api::Permission::SEO_MANAGE],
        "seo:manage required",
    )?;
    require_permission(
        auth,
        &[rustok_api::Permission::SEO_UPDATE],
        "seo:update required",
    )?;
    if publish_after_write {
        require_permission(
            auth,
            &[rustok_api::Permission::SEO_PUBLISH],
            "seo:publish required",
        )?;
    }
    Ok(())
}

#[server(prefix = "/api/fn", endpoint = "seo/queue-bulk-apply")]
pub(super) async fn seo_queue_bulk_apply_native(
    input: SeoBulkApplyInput,
) -> Result<SeoBulkJobRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        if input.apply_mode == SeoBulkApplyMode::PreviewOnly {
            require_permission(
                &auth,
                &[rustok_api::Permission::SEO_MANAGE],
                "seo:manage required",
            )?;
        } else {
            require_bulk_write_permissions(&auth, input.publish_after_write)?;
        }

        service
            .bulk()
            .queue_bulk_apply(&tenant, Some(auth.user_id), input)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = input;
        Err(ServerFnError::new(
            "seo/queue-bulk-apply requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/queue-bulk-import")]
pub(super) async fn seo_queue_bulk_import_native(
    input: SeoBulkImportInput,
) -> Result<SeoBulkJobRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_bulk_write_permissions(&auth, input.publish_after_write)?;

        service
            .bulk()
            .queue_bulk_import(&tenant, Some(auth.user_id), input)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = input;
        Err(ServerFnError::new(
            "seo/queue-bulk-import requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/queue-bulk-export")]
pub(super) async fn seo_queue_bulk_export_native(
    input: SeoBulkExportInput,
) -> Result<SeoBulkJobRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_MANAGE],
            "seo:manage required",
        )?;

        service
            .bulk()
            .queue_bulk_export(&tenant, Some(auth.user_id), input)
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = input;
        Err(ServerFnError::new(
            "seo/queue-bulk-export requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/index-tracking")]
pub(super) async fn seo_index_tracking_native(
    target_type: Option<String>,
) -> Result<SeoIndexDeliveryStatusRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_MANAGE],
            "seo:manage required",
        )?;

        service
            .operations()
            .index_delivery_status(tenant.id, target_type.as_deref())
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = target_type;
        Err(ServerFnError::new(
            "seo/index-tracking requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "seo/index-repair-replay")]
pub(super) async fn seo_index_repair_replay_native(
    input: SeoIndexRepairReplayInput,
) -> Result<SeoIndexRepairReplayResultRecord, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (service, auth, tenant) = seo_service_from_context().await?;
        require_permission(
            &auth,
            &[rustok_api::Permission::SEO_MANAGE],
            "seo:manage required",
        )?;

        service
            .operations()
            .run_index_repair_replay(
                tenant.id,
                input.target_type.as_deref(),
                input.limit.clamp(1, 500) as usize,
                input.replay_historical,
            )
            .await
            .map_err(map_seo_error)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = input;
        Err(ServerFnError::new(
            "seo/index-repair-replay requires the `ssr` feature",
        ))
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::require_permission;
    use rustok_api::{AuthContext, Permission};
    use rustok_seo::SeoIndexRepairReplayInput;
    use uuid::Uuid;

    fn auth_with_permissions(permissions: Vec<Permission>) -> AuthContext {
        AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            permissions,
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        }
    }

    #[test]
    fn require_permission_accepts_manage_for_update() {
        let auth = auth_with_permissions(vec![Permission::SEO_MANAGE]);

        let result = require_permission(&auth, &[Permission::SEO_UPDATE], "seo:update required");

        assert!(result.is_ok());
    }

    #[test]
    fn require_permission_rejects_missing_permission() {
        let auth = auth_with_permissions(vec![Permission::SEO_READ]);

        let result = require_permission(&auth, &[Permission::SEO_UPDATE], "seo:update required");

        assert!(
            result
                .expect_err("missing permission should fail")
                .to_string()
                .contains("seo:update required"),
            "missing permission error should mention seo:update required"
        );
    }

    #[test]
    fn normalize_index_target_type_accepts_supported_values() {
        assert_eq!(
            super::super::normalize_index_target_type(Some(" content ".to_string()))
                .expect("content target"),
            Some("content".to_string())
        );
        assert_eq!(
            super::super::normalize_index_target_type(Some("PRODUCT".to_string()))
                .expect("product target"),
            Some("product".to_string())
        );
        assert_eq!(
            super::super::normalize_index_target_type(Some("   ".to_string()))
                .expect("empty target"),
            None
        );
    }

    #[test]
    fn normalize_index_target_type_rejects_unknown_values() {
        let err = super::super::normalize_index_target_type(Some("forum".to_string()))
            .expect_err("unsupported target type must fail");
        assert_eq!(err, "Index target type must be `content` or `product`");
    }

    #[test]
    fn normalize_index_repair_input_clamps_limit_and_normalizes_target_type() {
        let input = super::super::normalize_index_repair_replay_input(SeoIndexRepairReplayInput {
            target_type: Some(" PRODUCT ".to_string()),
            limit: 700,
            replay_historical: true,
        })
        .expect("input should normalize");

        assert_eq!(input.target_type.as_deref(), Some("product"));
        assert_eq!(input.limit, 500);
        assert!(input.replay_historical);
    }
}
