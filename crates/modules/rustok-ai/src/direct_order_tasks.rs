#![cfg(feature = "server")]

use async_trait::async_trait;
use chrono::Utc;
use serde_json::json;
use std::time::Duration;
use uuid::Uuid;

use crate::direct::{
    DirectExecutionRequest, DirectExecutionResult, DirectExplanationRequest, DirectTaskHandler,
    direct_operator_port_context, explain_result, generate_order_analytics,
    generate_order_ops_assistant,
};
use crate::model::{AiOrderAnalyticsTaskInput, AiOrderOpsAssistantTaskInput};
use crate::model::{DirectExecutionTarget, ToolTrace};
use crate::service::{AiHostRuntime, AiOperatorContext};
use crate::{AiError, AiResult};
use rustok_ai_order::{
    ORDER_ANALYTICS_TASK_SLUG, ORDER_OPS_ASSISTANT_TASK_SLUG, order_ai_vertical,
};

const ORDER_STATUS_PORT_DEADLINE: Duration = Duration::from_secs(3);

/// The snapshots are ephemeral provider input. Persist only the outcome.
struct OrderEvidence {
    snapshots: Vec<crate::order_status_reader::AiOrderStatusSnapshot>,
    errors: Vec<serde_json::Value>,
}

impl OrderEvidence {
    fn unavailable(error: serde_json::Value) -> Self {
        Self {
            snapshots: Vec::new(),
            errors: vec![error],
        }
    }

    fn diagnostics(&self) -> serde_json::Value {
        json!({
            "source": if !self.errors.is_empty() { "degraded" } else if self.snapshots.is_empty() { "not_requested" } else { "owner_port" },
            "snapshot_count": self.snapshots.len(),
            "errors": self.errors,
            "deadline_ms": ORDER_STATUS_PORT_DEADLINE.as_millis() as u64,
        })
    }

    fn provider_input(&self) -> AiResult<serde_json::Value> {
        let mut input = self.diagnostics();
        input["snapshots"] = serde_json::to_value(&self.snapshots).map_err(AiError::Json)?;
        Ok(input)
    }
}

async fn order_status_context(
    runtime: &AiHostRuntime,
    operator: &AiOperatorContext,
    locale: &str,
    task_slug: &str,
    order_ids: &[Uuid],
) -> OrderEvidence {
    if order_ids.is_empty() {
        return OrderEvidence {
            snapshots: Vec::new(),
            errors: Vec::new(),
        };
    }
    let Some(port) = runtime.order_status_port() else {
        return OrderEvidence::unavailable(json!({
            "kind": "unavailable", "code": "ai_order.status_port_unavailable", "retryable": true,
        }));
    };
    // One budget for the complete batch. Never forward a partial result after
    // revocation, a mismatched owner response or a later timeout.
    let deadline = tokio::time::Instant::now() + ORDER_STATUS_PORT_DEADLINE;
    let mut seen = std::collections::HashSet::new();
    let mut snapshots = Vec::new();
    for &order_id in order_ids {
        if !seen.insert(order_id) {
            continue;
        }
        let remaining = if snapshots.is_empty() {
            ORDER_STATUS_PORT_DEADLINE
        } else {
            deadline.saturating_duration_since(tokio::time::Instant::now())
        };
        let expired = || {
            OrderEvidence::unavailable(json!({
                "kind": "deadline_exceeded", "code": "ai_order.status_port_deadline_exceeded",
                "retryable": true,
            }))
        };
        if remaining.is_zero() {
            return expired();
        }
        let context = direct_operator_port_context(operator, locale, task_slug, remaining);
        match tokio::time::timeout_at(
            deadline,
            port.read_order_status(context, &operator.permissions, order_id),
        )
        .await
        {
            Err(_) => return expired(),
            Ok(Ok(snapshot)) if snapshot.order_id == order_id => snapshots.push(snapshot),
            Ok(Ok(_)) => {
                return OrderEvidence::unavailable(json!({
                    "kind": "invalid_response", "code": "ai_order.status_mismatch", "retryable": false,
                }));
            }
            Ok(Err(error)) => {
                return OrderEvidence::unavailable(json!({
                    "kind": error.kind, "code": "ai_order.status_unavailable", "retryable": error.retryable,
                }));
            }
        }
    }
    OrderEvidence {
        snapshots,
        errors: vec![],
    }
}

pub struct OrderAnalyticsHandler;
pub struct OrderOpsAssistantHandler;

