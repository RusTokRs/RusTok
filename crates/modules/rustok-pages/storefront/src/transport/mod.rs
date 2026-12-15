mod graphql_adapter;
mod host_route_adapter;
mod native_server_adapter;

use leptos::prelude::ServerFnError;
use rustok_ui_transport::{UiTransportError, UiTransportPath, execute_selected_transport};
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};

use crate::model::StorefrontPagesData;

pub use host_route_adapter::{
    StorefrontPageRouteDecision, StorefrontPageRouteDisposition, resolve_storefront_page_route,
};

#[cfg(feature = "ssr")]
pub use native_server_adapter::{
    AdmittedStorefrontSectionRoutes, read_admitted_section_routes,
    read_published_storefront_category_layout, read_published_storefront_home,
    read_published_storefront_section_home,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ApiError {
    Graphql(String),
    ServerFn(String),
}

impl Display for ApiError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Graphql(error) => write!(f, "{error}"),
            Self::ServerFn(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<ServerFnError> for ApiError {
    fn from(value: ServerFnError) -> Self {
        Self::ServerFn(value.to_string())
    }
}

pub type PagesTransportError = UiTransportError;

fn selected_transport_path() -> UiTransportPath {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        UiTransportPath::NativeServer
    }
    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        UiTransportPath::Graphql
    }
}

pub async fn fetch_pages(
    page_slug: String,
    locale: Option<String>,
) -> Result<StorefrontPagesData, PagesTransportError> {
    let native_page_slug = page_slug.clone();
    let native_locale = locale.clone();
    execute_selected_transport(
        "pages",
        selected_transport_path(),
        move || {
            native_server_adapter::fetch_storefront_pages_server(
                configured_tenant_slug(),
                native_page_slug,
                native_locale,
            )
        },
        move || graphql_adapter::fetch_storefront_pages(page_slug, locale),
    )
    .await
}

#[cfg(feature = "ssr")]
fn configured_fallback_tenant_slug(requested: Option<&str>) -> Result<String, ServerFnError> {
    let configured = configured_tenant_slug().ok_or_else(|| {
        ServerFnError::new("Pages storefront server function requires a configured tenant fallback")
    })?;
    let requested = requested.map(str::trim).filter(|value| !value.is_empty());
    if let Some(requested) = requested
        && requested != configured
    {
        return Err(ServerFnError::new(format!(
            "Pages storefront tenant fallback does not match the configured host tenant: {requested}"
        )));
    }
    Ok(configured)
}

fn configured_tenant_slug() -> Option<String> {
    [
        "RUSTOK_TENANT_SLUG",
        "NEXT_PUBLIC_TENANT_SLUG",
        "NEXT_PUBLIC_DEFAULT_TENANT_SLUG",
    ]
    .into_iter()
    .find_map(|key| {
        std::env::var(key).ok().and_then(|value| {
            let trimmed = value.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_test_profile_uses_graphql_transport_without_native_fallback() {
        #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
        assert_eq!(selected_transport_path(), UiTransportPath::Graphql);
        #[cfg(any(feature = "ssr", feature = "hydrate"))]
        assert_eq!(selected_transport_path(), UiTransportPath::NativeServer);
    }
}
