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
    previous_slug: Option<&str>,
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
        Some("manual") => (),
        Some("cron")
            if trigger["expression"]
                .as_str()
                .is_some_and(|v| !v.trim().is_empty()) =>
        {
            ()
        }
        Some("webhook") if !slug.trim().is_empty() => {
            let slug = slug.trim();
            if secret.is_empty() {
                if previous_slug != Some(slug) {
                    return Err("A new webhook binding requires a secret".into());
                }
            } else if !(32..=128).contains(&secret.len()) {
                return Err("Webhook secret must contain 32–128 bytes".into());
            } else {
                input["webhookSecret"] = json!(secret);
            }
            input["webhookSlug"] = json!(slug);
        }
        _ => return Err("Unsupported or incomplete trigger".into()),
    }
    // A single-trigger editor must not leave the old signed ingress active
    // when the administrator chooses another trigger.
    if input["triggerConfig"]["type"] != "webhook" && previous_slug.is_some() {
        input["webhookSlug"] = json!("");
        input["webhookSecret"] = json!("");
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
    fn webhook_edits_preserve_rotate_and_revoke_explicitly() {
        let save_binding = |trigger: &str, slug: &str, secret: &str, previous| {
            save(
                Some("id".into()),
                "Name".into(),
                String::new(),
                trigger.into(),
                slug.into(),
                secret.into(),
                previous,
            )
        };
        let webhook = r#"{"type":"webhook"}"#;
        assert!(save_binding(webhook, "new", "", Some("old")).is_err());
        assert!(save_binding(webhook, "old", "short", Some("old")).is_err());
        assert!(
            matches!(save_binding(webhook, "old", "", Some("old")), Ok(Request::Update(_, input)) if input.get("webhookSecret").is_none())
        );
        assert!(
            matches!(save_binding(webhook, "new", &"x".repeat(32), Some("old")), Ok(Request::Update(_, input)) if input["webhookSlug"] == "new" && input["webhookSecret"] == "x".repeat(32))
        );
        assert!(
            matches!(save_binding(r#"{"type":"manual"}"#, "old", "", Some("old")), Ok(Request::Update(_, input)) if input["webhookSlug"] == "" && input["webhookSecret"] == "")
        );
        assert!(save_binding(r#"{"type":"cron"}"#, "", "", None).is_err());
    }

    #[test]
    fn rejects_processes_and_reserved_steps() {
        assert!(
            save(
                None,
                "name".into(),
                "".into(),
                r#"{"type":"process"}"#.into(),
                "".into(),
                "".into(),
                None,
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
            matches!(save(None," x ".into(),"".into(),r#"{"type":"manual"}"#.into(),"".into(),"".into(),None),Ok(Request::Create(input)) if input["name"]=="x")
        );
    }
}
