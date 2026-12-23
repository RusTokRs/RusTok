mod graphql_adapter;
mod native_server_adapter;
use crate::model::{Request, Scenario, Screen, Summary};
use rustok_ui_transport::{UiTransportPath, execute_selected_transport};
use serde_json::Value;
pub type Scope = (Option<String>, Option<String>);

async fn request(scope: Scope, operation: Request) -> Result<Value, String> {
    let token = scope.0.ok_or("Sign in to manage scenarios")?;
    let slug = scope.1.ok_or("Tenant required")?;
    let actor = rustok_auth_ui::ui::leptos::storage::load_user()
        .ok()
        .map(|u| u.id);
    let native = (actor, slug.clone(), operation.clone());
    let path = if cfg!(any(feature = "ssr", feature = "hydrate")) {
        leptos::prelude::use_context::<UiTransportPath>().unwrap_or(UiTransportPath::NativeServer)
    } else {
        UiTransportPath::Graphql
    };
    execute_selected_transport(
        "automation_admin",
        path,
        move || native_server_adapter::scenarios(native.0, native.1, native.2),
        move || graphql_adapter::request(token, slug, operation),
    )
    .await
    .map_err(|_| "Automation request failed".to_string())
}

fn decode<T: serde::de::DeserializeOwned>(data: &Value, key: &str) -> Result<T, String> {
    let value = data.get(key).ok_or("Missing response field")?;
    serde_json::from_value(value.clone()).map_err(|_| "Invalid response".into())
}

pub async fn screen(
    scope: Scope,
    templates: bool,
    id: Option<String>,
    new: bool,
) -> Result<Screen, String> {
    if templates {
        let data = request(scope, Request::Templates).await?;
        return Ok(Screen::Templates(decode(&data, "workflowTemplates")?));
    }
    if let Some(id) = id {
        let data = request(scope, Request::Detail(id)).await?;
        let scenario = decode::<Option<Scenario>>(&data, "workflow")?
            .filter(|w| w.trigger_config["type"] != "process")
            .ok_or("Scenario not found")?;
        return Ok(Screen::Editor(
            Some(scenario),
            decode(&data, "workflowVersions")?,
        ));
    }
    if new {
        return Ok(Screen::Editor(None, vec![]));
    }
    let data = request(scope, Request::List).await?;
    let mut rows: Vec<Summary> = decode(&data, "workflows")?;
    rows.retain(|row| !row.is_process);
    Ok(Screen::List(rows))
}

pub enum SubmitResult {
    Created(String),
    Execution(String),
    Accepted,
}

pub async fn submit(scope: Scope, op: Request) -> Result<SubmitResult, String> {
    let response = request(scope, op).await?;
    if let Some(id) = response["created"].as_str().filter(|id| !id.is_empty()) {
        return Ok(SubmitResult::Created(id.to_owned()));
    }
    if let Some(id) = response["execution"].as_str().filter(|id| !id.is_empty()) {
        return Ok(SubmitResult::Execution(id.to_owned()));
    }
    if response["accepted"] == true || response["step"].as_str().is_some_and(|id| !id.is_empty()) {
        return Ok(SubmitResult::Accepted);
    }
    Err("Action was not confirmed".into())
}
