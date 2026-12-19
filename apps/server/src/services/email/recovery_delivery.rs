//! Host composition of the Auth attempt and existing Email delivery port.
//! Selected only through the explicit deployment cutover switch.
use super::*;
use crate::services::server_runtime_context::ServerRuntimeContextLink;
use rustok_api::{PortActor, PortContext, PortError};
use rustok_auth::recovery_email::{
    RecoveryEmailAttempt, RecoveryEmailDelivery, RecoveryEmailOutcome, RecoveryEmailPurpose,
};
use rustok_email_ports::{
    EmailDeliveryReceipt, EmailDeliveryRequest, EmailProviderMode, EmailTemplateError,
    EmailTemplateProvider,
};

/// Reuse the existing localized Auth templates and escaping, never render a
/// second version of the password reset or verification email.
struct RecoveryTemplates;

impl EmailTemplateProvider for RecoveryTemplates {
    fn namespace(&self) -> &str {
        "auth"
    }

    fn render(
        &self,
        template: &str,
        locale: &str,
        vars: &serde_json::Value,
    ) -> Option<std::result::Result<RenderedEmail, EmailTemplateError>> {
        let required = |name: &str| {
            vars.get(name)
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or(EmailTemplateError::InvalidVariables)
        };
        let rendered = match template {
            "auth/password_reset" => required("reset_url").and_then(|url| {
                render_password_reset(locale, url).map_err(|_| EmailTemplateError::RenderFailed)
            }),
            "auth/email_verification" => required("verification_token").and_then(|token| {
                required("verification_url").and_then(|url| {
                    render_email_verification(locale, token, url)
                        .map_err(|_| EmailTemplateError::RenderFailed)
                })
            }),
            _ => return None,
        };
        Some(rendered)
    }
}

pub(super) struct ServerRecoveryEmailDelivery {
    ctx: ServerRuntimeContextLink,
    config: crate::auth::AuthConfig,
}

impl ServerRecoveryEmailDelivery {
    pub(super) fn attached(ctx: &ServerRuntimeContext, config: crate::auth::AuthConfig) -> Self {
        Self {
            ctx: ServerRuntimeContextLink::attached(ctx),
            config,
        }
    }