#[async_trait]
impl DirectTaskHandler for OrderAnalyticsHandler {
    fn task_slug(&self) -> &'static str {
        ORDER_ANALYTICS_TASK_SLUG
    }
    async fn execute(
        &self,
        runtime: &AiHostRuntime,
        operator: &AiOperatorContext,
        request: DirectExecutionRequest,
    ) -> AiResult<DirectExecutionResult> {
        let input: AiOrderAnalyticsTaskInput =
            serde_json::from_value(request.task_input_json.clone()).map_err(AiError::Json)?;
        if input.order_ids.len() > 100 || input.order_ids.iter().any(Uuid::is_nil) {
            return Err(AiError::Validation(
                "Order analytics accepts up to 100 non-nil order IDs".into(),
            ));
        }
        let vertical = order_ai_vertical(self.task_slug()).ok_or_else(|| {
            AiError::Runtime(format!(
                "order analytics descriptor not registered for task `{ORDER_ANALYTICS_TASK_SLUG}`"
            ))
        })?;
        let status_context = order_status_context(
            runtime,
            operator,
            request.resolved_locale.as_str(),
            ORDER_ANALYTICS_TASK_SLUG,
            &input.order_ids,
        )
        .await;
        let started = std::time::Instant::now();
        let generated = generate_order_analytics(
            &request.provider,
            &request.provider_config,
            request.system_prompt.as_deref(),
            request.resolved_locale.as_str(),
            &input,
            status_context.provider_input()?,
        )
        .await?;
        let operation_payload = serde_json::to_value(&generated).map_err(AiError::Json)?;
        let summary = "Prepared order analytics summary with findings and risk flags.".to_string();
        let trace = ToolTrace {
            tool_name: vertical.tool_name.to_string(),
            input_payload: json!({"requested_count": input.order_ids.len()}),
            output_payload: Some(status_context.diagnostics()),
            status: "completed".to_string(),
            duration_ms: started.elapsed().as_millis() as i64,
            sensitive: vertical.sensitive,
            error_message: None,
            created_at: Utc::now(),
        };
        let explanation = explain_result(DirectExplanationRequest {
            provider: &request.provider,
            provider_config: &request.provider_config,
            system_prompt: request.system_prompt.as_deref(),
            locale: request.resolved_locale.as_str(),
            assistant_prompt: input.assistant_prompt.as_deref(),
            summary: &summary,
            payload: &operation_payload,
            stream_emitter: request.stream_emitter.clone(),
        })
        .await;
        Ok(DirectExecutionResult {
            execution_target: DirectExecutionTarget::Orders,
            appended_messages: vec![explanation],
            traces: vec![trace],
            metadata: json!({
                "direct_task": request.task_slug,
                "requested_locale": request.requested_locale,
                "resolved_locale": request.resolved_locale,
                "order_analytics": operation_payload,
                "order_status_context": status_context.diagnostics(),
                "review_required": vertical.execution_policy.review_required,
                "persistence": vertical.execution_policy.persistence,
            }),
        })
    }
}

#[async_trait]
impl DirectTaskHandler for OrderOpsAssistantHandler {
    fn task_slug(&self) -> &'static str {
        ORDER_OPS_ASSISTANT_TASK_SLUG
    }
    async fn execute(
        &self,
        runtime: &AiHostRuntime,
        operator: &AiOperatorContext,
        request: DirectExecutionRequest,
    ) -> AiResult<DirectExecutionResult> {
        let input: AiOrderOpsAssistantTaskInput =
            serde_json::from_value(request.task_input_json.clone()).map_err(AiError::Json)?;
        if input.order_id.is_nil() {
            return Err(AiError::Validation(
                "Order assistance requires a non-nil order ID".into(),
            ));
        }
        let vertical = order_ai_vertical(self.task_slug())
            .ok_or_else(|| {
                AiError::Runtime(format!(
                    "order operations descriptor not registered for task `{ORDER_OPS_ASSISTANT_TASK_SLUG}`"
                ))
            })?;
        let status_context = order_status_context(
            runtime,
            operator,
            request.resolved_locale.as_str(),
            ORDER_OPS_ASSISTANT_TASK_SLUG,
            &[input.order_id],
        )
        .await;
        let started = std::time::Instant::now();
        let mut generated = generate_order_ops_assistant(
            &request.provider,
            &request.provider_config,
            request.system_prompt.as_deref(),
            request.resolved_locale.as_str(),
            &input,
            status_context.provider_input()?,
        )
        .await?;
        // The provider cannot waive the owner-defined review policy.
        generated.requires_human = vertical.execution_policy.review_required;
        let operation_payload = serde_json::to_value(&generated).map_err(AiError::Json)?;
        let summary = format!(
            "Prepared order operation suggestion: {}.",
            generated.recommended_action
        );
        let trace = ToolTrace {
            tool_name: vertical.tool_name.to_string(),
            input_payload: json!({"requested_count": 1}),
            output_payload: Some(status_context.diagnostics()),
            status: "completed".to_string(),
            duration_ms: started.elapsed().as_millis() as i64,
            sensitive: vertical.sensitive,
            error_message: None,
            created_at: Utc::now(),
        };
        let explanation = explain_result(DirectExplanationRequest {
            provider: &request.provider,
            provider_config: &request.provider_config,
            system_prompt: request.system_prompt.as_deref(),
            locale: request.resolved_locale.as_str(),
            assistant_prompt: input.assistant_prompt.as_deref(),
            summary: &summary,
            payload: &operation_payload,
            stream_emitter: request.stream_emitter.clone(),
        })
        .await;
        Ok(DirectExecutionResult {
            execution_target: DirectExecutionTarget::Orders,
            appended_messages: vec![explanation],
            traces: vec![trace],
            metadata: json!({
                "direct_task": request.task_slug,
                "requested_locale": request.requested_locale,
                "resolved_locale": request.resolved_locale,
                "order_ops_assistant": operation_payload,
                "order_status_context": status_context.diagnostics(),
                "review_required": vertical.execution_policy.review_required,
                "persistence": vertical.execution_policy.persistence,
            }),
        })
    }
}
