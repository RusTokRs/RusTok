use rustok_graphql::{GraphqlRequest, execute, graphql_url};
use serde::Deserialize;

use crate::model::SettingsSnapshot;

use super::RequestScope;

const READ: &str = r#"
query EmailAdminSettings {
  emailAdminSettings {
    schemaVersion
    settings {
      enabled
      provider
      from
      resetBaseUrl
      smtp { host port username }
    }
  }
}
"#;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadResponse {
    email_admin_settings: SettingsSnapshot,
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
    Ok(data.email_admin_settings)
}
