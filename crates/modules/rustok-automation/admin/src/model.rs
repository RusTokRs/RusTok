use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowTemplateDto {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    #[serde(rename = "triggerConfig")]
    pub trigger_config: serde_json::Value,
}

use serde_json::Value;

#[derive(Clone, Serialize, Deserialize)]
pub enum Request {
    List,
    Templates,
    Detail(String),
    Instantiate { template_id: String, name: String },
    Create(Value),
    Update(String, Value),
    Append(String, Value),
    EditStep(String, String, Value),
    Remove(String, String),
    Restore(String, i32),
    Run(String, Value),
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AutomationRequest(redacted)")
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Screen {
    List(Vec<Summary>),
    Templates(Vec<WorkflowTemplateDto>),
    Editor(Option<Scenario>, Vec<Version>),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: String,
    pub name: String,
    pub status: String,
    pub is_process: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scenario {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub status: String,
    pub trigger_config: Value,
    pub webhook_slug: Option<String>,
    pub steps: Vec<Step>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub id: String,
    pub position: i32,
    pub step_type: String,
    pub config: Value,
    pub on_error: String,
    pub timeout_ms: Option<i64>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub version: i32,
    pub created_at: String,
}
