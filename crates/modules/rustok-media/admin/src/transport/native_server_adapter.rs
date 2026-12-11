use leptos::prelude::*;

use crate::model::{
    MediaListItem, MediaListPayload, MediaTranslationPayload, MediaUsageSnapshot,
    UpsertTranslationPayload,
};

#[cfg(any(feature = "ssr", test))]
fn parse_uuid(value: &str) -> Result<uuid::Uuid, ServerFnError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ServerFnError::new("media ID cannot be empty"));
    }
    let id = uuid::Uuid::parse_str(trimmed).map_err(|err| ServerFnError::new(err.to_string()))?;
    if id.is_nil() {
        return Err(ServerFnError::new("media ID cannot be nil"));
    }
    Ok(id)
}

#[cfg(feature = "ssr")]
async fn authorize_provider(
    action: rustok_api::Action,
) -> Result<(uuid::Uuid, rustok_media_ports::MediaAdminProvider), ServerFnError> {
    let auth = leptos_axum::extract::<rustok_api::AuthContext>()
        .await
        .map_err(ServerFnError::new)?;
    let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
        .await
        .map_err(ServerFnError::new)?;
    require_permission(&auth, tenant.id, action)?;

    let runtime = use_context::<rustok_api::HostRuntimeContext>()
        .ok_or_else(|| ServerFnError::new("Media provider is unavailable"))?;
    Ok((tenant.id, resolve_provider(&runtime, tenant.id).await?))
}

#[cfg(feature = "ssr")]
fn require_permission(
    auth: &rustok_api::AuthContext,
    tenant_id: uuid::Uuid,
    action: rustok_api::Action,
) -> Result<(), ServerFnError> {
    if tenant_id.is_nil() || auth.tenant_id.is_nil() || auth.user_id.is_nil() {
        return Err(ServerFnError::new("tenant ID or user ID cannot be nil"));
    }
    if auth.tenant_id != tenant_id {
        return Err(ServerFnError::new(
            "Media tenant does not match the authenticated tenant",
        ));
    }
    let permission = rustok_api::Permission::new(rustok_api::Resource::Media, action);
    if !rustok_api::has_effective_permission(&auth.permissions, &permission) {
        return Err(ServerFnError::new(format!("{permission} required")));
    }
    Ok(())
}

#[cfg(feature = "ssr")]
async fn resolve_provider(
    runtime: &rustok_api::HostRuntimeContext,
    tenant_id: uuid::Uuid,
) -> Result<rustok_media_ports::MediaAdminProvider, ServerFnError> {
    let provider = runtime
        .shared_get::<rustok_media_ports::MediaAdminProvider>()
        .ok_or_else(|| ServerFnError::new("Media provider is unavailable"))?;
    require_enabled(&provider.effective_policy, tenant_id).await?;
    Ok(provider)
}

#[cfg(feature = "ssr")]
async fn require_enabled(
    reader: &rustok_api::module_policy::SharedModuleEffectivePolicyReader,
    tenant_id: uuid::Uuid,
) -> Result<(), ServerFnError> {
    let policy = reader
        .0
        .resolve(tenant_id)
        .await
        .map_err(|_| ServerFnError::new("Media availability could not be checked"))?;
    if !policy
        .decisions
        .iter()
        .any(|decision| decision.module_slug == "media" && decision.enabled)
    {
        return Err(ServerFnError::new("Media is disabled for this tenant"));
    }
    Ok(())
}

#[cfg(feature = "ssr")]
fn media_list_item(item: rustok_media_ports::MediaItem) -> MediaListItem {
    MediaListItem {
        id: item.id.to_string(),
        tenant_id: item.tenant_id.to_string(),
        uploaded_by: item.uploaded_by.map(|value| value.to_string()),
        filename: item.filename,
        original_name: item.original_name,
        mime_type: item.mime_type,
        size: item.size,
        storage_driver: item.storage_driver,
        public_url: item.public_url,
        width: item.width,
        height: item.height,
        created_at: item.created_at.to_rfc3339(),
    }
}