    async fn deliver_once(&self, attempt: &RecoveryEmailAttempt) -> RecoveryEmailOutcome {
        use RecoveryEmailOutcome::*;
        use RecoveryEmailPurpose::*;

        // A binding may be retained by the runtime it serves. Hold a strong
        // reference only for this operation, not for the binding lifetime.
        let Ok(ctx) = self.ctx.resolve() else {
            return ProvenTemporaryRefusal;
        };
        let sender = match smtp_sender_from_ctx(&ctx) {
            Ok(Some(sender)) => sender,
            Ok(None) => return CancelledBeforeDispatch,
            Err(_) => return ProvenTemporaryRefusal,
        };
        // Clone the existing cached sender and add only the Auth template
        // provider. No new configured SMTP backend or parallel connection pool.
        let service = EmailService::Smtp(Box::new(
            (*sender).clone().with_provider(Arc::new(RecoveryTemplates)),
        ));
        let db = ctx.db();
        let tenant = match tenant_rows::Entity::find_by_id(attempt.tenant_id())
            .filter(tenant_rows::Column::IsActive.eq(true))
            .one(db)
            .await
        {
            Ok(Some(tenant)) => tenant,
            Ok(None) => return CancelledBeforeDispatch,
            Err(_) => return ProvenTemporaryRefusal,
        };
        let user = match users::Entity::find_by_id(attempt.user_id())
            .filter(users::Column::TenantId.eq(attempt.tenant_id()))
            .one(db)
            .await
        {
            Ok(Some(user))
                if user.is_active()
                    && user.recovery_revision == attempt.recovery_revision()
                    && !(attempt.purpose() == EmailVerification && user.is_email_verified()) =>
            {
                user
            }
            Ok(_) => return CancelledBeforeDispatch,
            Err(_) => return ProvenTemporaryRefusal,
        };
        let deadline = attempt.expires_at();
        let Ok(dispatch_deadline) = attempt.dispatch_deadline() else {
            return ProvenTemporaryRefusal;
        };
        let token = match attempt.purpose() {
            PasswordReset => crate::auth::encode_password_reset_token_bounded(
                &self.config,
                &user,
                PASSWORD_RESET_TOKEN_TTL_SECS,
                Some(deadline),
            ),
            EmailVerification => crate::auth::encode_email_verification_token_bounded(
                &self.config,
                &user,
                EMAIL_VERIFICATION_TOKEN_TTL_SECS,
                Some(deadline),
            ),
        };
        let Ok(token) = token else {
            return ProvenTemporaryRefusal;
        };
        let (template_id, vars, credential) = match attempt.purpose() {
            PasswordReset => {
                let Ok(url) = password_reset_url(&ctx, &token, &tenant.slug) else {
                    return ProvenPermanentRefusal;
                };
                (
                    "auth/password_reset",
                    serde_json::json!({"reset_url": url}),
                    RecoveryEmailCredential::PasswordReset {
                        config: self.config.clone(),
                        token,
                        recipient: user.email.clone(),
                    },
                )
            }
            EmailVerification => {
                let Ok(url) = email_verification_url(&ctx, &token, &tenant.slug) else {
                    return ProvenPermanentRefusal;
                };
                (
                    "auth/email_verification",
                    serde_json::json!({
                        "verification_url": url, "verification_token": &token,
                    }),
                    RecoveryEmailCredential::Verification {
                        config: self.config.clone(),
                        token,
                        recipient: user.email.clone(),
                    },
                )
            }
        };

        let Ok(now) = rustok_auth::application_clock::local_now() else {
            return ProvenTemporaryRefusal;
        };
        let Ok(remaining) = (dispatch_deadline - now).to_std() else {
            return CancelledBeforeDispatch;
        };
        // Bound the exchange by the owner attempt horizon as well as the
        // original credential expiry. Transport cancellation remains uncertain.
        let budget = remaining.min(Duration::from_secs(20));
        if budget.as_millis() == 0 {
            return CancelledBeforeDispatch;
        }
        let identity = attempt.intent_id().to_string();
        let context = PortContext::new(
            attempt.tenant_id().to_string(),
            PortActor::service("auth.recovery_email"),
            attempt.locale().as_str(),
            identity.clone(),
        )
        .with_idempotency_key(identity)
        .with_deadline(budget);
        classify(
            service
                .send_transactional_email_with_admission(
                    context,
                    EmailDeliveryRequest {
                        template_id: template_id.into(),
                        locale: attempt.locale().as_str().into(),
                        to: user.email,
                        vars,
                    },
                    || async {
                        // This callback runs after rendering and inside the port's
                        // original monotonic budget, before SMTP is first polled.
                        if !recovery_email_admitted(db, &credential).await {
                            // The existing gate masks account/clock/JWT denial.
                            // No SMTP effect occurred, so only bounded retry is safe.
                            return Err(pre_dispatch_refusal());
                        }
                        if rustok_core::events::check_event_dispatch(
                            &attempt.intent_id().to_string(),
                        )
                        .await
                        .is_err()
                        {
                            return Err(pre_dispatch_refusal());
                        }
                        // Perform the owner fence check after potentially blocking
                        // credential and Events observations, immediately before SMTP.
                        match attempt.is_current(db).await {
                            Ok(true) => {}
                            Ok(false) => {
                                return Err(PortError::conflict(
                                    "auth.recovery_attempt_cancelled",
                                    "recovery attempt is not current",
                                ));
                            }
                            Err(_) => return Err(pre_dispatch_refusal()),
                        }
                        // The Events and owner fence checks can suspend. Recheck the
                        // exact signed token against the live key gate after both, with
                        // no further asynchronous admission work before SMTP.
                        if !recovery_email_key_is_current(&credential, deadline)
                            || rustok_auth::application_clock::local_now()
                                .map_or(true, |now| now >= dispatch_deadline)
                        {
                            return Err(pre_dispatch_refusal());
                        }
                        Ok(())
                    },
                )
                .await,
        )
    }
}

