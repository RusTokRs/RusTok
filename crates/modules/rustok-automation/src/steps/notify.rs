use async_trait::async_trait;
use serde_json::Value;
use uuid::Uuid;

use super::{StepContext, StepOutput, WorkflowStep};
use crate::error::{WorkflowError, WorkflowResult};

#[derive(Debug, Clone)]
pub struct NotificationScope {
    pub tenant_id: Uuid,
    pub actor_id: Option<Uuid>,
    pub effect_key: String,
}

/// Abstract interface for sending notifications. The owner must authorize
/// the tenant and recipient and reconcile effects using the supplied key.
/// Implement and register to support email, Telegram, Slack, etc.
#[async_trait]
pub trait NotificationSender: Send + Sync {
    async fn send(
        &self,
        scope: NotificationScope,
        channel: &str,
        recipient: &str,
        subject: &str,
        body: &str,
    ) -> WorkflowResult<()>;
}

/// Notify step — sends a notification via a registered `NotificationSender`.
///
/// Step config format:
/// ```json
/// {
///   "channel": "email",
///   "recipient": "user@example.com",
///   "subject": "Your order is ready",
///   "body": "Hello! Your order {{context.order_id}} has been processed."
/// }
/// ```
pub struct NotifyStep {
    sender: std::sync::Arc<dyn NotificationSender>,
}

impl NotifyStep {
    pub fn new(sender: std::sync::Arc<dyn NotificationSender>) -> Self {
        Self { sender }
    }
}

#[async_trait]
impl WorkflowStep for NotifyStep {
    fn step_type(&self) -> &'static str {
        "notify"
    }

    fn validate_config(&self, config: &Value) -> WorkflowResult<()> {
        parse_config(config).map(|_| ())
    }

    async fn execute(&self, config: &Value, context: StepContext) -> WorkflowResult<StepOutput> {
        let (channel, recipient, subject, body) = parse_config(config)?;
        let tenant = context.tenant_id.filter(|id| !id.is_nil()).ok_or_else(|| {
            WorkflowError::InvalidTriggerConfig("Missing execution tenant".into())
        })?;
        let effect_key = context
            .effect_key
            .as_deref()
            .filter(|key| !key.is_empty())
            .ok_or_else(|| {
                WorkflowError::InvalidStepConfig("Missing execution effect key".into())
            })?;
        self.sender
            .send(
                NotificationScope {
                    tenant_id: tenant,
                    actor_id: context.actor_id,
                    effect_key: effect_key.to_owned(),
                },
                channel,
                recipient,
                subject,
                body,
            )
            .await?;

        Ok(StepOutput::continue_with(
            context,
            serde_json::json!({
                "channel": channel,
                "status": "sent"
            }),
        ))
    }
}

fn parse_config(config: &Value) -> WorkflowResult<(&str, &str, &str, &str)> {
    fn optional<'a>(
        config: &'a Value,
        key: &str,
        default: &'a str,
        max: usize,
    ) -> WorkflowResult<&'a str> {
        let value = match config.get(key) {
            Some(v) => v.as_str(),
            None => Some(default),
        };
        value
            .filter(|s| s.len() <= max)
            .ok_or_else(|| WorkflowError::InvalidStepConfig(format!("notify: invalid {key}")))
    }
    let channel = optional(config, "channel", "email", 64)?;
    let recipient = optional(config, "recipient", "", 512)?;
    let subject = optional(config, "subject", "Workflow notification", 512)?;
    let body = optional(config, "body", "", 65536)?;
    if channel.trim().is_empty() || recipient.trim().is_empty() {
        return Err(WorkflowError::InvalidStepConfig(
            "notify requires channel and recipient".into(),
        ));
    }
    Ok((channel, recipient, subject, body))
}
