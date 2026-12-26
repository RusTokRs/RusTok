use super::ApiError;
#[cfg(feature = "ssr")]
use crate::model::StorefrontMenuItem;
use crate::model::{StorefrontMenu, StorefrontMenuLocation};
use leptos::prelude::*;

pub async fn fetch_active_menu_server(
    location: StorefrontMenuLocation,
    locale: Option<String>,
) -> Result<Option<StorefrontMenu>, ApiError> {
    active_menu_native(location, locale)
        .await
        .map_err(ApiError::from)
}

#[server(prefix = "/api/fn", endpoint = "navigation/active-menu")]
async fn active_menu_native(
    location: StorefrontMenuLocation,
    locale: Option<String>,
) -> Result<Option<StorefrontMenu>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_core::SecurityContext;
        use rustok_navigation::{
            MENU_LOCALE_NOT_FOUND_ERROR_CODE, MenuBindingService, MenuLocation, NavigationError,
            public_menu_available_from_host,
        };
        let runtime = expect_context::<HostRuntimeContext>();
        let Ok(request) = leptos_axum::extract::<rustok_api::RequestContext>().await else {
            return Ok(None);
        };
        let Some(channel_id) = request.channel_id else {
            return Ok(None);
        };
        if channel_id.is_nil() {
            return Ok(None);
        }
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(|_| ServerFnError::new("Navigation tenant context is unavailable"))?;
        let tenant_id = tenant.id;
        if !tenant.is_active || tenant_id.is_nil() || tenant_id != request.tenant_id {
            return Err(ServerFnError::new("Invalid navigation request scope"));
        }
        // The channel gate is tenant-scoped: a channel id alone must not decide
        // module availability, because a channel id can arrive from the request
        // even when the host does not resolve one.
        if !public_menu_available_from_host(&runtime, tenant_id, &request)
            .await
            .map_err(|_| ServerFnError::new("Unable to evaluate channel availability"))?
        {
            return Ok(None);
        }
        let locale = locale
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| request.locale.clone());
        let location = match location {
            StorefrontMenuLocation::Header => MenuLocation::Header,
            StorefrontMenuLocation::Footer => MenuLocation::Footer,
            StorefrontMenuLocation::Sidebar => MenuLocation::Sidebar,
            StorefrontMenuLocation::Mobile => MenuLocation::Mobile,
        };
        match MenuBindingService::new(runtime.db_clone())
            .get_active(
                tenant_id,
                SecurityContext::public_read(),
                channel_id,
                location,
                &locale,
            )
            .await
        {
            Ok(menu) => Ok(menu.map(map_menu)),
            Err(NavigationError::MenuNotFound(_)) => Ok(None),
            Err(NavigationError::Rich(rich))
                if rich.error_code.as_deref() == Some(MENU_LOCALE_NOT_FOUND_ERROR_CODE) =>
            {
                Ok(None)
            }
            Err(error) => Err(ServerFnError::new(error)),
        }
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (location, locale);
        Err(ServerFnError::new(
            "navigation/active-menu requires the `ssr` feature",
        ))
    }
}
#[cfg(feature = "ssr")]
fn map_menu(menu: rustok_navigation::MenuResponse) -> StorefrontMenu {
    StorefrontMenu {
        id: menu.id.to_string(),
        effective_locale: menu.effective_locale,
        name: menu.name,
        location: match menu.location {
            rustok_navigation::MenuLocation::Header => StorefrontMenuLocation::Header,
            rustok_navigation::MenuLocation::Footer => StorefrontMenuLocation::Footer,
            rustok_navigation::MenuLocation::Sidebar => StorefrontMenuLocation::Sidebar,
            rustok_navigation::MenuLocation::Mobile => StorefrontMenuLocation::Mobile,
        },
        items: menu.items.into_iter().map(map_item).collect(),
    }
}
#[cfg(feature = "ssr")]
fn map_item(item: rustok_navigation::MenuItemResponse) -> StorefrontMenuItem {
    StorefrontMenuItem {
        id: item.id.to_string(),
        title: item.title,
        url: item.url,
        icon: item.icon,
        children: item.children.into_iter().map(map_item).collect(),
    }
}
