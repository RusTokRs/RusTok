use std::{fmt, future::Future, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use serde::{Deserialize, Serialize};

use tokio::time::Instant;

use crate::EmailError;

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

#[async_trait]
impl EmailDeliveryPort for crate::EmailService {
    async fn send_transactional_email(
        &self,
        context: PortContext,
        request: EmailDeliveryRequest,
    ) -> Result<EmailDeliveryReceipt, PortError> {
        self.send_transactional_email_with_admission(context, request, || async { Ok(()) })
            .await
    }
}

impl crate::EmailService {
    /// The same transactional port implementation with a trusted, awaited
    /// final admission check. The callback runs after message preparation
    /// and before any SMTP future is polled. It must not perform delivery or
    /// hold domain locks across the return. Its errors prove no SMTP effect.
    pub async fn send_transactional_email_with_admission<F, Fut>(
        &self,
        context: PortContext,
        request: EmailDeliveryRequest,
        admit: F,
    ) -> Result<EmailDeliveryReceipt, PortError>
    where
        F: FnOnce() -> Fut + Send,
        Fut: Future<Output = Result<(), PortError>> + Send,
    {
        let started = Instant::now();
        require_email_delivery_policy(&context)?;
        validate_delivery_request(&request)?;
        let provider_mode = match self {
            Self::Disabled => EmailProviderMode::DisabledNoop,
            Self::Smtp(sender) => {
                let message_id = delivery_message_id(&context)?;
                let message = sender
                    .prepare_transactional(
                        &request.template_id,
                        &request.locale,
                        &request.to,
                        &request.vars,
                        Some(message_id),
                    )
                    .map_err(map_email_error)?;
                let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default());
                admit_with_budget(started, budget, admit).await?;
                send_with_budget(started, budget, sender.send_message(message)).await?;
                EmailProviderMode::Smtp
            }
        };

        Ok(EmailDeliveryReceipt {
            accepted: true,
            provider_mode,
        })
    }
}

/// Stable, tenant-scoped correlation identity, not a relay deduplication guarantee.
fn delivery_message_id(context: &PortContext) -> Result<String, PortError> {
    let key = context.idempotency_key.as_deref().ok_or_else(|| {
        PortError::validation("email.idempotency_required", "email delivery requires an idempotency key")
    })?;
    let namespace = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, b"rustok.email.delivery.v1");
    let tenant = uuid::Uuid::new_v5(&namespace, context.tenant_id.as_bytes());
    let identity = uuid::Uuid::new_v5(&tenant, key.as_bytes());
    Ok(format!("<{identity}@delivery.rustok.invalid>"))
}

async fn admit_with_budget<F, Fut>(
    started: Instant,
    budget: Duration,
    admit: F,
) -> Result<(), PortError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<(), PortError>>,
{
    let remaining = budget.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Err(before_send_deadline());
    }
    tokio::time::timeout(remaining, async { admit().await })
        .await.map_err(|_| before_send_deadline())?
}

fn before_send_deadline() -> PortError {
    PortError::timeout(
        "email.deadline_before_send",
        "email deadline expired before SMTP dispatch",
    )
}

async fn send_with_budget(
    started: Instant,
    budget: Duration,
    send: impl Future<Output = crate::error::Result<()>>,
) -> Result<(), PortError> {
    let remaining = budget.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Err(before_send_deadline());
    }
    tokio::time::timeout(remaining, send)
        .await
        .map_err(|_| smtp_outcome_unknown())?
        .map_err(map_email_error)
}

fn smtp_outcome_unknown() -> PortError {
    PortError::conflict(
        "email.smtp_outcome_unknown",
        "SMTP acceptance could not be determined",
    )
}

fn validate_delivery_request(request: &EmailDeliveryRequest) -> Result<(), PortError> {
    let template_id = request.template_id.trim();
    if template_id.is_empty() || template_id.len() > 128 {
        return Err(PortError::validation(
            "email.template_id_empty",
            "email delivery requires a template id between 1 and 128 characters",
        ));
    }
    let locale = request.locale.trim();
    if locale.is_empty() || locale.len() > 35 {
        return Err(PortError::validation(
            "email.locale_empty",
            "email delivery requires a locale between 1 and 35 characters",
        ));
    }
    let to = request.to.trim();
    if to.is_empty() || to.len() > 320 {
        return Err(PortError::validation(
            "email.recipient_empty",
            "email delivery requires a recipient between 1 and 320 characters",
        ));
    }
    if request.to.contains('\r') || request.to.contains('\n') {
        return Err(PortError::validation(
            "email.recipient_invalid",
            "email delivery recipient contains invalid control characters",
        ));
    }
    if request.to.parse::<lettre::message::Mailbox>().is_err() {
        return Err(PortError::validation(
            "email.recipient_invalid",
            "email delivery recipient is not a valid email address",
        ));
    }
    if !request.vars.is_null() && !request.vars.is_object() {
        return Err(PortError::validation(
            "email.vars_invalid",
            "email delivery template vars must be a JSON object or null",
        ));
    }
    Ok(())
}

