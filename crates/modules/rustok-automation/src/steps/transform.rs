use async_trait::async_trait;
use rustok_workflow_ports::{StepContext, StepOutput, WorkflowError, WorkflowResult, WorkflowStep};
use serde_json::{Value, json};

/// Copy one JSON value into a named context field. No expression evaluation.
pub struct TransformStep;

#[async_trait]
impl WorkflowStep for TransformStep {
    fn step_type(&self) -> &'static str {
        "transform"
    }

    async fn execute(
        &self,
        config: &Value,
        mut context: StepContext,
    ) -> WorkflowResult<StepOutput> {
        let from = config["from"]
            .as_str()
            .filter(|p| p.starts_with('/') && p.len() <= 512)
            .ok_or_else(|| {
                WorkflowError::InvalidStepConfig("transform requires a JSON pointer in from".into())
            })?;
        let to = config["to"]
            .as_str()
            .filter(|k| {
                !k.is_empty()
                    && k.len() <= 64
                    && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
            .ok_or_else(|| {
                WorkflowError::InvalidStepConfig("transform requires a target field".into())
            })?;
        if context.get(to).is_some() || !context.data.is_object() {
            return Err(WorkflowError::InvalidStepConfig(
                "transform requires a new context field".into(),
            ));
        }
        let value = context.data.pointer(from).cloned().ok_or_else(|| {
            WorkflowError::InvalidStepConfig("transform source is missing".into())
        })?;
        context.set(to, value);
        Ok(StepOutput::continue_with(context, json!({"field":to})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn copies_typed_data_and_refuses_overwrite_or_missing_sources() {
        let input = StepContext::new(json!({"payload":{"count":42}}));
        let cfg = json!({"from":"/payload/count","to":"count"});
        let output = TransformStep.execute(&cfg, input.clone()).await.unwrap();
        assert_eq!(output.context.data["count"], 42);
        assert!(TransformStep.execute(&cfg, output.context).await.is_err());
        assert!(
            TransformStep
                .execute(&json!({"from":"/missing","to":"x"}), input)
                .await
                .is_err()
        );
    }
}
