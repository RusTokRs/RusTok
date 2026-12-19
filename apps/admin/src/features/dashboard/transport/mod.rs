mod native_server_adapter;

use rustok_ui_transport::UiTransportPath;
use serde_json::json;

use crate::features::dashboard::model::{DashboardStatsResponse, RecentActivityResponse};
use crate::shared::api::queries::{DASHBOARD_STATS_QUERY, RECENT_ACTIVITY_QUERY};
use crate::shared::api::request;

fn selected_transport_path(host_path: Option<UiTransportPath>) -> UiTransportPath {
    if let Some(path) = host_path {
        return path;
    }
    if cfg!(all(target_arch = "wasm32", not(feature = "hydrate"))) {
        UiTransportPath::Graphql
    } else {
        UiTransportPath::NativeServer
    }
}

pub async fn fetch_dashboard_stats(
    token: Option<String>,
    tenant_slug: Option<String>,
    host_path: Option<UiTransportPath>,
) -> Result<DashboardStatsResponse, String> {
    match selected_transport_path(host_path) {
        UiTransportPath::NativeServer => native_server_adapter::dashboard_stats_native()
            .await
            .map_err(|_| dashboard_unavailable()),
        UiTransportPath::Graphql => request::<_, DashboardStatsResponse>(
            DASHBOARD_STATS_QUERY,
            json!({}),
            token,
            tenant_slug,
        )
        .await
        .map_err(|_| dashboard_unavailable()),
    }
}

pub async fn fetch_recent_activity(
    token: Option<String>,
    tenant_slug: Option<String>,
    limit: i64,
    host_path: Option<UiTransportPath>,
) -> Result<RecentActivityResponse, String> {
    match selected_transport_path(host_path) {
        UiTransportPath::NativeServer => native_server_adapter::recent_activity_native(limit)
            .await
            .map_err(|_| dashboard_unavailable()),
        UiTransportPath::Graphql => request::<_, RecentActivityResponse>(
            RECENT_ACTIVITY_QUERY,
            json!({ "limit": limit }),
            token,
            tenant_slug,
        )
        .await
        .map_err(|_| dashboard_unavailable()),
    }
}

fn dashboard_unavailable() -> String {
    tracing::warn!("admin dashboard read failed");
    "Dashboard read failed".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_host_transport_takes_precedence_over_build_profile() {
        assert_eq!(
            selected_transport_path(Some(UiTransportPath::Graphql)),
            UiTransportPath::Graphql
        );
        assert_eq!(
            selected_transport_path(Some(UiTransportPath::NativeServer)),
            UiTransportPath::NativeServer
        );
    }
}
