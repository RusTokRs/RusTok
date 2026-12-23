mod command;
mod navigation;
mod presentation;

use crate::model::{Request, Scenario};
pub use command::workflow_template_create_command;
pub use navigation::automation_admin_nav_view_model;
pub use presentation::{WorkflowTemplateCardViewModel, workflow_template_card_view_model};
use serde_json::{Value, json};
pub const TYPES: &[&str] = &[
    "CONDITION",
    "DELAY",
    "WAIT_FOR_SIGNAL",
    "EMIT_EVENT",
    "HTTP",
    "TRANSFORM",
];
pub fn edit_href(id: &str) -> String {
    format!("/modules/automation?workflow_id={id}")
}
pub fn step_position(scenario: &Scenario) -> Option<i32> {
    scenario
        .steps
        .iter()
        .map(|s| s.position)
        .max()
        .unwrap_or(0)
        .checked_add(10)
}
pub fn append(
    id: String,
    position: Option<i32>,
    kind: String,
    config: String,
    policy: String,
) -> Result<Request, String> {
    let position = position.ok_or("Step position exhausted")?;
    let config = object(&config)?;
    if !TYPES.contains(&kind.as_str()) {
        return Err("Unsupported scenario step".into());
    }
    Ok(Request::Append(
        id,
        json!({"stepType":kind,"position":position,"config":config,"onError":policy}),
    ))
}
pub fn object(input: &str) -> Result<Value, String> {
    serde_json::from_str::<Value>(input)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| "Enter a JSON object".to_owned())
}
pub fn save(
    id: Option<String>,
    name: String,
    description: String,
    trigger: String,
    slug: String,
    secret: String,
) -> Result<Request, String> {
    let name = name.trim();
    let trigger = object(&trigger)?;
    if name.is_empty() {
        return Err("Name required".into());
    }
    let mut input = json!({"name":name,"description":description,"triggerConfig":trigger});
    match trigger["type"].as_str() {
        Some("event")
            if trigger["event_type"]
                .as_str()
                .is_some_and(|v| !v.trim().is_empty()) =>
        {
            ()
        }
        Some("manual" | "cron") => (),
        Some("webhook") if !slug.trim().is_empty() => {
            input["webhookSlug"] = json!(slug.trim());
            if !secret.is_empty() {
                input["webhookSecret"] = json!(secret)
            } else if id.is_none() {
                return Err("Webhook secret required".into());
            }
        }
        _ => return Err("Unsupported or incomplete trigger".into()),
    }
    Ok(match id {
        Some(id) => Request::Update(id, input),
        None => Request::Create(input),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_processes_and_reserved_steps() {
        assert!(
            save(
                None,
                "name".into(),
                "".into(),
                r#"{"type":"process"}"#.into(),
                "".into(),
                "".into()
            )
            .is_err()
        );
        assert!(
            append(
                "id".into(),
                Some(10),
                "ACTIVITY".into(),
                "{}".into(),
                "STOP".into()
            )
            .is_err()
        );
        assert!(object("[]").is_err());
        assert!(
            matches!(save(None," x ".into(),"".into(),r#"{"type":"manual"}"#.into(),"".into(),"".into()),Ok(Request::Create(input)) if input["name"]=="x")
        );
    }
}
