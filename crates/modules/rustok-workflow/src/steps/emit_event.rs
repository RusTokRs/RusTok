use async_trait::async_trait;
use rustok_events::WorkflowSignalEvent;
use serde_json::Value;

use super::{StepContext, StepOutput, WorkflowStep};
use crate::error::{WorkflowError, WorkflowResult};

/// Prepares a signal for the engine to publish with the step result.
pub struct EmitEventStep;

pub(crate) fn signal_name(config: &Value) -> WorkflowResult<&str> {
    if !config.is_object() && !config.is_null() {
        return Err(WorkflowError::InvalidStepConfig(
            "emit_event config must be an object".into(),
        ));
    }
    let name = match config.get("event_type") {
        None => "workflow.event.emitted",
        Some(value) => value.as_str().ok_or_else(|| {
            WorkflowError::InvalidStepConfig("emit_event event_type must be a string".into())
        })?,
    };
    WorkflowSignalEvent::validate_signal(name)
        .map_err(|error| WorkflowError::InvalidStepConfig(error.to_string()))?;
    Ok(name)
}

#[async_trait]
impl WorkflowStep for EmitEventStep {
    fn step_type(&self) -> &'static str {
        "emit_event"
    }

    async fn execute(&self, config: &Value, context: StepContext) -> WorkflowResult<StepOutput> {
        Ok(StepOutput::continue_with(
            context,
            serde_json::json!({ "event_type": signal_name(config)? }),
        ))
    }
}
