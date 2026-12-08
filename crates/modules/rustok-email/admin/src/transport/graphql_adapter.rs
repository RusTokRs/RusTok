use rustok_graphql::{GraphqlRequest, execute, graphql_url};
use serde::Deserialize;
use serde_json::json;

use crate::model::SettingsSnapshot;

use super::RequestScope;

const READ: &str =
    "query EmailAdminSettings { platformSettings(category: \"email\") { settings schemaVersion } }";
const WRITE: &str = "mutation WriteEmailAdminSettings($input: UpdatePlatformSettingsInput!) { updatePlatformSettings(input: $input) { success settings schemaVersion } }";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadResponse {
    platform_settings: SettingsSnapshot,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteResponse {
    update_platform_settings: WritePayload,
}

#[derive(Deserialize)]
struct WritePayload {
    success: bool,
    #[serde(flatten)]
    snapshot: SettingsSnapshot,
}

pub(super) async fn read(scope: RequestScope) -> Result<SettingsSnapshot, String> {
    let data: ReadResponse = execute(
        &graphql_url(),
        GraphqlRequest::new(READ, None::<()>),
        scope.token,
        scope.tenant,
        scope.locale,
    )
    .await
    .map_err(|error| error.to_string())?;
    Ok(data.platform_settings)
}

pub(super) async fn write(
    scope: RequestScope,
    settings: String,
    revision: i32,
) -> Result<SettingsSnapshot, String> {
    let data: WriteResponse = execute(
        &graphql_url(),
        GraphqlRequest::new(
            WRITE,
            Some(json!({"input": {
                "category": "email", "settings": settings, "expectedSchemaVersion": revision
            }})),
        ),
        scope.token,
        scope.tenant,
        scope.locale,
    )
    .await
    .map_err(|error| error.to_string())?;
    let payload = data.update_platform_settings;
    if !payload.success {
        return Err("Email settings were not saved".into());
    }
    Ok(payload.snapshot)
}