fn map_email_error(error: EmailError) -> PortError {
    match error {
        EmailError::Disabled => {
            PortError::unavailable("email.disabled", "email sending is disabled".to_string())
        }
        EmailError::Template(message) => {
            PortError::invariant_violation("email.template_failed", message)
        }
        EmailError::InvalidAddress(_) | EmailError::Build(_) => {
            PortError::validation("email.delivery_invalid", "email could not be prepared")
        }
        EmailError::SmtpConfig(message) => PortError::unavailable("email.delivery_failed", message),
        EmailError::SmtpTemporaryRefusal => PortError::unavailable(
            "email.smtp_temporary_refusal",
            "SMTP explicitly refused the message temporarily",
        ),
        EmailError::SmtpPermanentRefusal => PortError::conflict(
            "email.smtp_permanent_refusal",
            "SMTP explicitly refused the message permanently",
        ),
        EmailError::Send(_) => smtp_outcome_unknown(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rustok_api::{PortActor, PortContext, PortErrorKind};

    use super::*;

    fn base_context() -> PortContext {
        PortContext::new(
            "tenant-a",
            PortActor::service("email-contract-test"),
            "ru",
            "corr-email-a",
        )
    }

    fn write_context() -> PortContext {
        base_context()
            .with_idempotency_key("email-send-a")
            .with_deadline(Duration::from_secs(3))
    }

    fn delivery_request() -> EmailDeliveryRequest {
        EmailDeliveryRequest {
            template_id: "auth/password_reset".to_string(),
            locale: "ru".to_string(),
            to: "user@example.test".to_string(),
            vars: serde_json::json!({ "reset_url": "https://admin.example.test/reset?token=t" }),
        }
    }

    #[test]
    fn delivery_policy_maps_missing_deadline_to_email_specific_timeout() {
        let error = require_email_delivery_policy(&base_context())
            .expect_err("write policy without deadline/idempotency must fail");

        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, "email.idempotency_required");
        assert!(!error.retryable);

        let error =
            require_email_delivery_policy(&base_context().with_idempotency_key("email-send-a"))
                .expect_err("write policy with idempotency but without deadline must fail");

        assert_eq!(error.kind, PortErrorKind::Timeout);
        assert_eq!(error.code, "email.deadline_required");
        assert!(error.retryable);
    }

    #[test]
    fn delivery_policy_accepts_shared_write_context() {
        assert!(require_email_delivery_policy(&write_context()).is_ok());
    }

    #[test]
    fn message_id_is_stable_and_scoped_to_tenant_and_key() {
        let original = write_context();
        let id = delivery_message_id(&original).unwrap();
        let mut replay = original.clone();
        replay.correlation_id = "another-trace".into();
        assert_eq!(id, delivery_message_id(&replay).unwrap());
        replay.tenant_id = "tenant-b".into();
        assert_ne!(id, delivery_message_id(&replay).unwrap());
        replay = original.with_idempotency_key("different\r\nkey");
        let different = delivery_message_id(&replay).unwrap();
        assert_ne!(id, different);
        assert!(!different.contains('\r'));
        assert!(!different.contains('\n'));
    }

    #[test]
    fn delivery_request_debug_omits_mailbox_and_template_values() {
        let request = delivery_request();
        let debug = format!("{request:?}");
        assert!(!debug.contains(&request.to));
        assert!(!debug.contains("reset?token="));
    }

    #[tokio::test]
    async fn disabled_provider_preserves_noop_receipt_after_policy_and_validation() {
        let receipt = EmailDeliveryPort::send_transactional_email(
            &crate::EmailService::Disabled,
            write_context(),
            delivery_request(),
        )
        .await
        .expect("disabled provider is an accepted noop fallback");

        assert!(receipt.accepted);
        assert_eq!(receipt.provider_mode, EmailProviderMode::DisabledNoop);
    }

    #[tokio::test]
    async fn expired_budget_refuses_before_smtp_is_polled() {
        let send = async { panic!("expired delivery reached SMTP") };
        let error = send_with_budget(Instant::now(), Duration::ZERO, send)
            .await
            .expect_err("expired delivery must fail before SMTP");
        assert_eq!(error.code, "email.deadline_before_send");
        assert!(error.retryable);
    }

    #[tokio::test]
    async fn admission_budget_expiry_never_polls_smtp_and_is_not_unknown() {
        let denied = admit_with_budget(Instant::now(), Duration::ZERO, || async {
            panic!("expired budget invoked admission");
        }).await.unwrap_err();
        assert_eq!(denied.code, "email.deadline_before_send");
        let stalled = admit_with_budget(Instant::now(), Duration::from_millis(5), || async {
            std::future::pending::<Result<(), PortError>>().await
        }).await.unwrap_err();
        assert_eq!(stalled.code, "email.deadline_before_send");
        let refused = admit_with_budget(Instant::now(), Duration::from_secs(1), || async {
            Err(PortError::conflict("test.fence_denied", "not admitted"))
        }).await.unwrap_err();
        assert_eq!(refused.code, "test.fence_denied");
    }

    #[tokio::test]
    async fn smtp_timeout_and_transport_failure_have_unknown_outcomes() {
        use std::cell::Cell;

        let entered = Cell::new(false);
        let send = async {
            entered.set(true);
            std::future::pending().await
        };
        let timeout = send_with_budget(Instant::now(), Duration::from_millis(30), send)
            .await
            .expect_err("stalled SMTP exchange must expire");
        assert!(entered.get());
        assert_eq!(timeout.code, "email.smtp_outcome_unknown");
        assert!(!timeout.retryable);

        let failure = map_email_error(EmailError::Send("recipient@example.test".into()));
        assert_eq!(failure, timeout);
        assert!(!failure.message.contains("recipient@example.test"));
    }

    #[tokio::test]
    async fn delivery_request_validation_uses_typed_port_errors() {
        let mut request = delivery_request();
        request.template_id = " ".to_string();

        let error = EmailDeliveryPort::send_transactional_email(
            &crate::EmailService::Disabled,
            write_context(),
            request,
        )
        .await
        .expect_err("empty template id must be rejected before provider delivery");

        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, "email.template_id_empty");
        assert!(!error.retryable);

        // Test invalid recipient email syntax
        let mut request = delivery_request();
        request.to = "not-an-email".to_string();
        let error = EmailDeliveryPort::send_transactional_email(
            &crate::EmailService::Disabled,
            write_context(),
            request,
        )
        .await
        .expect_err("invalid email syntax must be rejected");
        assert_eq!(error.code, "email.recipient_invalid");

        // Test CRLF injection rejection
        let mut request = delivery_request();
        request.to = "user@example.test\r\nBcc: evil@example.test".to_string();
        let error = EmailDeliveryPort::send_transactional_email(
            &crate::EmailService::Disabled,
            write_context(),
            request,
        )
        .await
        .expect_err("crlf injection must be rejected");
        assert_eq!(error.code, "email.recipient_invalid");

        let mut request = delivery_request();
        request.to = "user@example.test\r\n".into();
        let error = validate_delivery_request(&request).unwrap_err();
        assert_eq!(error.code, "email.recipient_invalid");

        // Test non-object/non-null vars rejection
        let mut request = delivery_request();
        request.vars = serde_json::json!(["not", "an", "object"]);
        let error = EmailDeliveryPort::send_transactional_email(
            &crate::EmailService::Disabled,
            write_context(),
            request,
        )
        .await
        .expect_err("array vars must be rejected as validation error");
        assert_eq!(error.code, "email.vars_invalid");
        assert_eq!(error.kind, PortErrorKind::Validation);
    }
}

/// Platform Settings owner contract for the Email admin adapters. Results must
/// contain only the settings projection approved for operator display.
#[derive(Clone)]
pub struct EmailAdminSettingsSnapshot {
    pub settings: serde_json::Value,
    pub schema_version: i32,
}

#[async_trait]
pub trait EmailAdminSettings: Send + Sync {
    async fn read(&self, tenant_id: uuid::Uuid) -> Result<EmailAdminSettingsSnapshot, PortError>;

}

#[derive(Clone)]
pub struct SharedEmailAdminSettings(pub std::sync::Arc<dyn EmailAdminSettings>);
