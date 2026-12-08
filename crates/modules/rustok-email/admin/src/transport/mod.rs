mod graphql_adapter;
mod native_server_adapter;

use crate::model::SettingsSnapshot;
use rustok_ui_transport::UiTransportPath;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestScope {
    pub actor: Option<String>,
    pub token: Option<String>,
    pub tenant: Option<String>,
    pub locale: Option<String>,
}

pub fn selected_path(path: Option<UiTransportPath>) -> UiTransportPath {
    path.unwrap_or(
        if cfg!(all(target_arch = "wasm32", not(feature = "hydrate"))) {
            UiTransportPath::Graphql
        } else {
            UiTransportPath::NativeServer
        },
    )
}

pub async fn read(path: UiTransportPath, scope: RequestScope) -> Result<SettingsSnapshot, String> {
    match path {
        UiTransportPath::NativeServer => {
            let (tenant, actor) = native_identity(scope)?;
            native_server_adapter::email_settings_native(tenant, actor)
                .await
                .map_err(|error| error.to_string())
        }
        UiTransportPath::Graphql => graphql_adapter::read(scope).await,
    }
}

pub async fn write(
    path: UiTransportPath,
    scope: RequestScope,
    settings: String,
    revision: i32,
) -> Result<SettingsSnapshot, String> {
    match path {
        UiTransportPath::NativeServer => {
            let (tenant, actor) = native_identity(scope)?;
            native_server_adapter::save_email_settings_native(tenant, actor, settings, revision)
                .await
                .map_err(|error| error.to_string())
        }
        UiTransportPath::Graphql => graphql_adapter::write(scope, settings, revision).await,
    }
}

fn native_identity(scope: RequestScope) -> Result<(String, String), String> {
    scope
        .tenant
        .zip(scope.actor)
        .ok_or_else(|| "Email admin authentication required".to_owned())
}
