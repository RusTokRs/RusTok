use super::types::*;
use crate::services::{
    MENU_LOCALE_NOT_FOUND_ERROR_CODE, MENU_TRANSLATION_INTEGRITY_ERROR_CODE,
    channel_availability::public_menu_channel_available,
};
use crate::{MenuBindingService, MenuService, NavigationError};
use async_graphql::{Context, ErrorExtensions, Object, Result};
use rustok_api::{
    AuthContext, RequestContext, TenantContext,
    graphql::{GraphqlRuntimeInputs, require_module_enabled, resolve_graphql_locale},
};
use rustok_channel_ports::ActiveChannelSelectionPort;
use rustok_core::SecurityContext;
use sea_orm::DatabaseConnection;
use std::sync::Arc;
use uuid::Uuid;

const MODULE_SLUG: &str = "navigation";

#[derive(Default)]
pub struct NavigationQuery;

#[Object]
impl NavigationQuery {
    async fn menu(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        locale: Option<String>,
    ) -> Result<Option<GqlMenu>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        if tenant.id.is_nil() {
            return Err(async_graphql::Error::new("Tenant ID must not be nil")
                .extend_with(|_, extensions| extensions.set("code", "BAD_REQUEST")));
        }
        if id.is_nil() {
            return Err(async_graphql::Error::new("Menu ID must not be nil")
                .extend_with(|_, extensions| extensions.set("code", "BAD_REQUEST")));
        }
        let effective_locale = resolve_graphql_locale(ctx, locale.as_deref());
        match MenuService::new(db.clone())
            .get(
                tenant.id,
                request_security_context(ctx),
                id,
                &effective_locale,
            )
            .await
        {
            Ok(menu) => Ok(Some(menu.into())),
            Err(NavigationError::MenuNotFound(_)) => Ok(None),
            Err(NavigationError::Rich(rich))
                if rich.error_code.as_deref() == Some(MENU_LOCALE_NOT_FOUND_ERROR_CODE) =>
            {
                Ok(None)
            }
            Err(error) => Err(map_query_error(error)),
        }
    }

    async fn active_menu(
        &self,
        ctx: &Context<'_>,
        location: GqlMenuLocation,
        locale: Option<String>,
    ) -> Result<Option<GqlMenu>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let tenant = ctx.data::<TenantContext>()?;
        if tenant.id.is_nil() {
            return Err(async_graphql::Error::new("Tenant ID must not be nil")
                .extend_with(|_, extensions| extensions.set("code", "BAD_REQUEST")));
        }
        let Some(channel_id) = ctx
            .data_opt::<RequestContext>()
            .and_then(|request| request.channel_id)
        else {
            return Ok(None);
        };
        if channel_id.is_nil() {
            return Ok(None);
        }
        let effective_locale = resolve_graphql_locale(ctx, locale.as_deref());
        match MenuBindingService::new(db.clone())
            .get_active(
                tenant.id,
                request_security_context(ctx),
                channel_id,
                location.into(),
                &effective_locale,
            )
            .await
        {
            Ok(menu) => Ok(menu.map(Into::into)),
            Err(NavigationError::MenuNotFound(_)) => Ok(None),
            Err(NavigationError::Rich(rich))
                if rich.error_code.as_deref() == Some(MENU_LOCALE_NOT_FOUND_ERROR_CODE) =>
            {
                Ok(None)
            }
            Err(error) => Err(map_query_error(error)),
        }
    }
}

fn request_security_context(ctx: &Context<'_>) -> SecurityContext {
    ctx.data_opt::<AuthContext>()
        .map(|auth| {
            SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions)
        })
        .unwrap_or_else(SecurityContext::public_read)
}

async fn require_public_channel_enabled(ctx: &Context<'_>) -> Result<()> {
    let tenant = ctx.data::<TenantContext>()?;
    if ctx.data_opt::<AuthContext>().is_some_and(|auth| {
        auth.tenant_id == tenant.id
            && rustok_api::has_any_effective_permission(
                &auth.permissions,
                &[rustok_api::Permission::NAVIGATION_MANAGE],
            )
    }) {
        return Ok(());
    }
    let Some(request) = ctx.data_opt::<RequestContext>() else {
        return Ok(());
    };
    let channels = ctx.data_opt::<GraphqlRuntimeInputs>().and_then(|inputs| {
        inputs
            .shared_get::<Option<Arc<dyn ActiveChannelSelectionPort>>>()
            .unwrap_or_else(|| inputs.shared_get::<Arc<dyn ActiveChannelSelectionPort>>())
    });
    let enabled = public_menu_channel_available(channels.as_deref(), tenant.id, request)
        .await
        .map_err(|error| {
            tracing::warn!(channel_id = ?request.channel_id, code = %error.code, "navigation channel gate unavailable");
            async_graphql::Error::new("Unable to evaluate channel availability")
                .extend_with(|_, extensions| extensions.set("code", "INTERNAL_SERVER_ERROR"))
        })?;
    if enabled {
        Ok(())
    } else {
        Err(
            async_graphql::Error::new("Navigation is not enabled for the current channel")
                .extend_with(|_, extensions| extensions.set("code", "MODULE_NOT_ENABLED")),
        )
    }
}

fn map_query_error(error: NavigationError) -> async_graphql::Error {
    let code = match &error {
        NavigationError::Rich(rich)
            if rich.error_code.as_deref() == Some(MENU_TRANSLATION_INTEGRITY_ERROR_CODE) =>
        {
            MENU_TRANSLATION_INTEGRITY_ERROR_CODE
        }
        NavigationError::Conflict(_) => "CONFLICT",
        NavigationError::Validation(_) => "BAD_REQUEST",
        NavigationError::Forbidden(_) => "NAVIGATION_PERMISSION_DENIED",
        NavigationError::Database(_) => "INTERNAL_SERVER_ERROR",
        NavigationError::Rich(rich) => rich
            .error_code
            .as_deref()
            .unwrap_or("NAVIGATION_OPERATION_FAILED"),
        _ => "NAVIGATION_OPERATION_FAILED",
    };
    async_graphql::Error::new(error.to_string())
        .extend_with(|_, extensions| extensions.set("code", code))
}
