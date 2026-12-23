use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WorkflowStatus {
    Draft,
    Active,
    Paused,
    Archived,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkflowSummary {
    pub id: String,
    #[serde(rename = "tenantId")]
    pub tenant_id: String,
    pub name: String,
    pub status: WorkflowStatus,
    #[serde(rename = "failureCount")]
    pub failure_count: i32,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum JournalRequest {
    Inspect(String),
    Wait(String),
    Cancel(String),
    CloseInterrupted {
        execution_id: String,
        evidence: String,
        prior_worker_fenced: bool,
    },
    Signal {
        execution_id: String,
        step_id: String,
        signal: String,
        payload: serde_json::Value,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Journal {
    pub workflow: Option<Definition>,
    pub workflow_executions: Vec<Execution>,
    pub workflow_versions: Vec<Version>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Definition {
    pub name: String,
    pub steps: Vec<Step>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub position: i32,
    pub step_type: String,
    pub on_error: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub version: i32,
    pub created_at: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Execution {
    pub id: String,
    pub status: String,
    pub started_at: String,
    pub error: Option<String>,
    pub step_executions: Vec<StepLog>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepLog {
    pub step_id: String,
    pub status: String,
    pub error: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PendingWait {
    pub step_id: String,
    pub signal: Option<String>,
    pub wake_at: Option<String>,
}

impl std::fmt::Debug for JournalRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JournalRequest(redacted)")
    }
}
