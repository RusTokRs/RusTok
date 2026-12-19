pub mod graphql_adapter;
pub mod native_server_adapter;

use crate::model::{
    SearchFilterPreset, SearchPreviewFilters, SearchPreviewPayload, SearchSuggestion,
    TrackSearchClickPayload,
};
use leptos::prelude::ServerFnError;
use rustok_ui_transport::{UiTransportError, UiTransportPath, execute_selected_transport};
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};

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

pub type SearchTransportError = UiTransportError;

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

pub(crate) fn configured_tenant_slug() -> Option<String> {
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

pub async fn fetch_search(
    query: String,
    locale: Option<String>,
    preset_key: Option<String>,
    filters: SearchPreviewFilters,
) -> Result<SearchPreviewPayload, SearchTransportError> {
    let native_query = query.clone();
    let native_locale = locale.clone();
    let native_preset_key = preset_key.clone();
    let native_filters = filters.clone();

    execute_selected_transport(
        "search",
        selected_transport_path(),
        move || {
            native_server_adapter::fetch_search(
                native_query,
                native_locale,
                native_preset_key,
                native_filters,
            )
        },
        move || graphql_adapter::fetch_search(query, locale, preset_key, filters),
    )
    .await
}

/// Canonical Search transport for paged, server-filtered Blog results.
/// Filters are applied by PostgreSQL before total/count and page offset.
pub async fn fetch_search_page(
    query: String,
    locale: Option<String>,
    preset_key: Option<String>,
    filters: SearchPreviewFilters,
    tag: Option<String>,
    limit: usize,
    offset: usize,
) -> Result<SearchPreviewPayload, SearchTransportError> {
    let native = (
        query.clone(),
        locale.clone(),
        preset_key.clone(),
        filters.clone(),
        tag.clone(),
    );
    execute_selected_transport(
        "search",
        selected_transport_path(),
        move || {
            native_server_adapter::fetch_search_page(
                native.0, native.1, native.2, native.3, native.4, limit, offset,
            )
        },
        move || {
            graphql_adapter::fetch_search_page(
                query, locale, preset_key, filters, tag, limit, offset,
            )
        },
    )
    .await
}

pub async fn fetch_suggestions(
    query: String,
    locale: Option<String>,
) -> Result<Vec<SearchSuggestion>, SearchTransportError> {
    let native_query = query.clone();
    let native_locale = locale.clone();
    execute_selected_transport(
        "search",
        selected_transport_path(),
        move || native_server_adapter::fetch_suggestions(native_query, native_locale),
        move || graphql_adapter::fetch_suggestions(query, locale),
    )
    .await
}

pub async fn fetch_filter_presets() -> Result<Vec<SearchFilterPreset>, SearchTransportError> {
    execute_selected_transport(
        "search",
        selected_transport_path(),
        native_server_adapter::fetch_filter_presets,
        graphql_adapter::fetch_filter_presets,
    )
    .await
}

pub async fn track_search_click(
    query_log_id: String,
    document_id: String,
    position: Option<i32>,
    href: Option<String>,
) -> Result<TrackSearchClickPayload, SearchTransportError> {
    let native_query_log_id = query_log_id.clone();
    let native_document_id = document_id.clone();
    let native_href = href.clone();
    execute_selected_transport(
        "search",
        selected_transport_path(),
        move || {
            native_server_adapter::track_search_click(
                native_query_log_id,
                native_document_id,
                position,
                native_href,
            )
        },
        move || graphql_adapter::track_search_click(query_log_id, document_id, position, href),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_test_profile_uses_graphql_transport() {
        #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
        assert_eq!(selected_transport_path(), UiTransportPath::Graphql);
        #[cfg(any(feature = "ssr", feature = "hydrate"))]
        assert_eq!(selected_transport_path(), UiTransportPath::NativeServer);
    }
}

/// Separate exact Product operation. The selected transport never retries it on
/// mixed-source Search or the other transport.
pub async fn fetch_product_catalog(
    input: crate::model::ProductCatalogSearchInput,
    locale: Option<String>,
) -> Result<crate::model::ProductCatalogSearchPage, SearchTransportError> {
    let native = input.clone();
    execute_selected_transport(
        "search",
        selected_transport_path(),
        move || native_server_adapter::fetch_product_catalog(native),
        move || graphql_adapter::fetch_product_catalog(input, locale),
    )
    .await
}
