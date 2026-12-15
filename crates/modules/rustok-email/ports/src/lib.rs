//! Public transport-neutral contract for `email.delivery`.

use std::fmt;

use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use serde::{Deserialize, Serialize};

/// Require shared write semantics for transactional email delivery calls.
pub fn require_email_delivery_policy(context: &PortContext) -> Result<(), PortError> {
    if context.tenant_id.trim().is_empty() {
        return Err(PortError::validation(
            "email.tenant_id_empty",
            "email delivery port calls require a non-empty tenant id",
        ));
    }
    context
        .require_policy(PortCallPolicy::write())
        .map_err(|error| match error.kind {
            PortErrorKind::Timeout => PortError::timeout(
                "email.deadline_required",
                "email delivery port calls require deadline semantics",
            ),
            PortErrorKind::Validation => PortError::validation(
                "email.idempotency_required",
                "email delivery port calls require an idempotency key",
            ),
            _ => error,
        })
}

/// Transport-neutral transactional delivery request owned by the email module.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct EmailDeliveryRequest {
    pub template_id: String,
    pub locale: String,
    pub to: String,
    pub vars: serde_json::Value,
}

impl fmt::Debug for EmailDeliveryRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EmailDeliveryRequest")
            .field("template_id", &self.template_id)
            .field("locale", &self.locale)
            .field("to", &"<redacted>")
            .field("vars", &"<redacted>")
            .finish()
    }
}

/// Transport-neutral delivery result exposed to workflow/auth/commerce consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailDeliveryReceipt {
    pub accepted: bool,
    pub provider_mode: EmailProviderMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmailProviderMode {
    DisabledNoop,
    Smtp,
}

/// Transport-neutral owner boundary for transactional email delivery.
#[async_trait]
pub trait EmailDeliveryPort: Send + Sync {
    async fn send_transactional_email(
        &self,
        context: PortContext,
        request: EmailDeliveryRequest,
    ) -> Result<EmailDeliveryReceipt, PortError>;
}

/// Rendered message parts. Bodies can contain one-time credentials.
#[derive(Clone, PartialEq, Eq)]
pub struct RenderedEmail {
    pub subject: String,
    pub text: String,
    pub html: String,
}

impl fmt::Debug for RenderedEmail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RenderedEmail(<redacted>)")
    }
}

/// Rendering failure without recipient data, template variables or URLs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailTemplateError {
    InvalidVariables,
    RenderFailed,
}

/// Provides localized transactional templates to an Email implementation.
/// The trusted host supplies providers; this trait does not register them.
pub trait EmailTemplateProvider: Send + Sync {
    /// Module namespace in template IDs such as `newsletter/confirm_subscription`.
    fn namespace(&self) -> &str;

    /// `None` means the provider does not own this template. `Some(Err(_))`
    /// means it owns the template but could not render it; do not fall back.
    fn render(
        &self,
        template_id: &str,
        locale: &str,
        vars: &serde_json::Value,
    ) -> Option<Result<RenderedEmail, EmailTemplateError>>;
}
