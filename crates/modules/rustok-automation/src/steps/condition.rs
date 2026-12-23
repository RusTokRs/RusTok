use async_trait::async_trait;
use serde_json::Value;
use tracing::debug;

use super::{StepContext, StepOutput, WorkflowStep};
use crate::error::{WorkflowError, WorkflowResult};

/// Condition step — evaluates a simple equality condition against the context.
///
/// Config format:
/// ```json
/// {
///   "field": "event.status",
///   "operator": "eq",
///   "value": "paid",
///   "stop_on_false": true
/// }
/// ```
///
/// Supported operators: "eq", "ne", "exists", "not_exists"
pub struct ConditionStep;

#[async_trait]
impl WorkflowStep for ConditionStep {
    fn step_type(&self) -> &'static str {
        "condition"
    }

    fn validate_config(&self, config: &Value) -> WorkflowResult<()> {
        parse_config(config).map(|_| ())
    }

    async fn execute(&self, config: &Value, context: StepContext) -> WorkflowResult<StepOutput> {
        let (field, operator, stop_on_false) = parse_config(config)?;
        let actual = resolve_field(field, &context.data);

        let result = match operator {
            "eq" | "equals" | "==" => {
                let expected = config.get("value").ok_or_else(|| {
                    WorkflowError::InvalidStepConfig("condition: equality requires value".into())
                })?;
                actual.is_some_and(|actual| actual == expected)
            }
            "ne" | "not_equals" | "!=" => {
                let expected = config.get("value").ok_or_else(|| {
                    WorkflowError::InvalidStepConfig("condition: inequality requires value".into())
                })?;
                actual.is_some_and(|actual| actual != expected)
            }
            "exists" => actual.is_some(),
            "not_exists" => actual.is_none(),
            _ => {
                return Err(WorkflowError::InvalidStepConfig(
                    "condition: unknown operator".into(),
                ));
            }
        };

        debug!(
            field = field,
            operator = operator,
            result = result,
            "Condition evaluated"
        );

        let output = serde_json::json!({ "field": field, "result": result });

        if result || !stop_on_false {
            Ok(StepOutput::continue_with(context, output))
        } else {
            Ok(StepOutput::stop_with(context, output))
        }
    }
}

fn parse_config(config: &Value) -> WorkflowResult<(&str, &str, bool)> {
    let field = config
        .get("field")
        .and_then(Value::as_str)
        .filter(|field| !field.trim().is_empty() && field.len() <= 512)
        .ok_or_else(|| {
            WorkflowError::InvalidStepConfig("condition requires a bounded field path".into())
        })?;

    let operator = match config.get("operator") {
        None => "eq",
        Some(value) => value.as_str().ok_or_else(|| {
            WorkflowError::InvalidStepConfig("condition: operator must be a string".into())
        })?,
    };
    let explicit = config
        .get("stop_on_false")
        .map(|value| {
            value.as_bool().ok_or_else(|| {
                WorkflowError::InvalidStepConfig("condition: stop_on_false must be boolean".into())
            })
        })
        .transpose()?;
    let legacy = config
        .get("on_false")
        .map(|value| match value.as_str() {
            Some(value) if value.eq_ignore_ascii_case("stop") => Ok(true),
            Some(value) if value.eq_ignore_ascii_case("continue") => Ok(false),
            _ => Err(WorkflowError::InvalidStepConfig(
                "condition: on_false must be stop or continue".into(),
            )),
        })
        .transpose()?;
    if matches!((explicit, legacy), (Some(a), Some(b)) if a != b) {
        return Err(WorkflowError::InvalidStepConfig(
            "condition: conflicting false policies".into(),
        ));
    }
    let stop_on_false = explicit.or(legacy).unwrap_or(true);
    match operator {
        "eq" | "equals" | "==" if config.get("value").is_none() => {
            return Err(WorkflowError::InvalidStepConfig(
                "condition: equality requires value".into(),
            ));
        }
        "ne" | "not_equals" | "!=" if config.get("value").is_none() => {
            return Err(WorkflowError::InvalidStepConfig(
                "condition: inequality requires value".into(),
            ));
        }
        "eq" | "equals" | "==" | "ne" | "not_equals" | "!=" | "exists" | "not_exists" => (),
        _ => {
            return Err(WorkflowError::InvalidStepConfig(
                "condition: unknown operator".into(),
            ));
        }
    }
    Ok((field, operator, stop_on_false))
}