#[async_trait]
impl RecoveryEmailDelivery for ServerRecoveryEmailDelivery {
    async fn deliver(&self, attempt: &RecoveryEmailAttempt) -> RecoveryEmailOutcome {
        self.deliver_once(attempt).await
    }
}

fn pre_dispatch_refusal() -> PortError {
    PortError::unavailable(
        "auth.recovery_pre_dispatch_refusal",
        "recovery delivery not admitted",
    )
}

fn classify(result: std::result::Result<EmailDeliveryReceipt, PortError>) -> RecoveryEmailOutcome {
    use RecoveryEmailOutcome::*;
    match result {
        Ok(receipt) if receipt.accepted && receipt.provider_mode == EmailProviderMode::Smtp => {
            SmtpAccepted
        }
        Ok(receipt) if receipt.provider_mode == EmailProviderMode::DisabledNoop => {
            CancelledBeforeDispatch
        }
        Ok(_) => Unknown,
        Err(error) => match error.code.as_str() {
            "email.smtp_temporary_refusal"
            | "email.deadline_before_send"
            | "auth.recovery_pre_dispatch_refusal" => ProvenTemporaryRefusal,
            "auth.recovery_attempt_cancelled" => CancelledBeforeDispatch,
            "email.disabled" => CancelledBeforeDispatch,
            // The Email port validates and renders before polling SMTP.
            // These exact codes establish nonacceptance, not ambiguity.
            "email.smtp_permanent_refusal"
            | "email.template_failed"
            | "email.delivery_invalid"
            | "email.template_id_empty"
            | "email.locale_empty"
            | "email.recipient_empty"
            | "email.recipient_invalid"
            | "email.vars_invalid"
            | "email.idempotency_required" => ProvenPermanentRefusal,
            // Never infer no effect from a generic retryable flag or timeout.
            _ => Unknown,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_binding_does_not_retain_its_own_runtime() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let link = ServerRuntimeContextLink::attached(&ctx);
        let config = crate::auth::test_auth_config("recovery-binding-test".to_string());
        let binding = recovery_email_listener_binding(&ctx, config);
        ctx.shared_insert(binding.clone());
        drop(ctx);
        assert!(link.resolve().is_err());
        drop(binding);
    }

    #[test]
    fn smtp_outcome_classification_is_conservative() {
        use RecoveryEmailOutcome::*;
        assert_eq!(
            classify(Ok(EmailDeliveryReceipt {
                accepted: true,
                provider_mode: EmailProviderMode::Smtp
            })),
            SmtpAccepted
        );
        assert_eq!(
            classify(Ok(EmailDeliveryReceipt {
                accepted: true,
                provider_mode: EmailProviderMode::DisabledNoop
            })),
            CancelledBeforeDispatch
        );
        assert_eq!(
            classify(Err(PortError::unavailable(
                "email.smtp_temporary_refusal",
                "refused"
            ))),
            ProvenTemporaryRefusal
        );
        assert_eq!(
            classify(Err(PortError::conflict(
                "email.smtp_permanent_refusal",
                "refused"
            ))),
            ProvenPermanentRefusal
        );
        assert_eq!(
            classify(Err(pre_dispatch_refusal())),
            ProvenTemporaryRefusal
        );
        for code in [
            "email.template_failed",
            "email.delivery_invalid",
            "email.template_id_empty",
            "email.locale_empty",
            "email.recipient_empty",
            "email.recipient_invalid",
            "email.vars_invalid",
            "email.idempotency_required",
        ] {
            assert_eq!(
                classify(Err(PortError::validation(code, "invalid"))),
                ProvenPermanentRefusal
            );
        }
        assert_eq!(
            classify(Err(PortError::unavailable("email.disabled", "disabled"))),
            CancelledBeforeDispatch
        );
        assert_eq!(
            classify(Err(PortError::unavailable(
                "email.delivery_failed",
                "unconfirmed"
            ))),
            Unknown
        );
        assert_eq!(
            classify(Err(PortError::timeout("email.unknown", "unknown"))),
            Unknown
        );
        assert_eq!(
            classify(Err(PortError::conflict(
                "email.smtp_outcome_unknown",
                "unknown"
            ))),
            Unknown
        );
    }
}

#[cfg(test)]
mod postgres_tests;
