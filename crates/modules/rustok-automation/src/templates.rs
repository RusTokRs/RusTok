//! Drafts contain only bound operations and no credentials.
use rustok_workflow_ports::ScenarioStep;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub struct WorkflowTemplate {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub category: &'static str,
    pub trigger_config: Value,
    pub steps: Vec<ScenarioStep>,
}

pub static BUILTIN_TEMPLATES: LazyLock<Vec<WorkflowTemplate>> = LazyLock::new(|| {
    vec![
        WorkflowTemplate {
            id: "manual-approval",
            name: "Route approved requests",
            description: "Emit a signal when the manual payload contains approved set to true.",
            category: "operations",
            trigger_config: json!({"type":"manual"}),
            steps: vec![
                ScenarioStep {
                    kind: "condition",
                    config: json!({"field":"payload.approved","operator":"eq","value":true}),
                },
                ScenarioStep {
                    kind: "emit_event",
                    config: json!({"event_type":"automation.request.approved"}),
                },
            ],
        },
        WorkflowTemplate {
            id: "daily-signal",
            name: "Daily signal",
            description: "Emit automation.daily at 09:00 UTC each day.",
            category: "operations",
            trigger_config: json!({"type":"cron","expression":"0 0 9 * * * *"}),
            steps: vec![ScenarioStep {
                kind: "emit_event",
                config: json!({"event_type":"automation.daily"}),
            }],
        },
    ]
});