#[cfg(feature = "ssr")]
fn media_translation(item: rustok_media_ports::MediaTranslationItem) -> MediaTranslationPayload {
    MediaTranslationPayload {
        id: item.id.to_string(),
        media_id: item.media_id.to_string(),
        locale: item.locale,
        title: item.title,
        alt_text: item.alt_text,
        caption: item.caption,
    }
}

#[server(prefix = "/api/fn", endpoint = "media/library")]
pub(super) async fn media_library_native(
    page: i32,
    per_page: i32,
    public_images_only: bool,
    filename_search: Option<String>,
) -> Result<MediaListPayload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (tenant_id, provider) = authorize_provider(rustok_api::Action::List).await?;
        let limit = per_page.clamp(1, 100) as u64;
        let offset = u64::from((page.max(1) - 1) as u32).saturating_mul(limit);
        let (items, total) = provider
            .operations
            .list(
                tenant_id,
                limit,
                offset,
                public_images_only,
                filename_search.as_deref(),
            )
            .await
            .map_err(ServerFnError::new)?;

        Ok(MediaListPayload {
            items: items.into_iter().map(media_list_item).collect(),
            total,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (page, per_page, public_images_only, filename_search);
        Err(ServerFnError::new(
            "media/library requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "media/detail")]
pub(super) async fn media_detail_native(
    media_id: String,
) -> Result<Option<MediaListItem>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (tenant_id, provider) = authorize_provider(rustok_api::Action::Read).await?;
        match provider
            .operations
            .get(tenant_id, parse_uuid(&media_id)?)
            .await
        {
            Ok(item) => Ok(Some(media_list_item(item))),
            Err(err) if err.kind == rustok_api::PortErrorKind::NotFound => Ok(None),
            Err(err) => Err(ServerFnError::new(err.to_string())),
        }
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = media_id;
        Err(ServerFnError::new(
            "media/detail requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "media/translations")]
pub(super) async fn media_translations_native(
    media_id: String,
) -> Result<Vec<MediaTranslationPayload>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (tenant_id, provider) = authorize_provider(rustok_api::Action::Read).await?;
        let items = provider
            .operations
            .get_translations(tenant_id, parse_uuid(&media_id)?)
            .await
            .map_err(ServerFnError::new)?;
        Ok(items.into_iter().map(media_translation).collect())
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = media_id;
        Err(ServerFnError::new(
            "media/translations requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "media/upsert-translation")]
pub(super) async fn media_upsert_translation_native(
    media_id: String,
    payload: UpsertTranslationPayload,
) -> Result<MediaTranslationPayload, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (tenant_id, provider) = authorize_provider(rustok_api::Action::Update).await?;

        let locale = payload.locale.trim().to_string();
        if locale.is_empty() {
            return Err(ServerFnError::new("translation locale cannot be empty"));
        }
        let item = provider
            .operations
            .upsert_translation(
                tenant_id,
                parse_uuid(&media_id)?,
                rustok_media_ports::UpsertTranslationInput {
                    locale,
                    title: payload.title,
                    alt_text: payload.alt_text,
                    caption: payload.caption,
                },
            )
            .await
            .map_err(ServerFnError::new)?;
        Ok(media_translation(item))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (media_id, payload);
        Err(ServerFnError::new(
            "media/upsert-translation requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "media/delete")]
pub(super) async fn media_delete_native(media_id: String) -> Result<bool, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (tenant_id, provider) = authorize_provider(rustok_api::Action::Delete).await?;
        provider
            .operations
            .delete(tenant_id, parse_uuid(&media_id)?)
            .await
            .map_err(ServerFnError::new)?;
        Ok(true)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = media_id;
        Err(ServerFnError::new(
            "media/delete requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "media/usage")]
pub(super) async fn media_usage_native() -> Result<MediaUsageSnapshot, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let (tenant_id, provider) = authorize_provider(rustok_api::Action::List).await?;
        let snapshot = provider
            .operations
            .usage_snapshot(tenant_id)
            .await
            .map_err(ServerFnError::new)?;

        Ok(MediaUsageSnapshot {
            tenant_id: tenant_id.to_string(),
            file_count: snapshot.file_count,
            total_bytes: snapshot.total_bytes,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new("media/usage requires the `ssr` feature"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_uuid_valid() {
        let valid = "11111111-2222-3333-4444-555555555555";
        let parsed = parse_uuid(valid).expect("should parse valid uuid");
        assert_eq!(parsed.to_string(), valid);
    }

    #[test]
    fn parse_uuid_trims_whitespace() {
        let valid = "  11111111-2222-3333-4444-555555555555 \n ";
        let parsed = parse_uuid(valid).expect("should parse trimmed uuid");
        assert_eq!(parsed.to_string(), "11111111-2222-3333-4444-555555555555");
    }

    #[test]
    fn parse_uuid_rejects_empty() {
        assert!(parse_uuid("").is_err());
        assert!(parse_uuid("   ").is_err());
    }

    #[test]
    fn parse_uuid_rejects_nil() {
        assert!(parse_uuid("00000000-0000-0000-0000-000000000000").is_err());
    }

    #[test]
    fn parse_uuid_rejects_invalid_format() {
        assert!(parse_uuid("not-a-uuid").is_err());
    }

    #[cfg(feature = "ssr")]
    #[test]
    fn native_admin_requires_matching_tenant_and_exact_media_permissions() {
        use rustok_api::{Action, AuthContext, Permission, Resource};
        use uuid::Uuid;

        let tenant_id = Uuid::new_v4();
        let auth = AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions: vec![Permission::new(Resource::Media, Action::List)],
            client_id: None,
            scopes: vec![],
            grant_type: "test".into(),
        };
        assert!(require_permission(&auth, tenant_id, Action::List).is_ok());
        for action in [Action::Read, Action::Update, Action::Delete] {
            assert!(require_permission(&auth, tenant_id, action).is_err());
        }
        assert!(require_permission(&auth, Uuid::new_v4(), Action::List).is_err());
        assert!(require_permission(&auth, Uuid::nil(), Action::List).is_err());
    }

    #[cfg(feature = "ssr")]
    #[tokio::test]
    async fn native_admin_checks_current_effective_policy_and_requires_a_provider() {
        use rustok_api::{
            HostRuntimeContext, ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyView,
            module_policy::{
                ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
                SharedModuleEffectivePolicyReader,
            },
        };
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        use uuid::Uuid;

        struct Policy {
            tenant_id: Uuid,
            enabled: AtomicBool,
        }

        #[async_trait::async_trait]
        impl ModuleEffectivePolicyReader for Policy {
            async fn resolve(
                &self,
                tenant_id: Uuid,
            ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
                assert_eq!(tenant_id, self.tenant_id);
                Ok(ModuleEffectivePolicyView {
                    policy_revision: "test".into(),
                    decisions: vec![ModuleEffectivePolicyDecisionView {
                        module_slug: "media".into(),
                        enabled: self.enabled.load(Ordering::Relaxed),
                        selection_source:
                            rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault,
                        policy_revision: "test".into(),
                        denial_reasons: vec![],
                    }],
                })
            }
        }

        let tenant_id = Uuid::new_v4();
        let policy = Arc::new(Policy {
            tenant_id,
            enabled: AtomicBool::new(false),
        });
        let host = HostRuntimeContext::new(Default::default());
        assert_eq!(
            resolve_provider(&host, tenant_id).await.err().unwrap(),
            ServerFnError::new("Media provider is unavailable")
        );
        let reader = SharedModuleEffectivePolicyReader(policy.clone());
        assert_eq!(
            require_enabled(&reader, tenant_id).await.unwrap_err(),
            ServerFnError::new("Media is disabled for this tenant")
        );
        policy.enabled.store(true, Ordering::Relaxed);
        require_enabled(&reader, tenant_id).await.unwrap();
    }
}