/// Resolves a dot-notation path like "event.status" against a JSON value.
fn resolve_field<'a>(path: &str, data: &'a Value) -> Option<&'a Value> {
    path.split('.')
        .try_fold(data, |current, key| match current {
            Value::Array(items) => key.parse::<usize>().ok().and_then(|index| items.get(index)),
            _ => current.get(key),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn test_condition_equals_aliases() {
        let step = ConditionStep;
        let context = StepContext::new(json!({
            "webhook": {
                "payload": {
                    "event": "contact.updated"
                }
            }
        }));

        for op in ["eq", "equals", "=="] {
            let config = json!({
                "field": "webhook.payload.event",
                "operator": op,
                "value": "contact.updated",
                "on_false": "stop"
            });
            let out = step.execute(&config, context.clone()).await.unwrap();
            assert!(out.should_continue);
            assert_eq!(out.data["result"], true);
        }
    }

    #[tokio::test]
    async fn test_condition_stop_on_false() {
        let step = ConditionStep;
        let context = StepContext::new(json!({ "status": "pending" }));

        let config = json!({
            "field": "status",
            "operator": "eq",
            "value": "completed",
            "stop_on_false": true
        });
        let out = step.execute(&config, context.clone()).await.unwrap();
        assert!(!out.should_continue);
        assert_eq!(out.data["result"], false);

        // With on_false: "stop"
        let config_alt = json!({
            "field": "status",
            "operator": "eq",
            "value": "completed",
            "on_false": "stop"
        });
        let out_alt = step.execute(&config_alt, context.clone()).await.unwrap();
        assert!(!out_alt.should_continue);

        // When stop_on_false is false, execution continues even if condition is false
        let config_continue = json!({
            "field": "status",
            "operator": "eq",
            "value": "completed",
            "stop_on_false": false
        });
        let out_continue = step.execute(&config_continue, context).await.unwrap();
        assert!(out_continue.should_continue);
    }

    #[tokio::test]
    async fn test_condition_exists_and_not_exists() {
        let step = ConditionStep;
        let context = StepContext::new(json!({ "user": { "id": "123" } }));

        let config_exists = json!({
            "field": "user.id",
            "operator": "exists"
        });
        let out = step.execute(&config_exists, context.clone()).await.unwrap();
        assert!(out.should_continue);
        assert_eq!(out.data["result"], true);

        let config_not_exists = json!({
            "field": "user.missing",
            "operator": "not_exists"
        });
        let out = step.execute(&config_not_exists, context).await.unwrap();
        assert!(out.should_continue);
        assert_eq!(out.data["result"], true);
    }

    #[tokio::test]
    async fn comparison_cannot_turn_missing_operands_into_approval() {
        let step = ConditionStep;
        let context = StepContext::new(json!({"array":[{"accepted":true}], "present":null}));
        for operator in ["eq", "ne"] {
            assert!(
                step.execute(
                    &json!({"field":"absent","operator":operator}),
                    context.clone()
                )
                .await
                .is_err()
            );
            let output = step
                .execute(
                    &json!({"field":"absent","operator":operator,"value":null}),
                    context.clone(),
                )
                .await
                .unwrap();
            assert!(!output.should_continue);
        }
        assert!(
            step.execute(
                &json!({"field":"present","operator":"eq","value":null}),
                context.clone()
            )
            .await
            .unwrap()
            .should_continue
        );
        assert!(
            step.execute(
                &json!({"field":"array.0.accepted","operator":"eq","value":true}),
                context.clone()
            )
            .await
            .unwrap()
            .should_continue
        );
        for malformed in [
            json!({"field":"","operator":"exists"}),
            json!({"field":"present","operator":false}),
            json!({"field":"present","operator":"exists","on_false":"unexpected"}),
            json!({"field":"present","operator":"exists","stop_on_false":true,"on_false":"continue"}),
        ] {
            assert!(step.execute(&malformed, context.clone()).await.is_err());
        }
    }

    #[tokio::test]
    async fn test_condition_unknown_operator() {
        let step = ConditionStep;
        let context = StepContext::default();
        let config = json!({
            "field": "foo",
            "operator": "unknown_op"
        });
        let err = step.execute(&config, context).await.unwrap_err();
        assert!(matches!(err, WorkflowError::InvalidStepConfig(_)));
    }
}
