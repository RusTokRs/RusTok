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
pub fn step_example(kind: &str) -> String {
    let value = match kind {
        "CONDITION" => {
            json!({"field":"payload.status","operator":"eq","value":"paid","stop_on_false":true})
        }
        "WAIT_FOR_SIGNAL" => json!({"signal":"approval.received"}),
        "DELAY" => json!({"delay_ms":1000}),
        "EMIT_EVENT" => json!({"event_type":"workflow.event.emitted"}),
        "HTTP" => json!({"method":"GET","url":"https://example.com/"}),
        "TRANSFORM" => json!({"from":"/payload/name","to":"name"}),
        _ => json!({}),
    };
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".into())
}

fn signal_name(value: &Value) -> bool {
    value.as_str().is_some_and(|name| {
        name.len() <= 128
            && name.split('.').all(|part| {
                part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            })
    })
}

pub struct StepDraft {
    pub id: Option<String>,
    pub position: String,
    pub kind: String,
    pub config: String,
    pub policy: String,
    pub timeout: String,
}

pub fn save_step(
    workflow_id: String,
    draft: StepDraft,
    steps: &[crate::model::Step],
    cron: bool,
) -> Result<Request, String> {
    let StepDraft {
        id,
        position,
        kind,
        config,
        policy,
        timeout,
    } = draft;
    if !TYPES.contains(&kind.as_str())
        || !["STOP", "SKIP", "RETRY"].contains(&policy.as_str())
        || kind == "WAIT_FOR_SIGNAL" && (cron || policy != "STOP")
    {
        return Err("Unsupported step or error policy".into());
    }
    let position = position
        .trim()
        .parse::<i32>()
        .map_err(|_| "Enter a free integer position")?;
    if steps
        .iter()
        .any(|s| Some(s.id.as_str()) != id.as_deref() && s.position == position)
    {
        return Err("Enter a free integer position".into());
    }
    let timeout = if timeout.trim().is_empty() {
        None
    } else {
        Some(
            timeout
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|n| (1..=3_600_000).contains(n))
                .ok_or("Timeout must be 1–3600000 ms")?,
        )
    };
    let config = object(&config)?;
    let bounded = |value: &Value, max: u64| value.as_u64().is_some_and(|n| n <= max);
    let optional_bound = |key: &str, max: u64| config.get(key).is_none_or(|v| bounded(v, max));
    let valid = match kind.as_str() {
        "CONDITION" => {
            let op = config.get("operator").map_or(Some("eq"), Value::as_str);
            config["field"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
                && (matches!(op, Some("exists" | "not_exists"))
                    || matches!(
                        op,
                        Some("eq" | "equals" | "==" | "ne" | "not_equals" | "!=")
                    ) && config.get("value").is_some())
        }
        "WAIT_FOR_SIGNAL" => signal_name(&config["signal"]),
        "DELAY" => match (config.get("delay_ms"), config.get("duration_seconds")) {
            (Some(v), None) => bounded(v, if cron { 60_000 } else { 31_536_000_000 }),
            (None, Some(v)) => bounded(v, if cron { 60 } else { 31_536_000 }),
            _ => false,
        },
        "EMIT_EVENT" => config.get("event_type").is_none_or(signal_name),
        "HTTP" => {
            let method = config
                .get("method")
                .map_or(Some("POST"), Value::as_str)
                .map(str::to_ascii_uppercase);
            config["url"]
                .as_str()
                .is_some_and(|s| s.starts_with("https://") || s.starts_with("http://"))
                && method.as_deref().is_some_and(|m| {
                    ["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&m)
                        && !(m == "GET" && config.get("body").is_some())
                })
                && config
                    .get("timeout_secs")
                    .is_none_or(|v| v.as_u64().is_some_and(|n| (1..=60).contains(&n)))
        }
        "TRANSFORM" => {
            config["from"].as_str().is_some_and(|s| s.starts_with('/'))
                && config["to"].as_str().is_some_and(|s| {
                    !s.is_empty()
                        && s.len() <= 64
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
        }
        _ => false,
    };
    if !valid
        || policy == "RETRY"
            && !(optional_bound("max_retries", 10) && optional_bound("retry_base_ms", 300_000))
    {
        return Err("Invalid step configuration".into());
    }
    let mut input = json!({"stepType":kind,"position":position,"config":config,"onError":policy});
    if let Some(timeout) = timeout {
        input["timeoutMs"] = json!(timeout);
    }
    Ok(match id {
        Some(id) => Request::EditStep(workflow_id, id, input),
        None => Request::Append(workflow_id, input),
    })
}
pub fn object(input: &str) -> Result<Value, String> {
    serde_json::from_str::<Value>(input)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| "Enter a JSON object".to_owned())
}
pub fn trigger_config(previous: &Value, kind: &str, event: &str, cron: &str) -> String {
    let mut config = if previous["type"] == kind && previous.is_object() {
        previous.clone()
    } else {
        json!({"type":kind})
    };
    if kind == "event" {
        config["event_type"] = json!(event.trim());
    }
    if kind == "cron" {
        config["expression"] = json!(cron.trim());
    }
    config.to_string()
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
    fn step_commands_admit_supported_configs_and_reject_occupied_positions() {
        let existing = crate::model::Step {
            id: "existing".into(),
            position: 10,
            step_type: "CONDITION".into(),
            config: json!({"field":"x","value":true}),
            on_error: "STOP".into(),
            timeout_ms: Some(2500),
        };
        let steps = [existing];
        let prepare = |kind: &str, config: String, position: &str, id: Option<String>, cron| {
            save_step(
                "workflow".into(),
                StepDraft {
                    id,
                    position: position.into(),
                    kind: kind.into(),
                    config,
                    policy: "STOP".into(),
                    timeout: "2500".into(),
                },
                &steps,
                cron,
            )
        };
        for kind in TYPES {
            assert!(
                prepare(kind, step_example(kind), "20", None, false).is_ok(),
                "{kind}"
            );
        }
        assert!(prepare("CONDITION", step_example("CONDITION"), "10", None, false).is_err());
        assert!(
            matches!(prepare("CONDITION",step_example("CONDITION"),"5",Some("existing".into()),false),Ok(Request::EditStep(_,_,input)) if input["position"]==5 && input["timeoutMs"]==2500)
        );
        assert!(prepare("DELAY", r#"{"delay_ms":60001}"#.into(), "20", None, true).is_err());
        assert!(
            prepare(
                "WAIT_FOR_SIGNAL",
                step_example("WAIT_FOR_SIGNAL"),
                "20",
                None,
                true
            )
            .is_err()
        );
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
            save_step(
                "id".into(),
                StepDraft {
                    id: None,
                    position: "10".into(),
                    kind: "ACTIVITY".into(),
                    config: "{}".into(),
                    policy: "STOP".into(),
                    timeout: String::new()
                },
                &[],
                false
            )
            .is_err()
        );
        assert!(object("[]").is_err());
        assert!(
            matches!(save(None," x ".into(),"".into(),r#"{"type":"manual"}"#.into(),"".into(),"".into(),None),Ok(Request::Create(input)) if input["name"]=="x")
        );
    }
}
