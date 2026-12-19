use std::time::Duration;

use async_trait::async_trait;
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::{Mailbox, MultiPart, SinglePart, header::ContentType},
    transport::smtp::{
        authentication::Credentials,
        client::{Certificate, Tls, TlsParameters},
    },
};

use crate::config::EmailConfig;
use crate::error::{EmailError, Result};
use crate::template::html_escape;
use rustok_email_ports::{EmailTemplateError, EmailTemplateProvider, RenderedEmail};

// A ceiling for all SMTP exchanges, including legacy senders without a caller deadline.
const SMTP_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);

fn smtp_tls(port: u16, parameters: TlsParameters) -> Tls {
    if port == 587 {
        Tls::Required(parameters)
    } else {
        // Keep implicit TLS on 465 and custom ports, including existing TLS test relays.
        Tls::Wrapper(parameters)
    }
}

/// Email to send for password reset.
#[derive(Clone, PartialEq, Eq)]
pub struct PasswordResetEmail {
    pub to: String,
    pub reset_url: String,
}

impl std::fmt::Debug for PasswordResetEmail {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PasswordResetEmail")
            .field("to", &"<redacted>")
            .field("reset_url", &"<redacted>")
            .finish()
    }
}

/// Trait for sending password reset emails. Allows test doubles.
#[async_trait]
pub trait PasswordResetEmailSender: Send + Sync {
    async fn send_password_reset(&self, email: PasswordResetEmail) -> Result<()>;
}

/// Top-level email service — disabled or SMTP-backed.
#[derive(Clone)]
pub enum EmailService {
    Disabled,
    Smtp(Box<SmtpEmailSender>),
}

impl EmailService {
    /// Build from config. Returns `Disabled` if `enabled == false`.
    pub fn from_config(config: &EmailConfig) -> Result<Self> {
        if !config.enabled {
            return Ok(Self::Disabled);
        }
        Ok(Self::Smtp(Box::new(SmtpEmailSender::try_new(
            config, None,
        )?)))
    }

    /// Configure an SMTP relay with an additional trusted PEM certificate authority.
    pub fn from_config_with_ca(config: &EmailConfig, ca_pem: &[u8]) -> Result<Self> {
        if !config.enabled {
            return Ok(Self::Disabled);
        }
        let ca = Certificate::from_pem(ca_pem)
            .map_err(|error| EmailError::SmtpConfig(format!("Invalid SMTP CA: {error}")))?;
        Ok(Self::Smtp(Box::new(SmtpEmailSender::try_new(
            config,
            Some(ca),
        )?)))
    }

    /// Build the password-reset URL from config + token.
    pub fn password_reset_url(config: &EmailConfig, token: &str) -> String {
        if let Ok(mut url) = url::Url::parse(&config.reset_base_url) {
            url.query_pairs_mut().append_pair("token", token);
            return url.to_string();
        }

        let encoded_token: String =
            url::form_urlencoded::byte_serialize(token.as_bytes()).collect();
        let trimmed = config.reset_base_url.trim();
        let separator = if trimmed.ends_with('?') || trimmed.ends_with('&') {
            ""
        } else if trimmed.contains('?') {
            "&"
        } else {
            "?"
        };
        format!("{trimmed}{separator}token={encoded_token}")
    }

    /// Register an additional template provider for transactional email.
    pub fn with_provider(mut self, provider: std::sync::Arc<dyn EmailTemplateProvider>) -> Self {
        if let Self::Smtp(ref mut sender) = self {
            sender.providers.push(provider);
        }
        self
    }

    /// Add a template provider to this email service instance in place.
    pub fn add_provider(&mut self, provider: std::sync::Arc<dyn EmailTemplateProvider>) {
        if let Self::Smtp(sender) = self {
            sender.providers.push(provider);
        }
    }
}

#[async_trait]
impl PasswordResetEmailSender for EmailService {
    async fn send_password_reset(&self, email: PasswordResetEmail) -> Result<()> {
        match self {
            Self::Disabled => {
                tracing::info!("Password reset email provider disabled; skipping outbound send");
                Ok(())
            }
            Self::Smtp(sender) => sender.send_password_reset(email).await,
        }
    }
}

/// SMTP-backed email sender.
#[derive(Clone)]
pub struct SmtpEmailSender {
    from: Mailbox,
    transport: AsyncSmtpTransport<Tokio1Executor>,
    providers: Vec<std::sync::Arc<dyn EmailTemplateProvider>>,
}

impl SmtpEmailSender {
    fn try_new(config: &EmailConfig, ca: Option<Certificate>) -> Result<Self> {
        if config.from.contains('\r') || config.from.contains('\n') {
            return Err(EmailError::InvalidAddress(
                "From address contains invalid control characters".to_string(),
            ));
        }

        let from = config
            .from
            .parse::<Mailbox>()
            .map_err(|e| EmailError::InvalidAddress(format!("Invalid from address: {e}")))?;

        let host = config.smtp.host.trim();
        if host.is_empty() {
            return Err(EmailError::SmtpConfig(
                "SMTP host cannot be empty".to_string(),
            ));
        }

        if config.smtp.port == 0 {
            return Err(EmailError::SmtpConfig("SMTP port cannot be 0".to_string()));
        }

        let mut tls = TlsParameters::builder(host.to_string());
        if let Some(ca) = ca {
            tls = tls.add_root_certificate(ca);
        }
        let tls = tls
            .build()
            .map_err(|e| EmailError::SmtpConfig(format!("Invalid SMTP relay: {e}")))?;
        let mut transport_builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
            .tls(smtp_tls(config.smtp.port, tls))
            .port(config.smtp.port);

        if !config.smtp.username.trim().is_empty() {
            let creds =
                Credentials::new(config.smtp.username.clone(), config.smtp.password.clone());
            transport_builder = transport_builder.credentials(creds);
        }

        Ok(Self {
            from,
            transport: transport_builder.build(),
            providers: Vec::new(),
        })
    }

    /// Register an additional template provider for transactional email.
    pub fn with_provider(mut self, provider: std::sync::Arc<dyn EmailTemplateProvider>) -> Self {
        self.providers.push(provider);
        self
    }

    /// Check the configured SMTP transport without submitting a message.
    ///
    /// The caller supplies the bounded readiness deadline. Raw provider replies
    /// are never returned, and a failed probe says nothing about send outcomes.
    pub async fn check_connection(&self) -> Result<()> {
        match self.transport.test_connection().await {
            Ok(true) => Ok(()),
            Ok(false) | Err(_) => Err(EmailError::SmtpConfig(
                "SMTP connection probe failed".into(),
            )),
        }
    }

    /// Send a pre-rendered email to the given recipient.
    pub async fn send_rendered(&self, to: &str, rendered: &RenderedEmail) -> Result<()> {
        let message = self.build_message(to, rendered, None)?;
        self.send_message(message).await
    }

    fn build_message(
        &self,
        to: &str,
        rendered: &RenderedEmail,
        message_id: Option<String>,
    ) -> Result<Message> {
        if to.contains('\r') || to.contains('\n') {
            return Err(EmailError::InvalidAddress(
                "Recipient address contains invalid control characters".to_string(),
            ));
        }

        let recipient = to
            .parse::<Mailbox>()
            .map_err(|_| EmailError::InvalidAddress("Invalid recipient address".into()))?;

        if rendered.subject.contains(['\r', '\n']) {
            return Err(EmailError::Build(
                "Email subject contains invalid control characters".into(),
            ));
        }

        let body = MultiPart::alternative()
            .singlepart(
                SinglePart::builder()
                    .header(lettre::message::header::ContentType::TEXT_PLAIN)
                    .body(rendered.text.clone()),
            )
            .singlepart(
                SinglePart::builder()
                    .header(lettre::message::header::ContentType::TEXT_HTML)
                    .body(rendered.html.clone()),
            );

        let mut builder = Message::builder()
            .from(self.from.clone())
            .to(recipient)
            .subject(rendered.subject.clone());
        if let Some(message_id) = message_id {
            builder = builder.message_id(Some(message_id));
        }
        builder
            .multipart(body)
            .map_err(|e| EmailError::Build(e.to_string()))
    }

    pub(crate) async fn send_message(&self, message: Message) -> Result<()> {
        tokio::time::timeout(SMTP_EXCHANGE_TIMEOUT, self.transport.send(message))
            .await
            .map_err(|_| EmailError::Send("SMTP acceptance could not be determined".into()))?
            .map_err(|error| {
                // lettre 0.11 returns explicit 4xx/5xx errors from connection
                // establishment or the SMTP transaction, not from post-acceptance
                // cleanup. A transport/parse error is not evidence of refusal.
                if error.is_transient() {
                    EmailError::SmtpTemporaryRefusal
                } else if error.is_permanent() {
                    EmailError::SmtpPermanentRefusal
                } else {
                    EmailError::Send("SMTP acceptance could not be determined".into())
                }
            })?;

        Ok(())
    }

    pub(crate) fn prepare_transactional(
        &self,
        template_id: &str,
        locale: &str,
        to: &str,
        vars: &serde_json::Value,
        message_id: String,
    ) -> Result<Message> {
        for provider in &self.providers {
            if let Some(result) = provider.render(template_id, locale, vars) {
                let rendered = result.map_err(|error| {
                    EmailError::Template(
                        match error {
                            EmailTemplateError::InvalidVariables => "Invalid template variables",
                            EmailTemplateError::RenderFailed => "Template rendering failed",
                        }
                        .into(),
                    )
                })?;
                return self.build_message(to, &rendered, Some(message_id));
            }
        }
        Err(EmailError::Template(format!(
            "No template provider handles '{template_id}'"
        )))
    }
}

#[async_trait]
impl PasswordResetEmailSender for SmtpEmailSender {
    async fn send_password_reset(&self, email: PasswordResetEmail) -> Result<()> {
        if email.to.contains('\r') || email.to.contains('\n') {
            return Err(EmailError::InvalidAddress(
                "Recipient address contains invalid control characters".to_string(),
            ));
        }

        let recipient = email
            .to
            .parse::<Mailbox>()
            .map_err(|_| EmailError::InvalidAddress("Invalid recipient address".into()))?;

        if email.reset_url.contains('\r') || email.reset_url.contains('\n') {
            return Err(EmailError::Build(
                "Password reset URL contains invalid control characters".to_string(),
            ));
        }

        let escaped_url = html_escape(&email.reset_url);

        let body = MultiPart::alternative()
            .singlepart(
                SinglePart::builder()
                    .header(ContentType::TEXT_PLAIN)
                    .body(format!(
                        "You requested a password reset for RusToK.\nUse the following link to reset your password:\n{}\n",
                        email.reset_url
                    )),
            )
            .singlepart(
                SinglePart::builder()
                    .header(ContentType::TEXT_HTML)
                    .body(format!(
                        "<p>You requested a password reset for RusToK.</p><p><a href=\"{}\">Reset password</a></p>",
                        escaped_url
                    )),
            );

        let message = Message::builder()
            .from(self.from.clone())
            .to(recipient)
            .subject("RusToK password reset")
            .multipart(body)
            .map_err(|e| EmailError::Build(e.to_string()))?;

        self.send_message(message).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestTemplate;

    impl EmailTemplateProvider for TestTemplate {
        fn namespace(&self) -> &str {
            "test"
        }

        fn render(
            &self,
            _: &str,
            _: &str,
            _: &serde_json::Value,
        ) -> Option<std::result::Result<RenderedEmail, EmailTemplateError>> {
            Some(Ok(RenderedEmail {
                subject: "Test".into(),
                text: "Test message".into(),
                html: "<p>Test message</p>".into(),
            }))
        }
    }

    #[tokio::test]
    async fn connection_probe_does_not_submit_a_message() {
        use std::time::Duration;
        use tokio::{
            io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
            net::TcpListener,
            time::timeout,
        };

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let sender = SmtpEmailSender {
            from: "sender@example.test".parse().unwrap(),
            transport: AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous("127.0.0.1")
                .port(listener.local_addr().unwrap().port())
                .build(),
            providers: Vec::new(),
        };
        timeout(Duration::from_secs(5), async {
            let (result, ()) = tokio::join!(sender.check_connection(), async {
                let (stream, _) = listener.accept().await.unwrap();
                let mut peer = BufReader::new(stream);
                peer.get_mut()
                    .write_all(b"220 test SMTP\r\n")
                    .await
                    .unwrap();
                let mut line = String::new();
                peer.read_line(&mut line).await.unwrap();
                assert!(line.starts_with("EHLO "));
                peer.get_mut()
                    .write_all(b"250 test SMTP\r\n")
                    .await
                    .unwrap();
                // Some pool configurations may test the connection more than once.
                let mut saw_noop = false;
                loop {
                    line.clear();
                    if peer.read_line(&mut line).await.unwrap() == 0 {
                        break;
                    }
                    match line.as_str() {
                        "NOOP\r\n" => {
                            saw_noop = true;
                            peer.get_mut().write_all(b"250 ok\r\n").await.unwrap();
                        }
                        "QUIT\r\n" => {
                            peer.get_mut().write_all(b"221 goodbye\r\n").await.unwrap();
                            break;
                        }
                        _ => panic!("probe attempted a non-readiness SMTP command"),
                    }
                }
                assert!(saw_noop);
            });
            result.unwrap();
        })
        .await
        .expect("SMTP probe test deadline");
    }

    async fn smtp_exchange(
        final_reply: Option<&str>,
    ) -> (
        std::result::Result<rustok_email_ports::EmailDeliveryReceipt, rustok_api::PortError>,
        String,
    ) {
        use std::{sync::Arc, time::Duration};

        use rustok_api::{PortActor, PortContext};
        use tokio::{
            io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
            net::TcpListener,
            time::timeout,
        };

        use rustok_email_ports::{EmailDeliveryPort, EmailDeliveryRequest};

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let service = EmailService::Smtp(Box::new(SmtpEmailSender {
            from: "sender@example.test".parse().unwrap(),
            transport: AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous("127.0.0.1")
                .port(listener.local_addr().unwrap().port())
                .build(),
            providers: vec![Arc::new(TestTemplate)],
        }));
        let context = PortContext::new("tenant", PortActor::service("mail-test"), "en", "test")
            .with_idempotency_key("delivery-test")
            .with_deadline(Duration::from_secs(1));
        let request = EmailDeliveryRequest {
            template_id: "test/example".into(),
            locale: "en".into(),
            to: "recipient@example.test".into(),
            vars: serde_json::Value::Null,
        };

        let (result, message) = timeout(Duration::from_secs(5), async {
            tokio::join!(service.send_transactional_email(context, request), async {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                stream
                    .get_mut()
                    .write_all(b"220 test SMTP\r\n")
                    .await
                    .unwrap();

                let mut command = String::new();
                for (prefix, reply) in [
                    ("EHLO ", "250 test SMTP\r\n"),
                    ("MAIL FROM:", "250 sender accepted\r\n"),
                    ("RCPT TO:", "250 recipient accepted\r\n"),
                    ("DATA", "354 send data\r\n"),
                ] {
                    command.clear();
                    stream.read_line(&mut command).await.unwrap();
                    assert!(command.starts_with(prefix), "unexpected SMTP command");
                    stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
                }

                let mut message = String::new();
                loop {
                    command.clear();
                    assert_ne!(stream.read_line(&mut command).await.unwrap(), 0);
                    if command == ".\r\n" {
                        break;
                    }
                    message.push_str(&command);
                }
                // In the lost-ack case the client must time out without
                // receiving any evidence of acceptance or refusal.
                if let Some(reply) = final_reply {
                    stream.get_mut().write_all(reply.as_bytes()).await.unwrap();
                    command.clear();
                    if stream.read_line(&mut command).await.unwrap() != 0 {
                        assert_eq!(command, "QUIT\r\n");
                        stream
                            .get_mut()
                            .write_all(b"221 goodbye\r\n")
                            .await
                            .unwrap();
                    }
                } else {
                    command.clear();
                    assert_eq!(stream.read_line(&mut command).await.unwrap(), 0);
                }
                message
            })
        })
        .await
        .expect("the delivery port must enforce its deadline");
        (result, message)
    }

    #[tokio::test]
    async fn delivery_port_returns_a_receipt_after_smtp_acknowledges_the_message() {
        let (result, message) = smtp_exchange(Some("250 accepted\r\n")).await;
        let receipt = result.expect("SMTP acknowledged acceptance");
        assert!(receipt.accepted);
        assert_eq!(
            receipt.provider_mode,
            rustok_email_ports::EmailProviderMode::Smtp
        );
        assert_eq!(
            message
                .lines()
                .filter(|line| line.starts_with("Message-ID:"))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn delivery_port_treats_a_lost_smtp_acknowledgement_as_ambiguous() {
        let (result, message) = smtp_exchange(None).await;
        assert!(message.contains("Subject: Test"));
        assert!(message.contains(
            "Message-ID: <2e1c3f80-8290-5d15-ade1-ee20e1c35d77@delivery.rustok.invalid>"
        ));
        let error = result.expect_err("the peer did not acknowledge the message");
        assert_eq!(error.code, "email.smtp_outcome_unknown");
        assert!(!error.retryable);
    }

    #[tokio::test]
    async fn delivery_port_distinguishes_explicit_smtp_refusals() {
        let (temporary, first) = smtp_exchange(Some("451 temporary failure\r\n")).await;
        let error = temporary.expect_err("4xx explicitly refused DATA");
        assert_eq!(error.code, "email.smtp_temporary_refusal");
        assert!(error.retryable);

        let (permanent, second) = smtp_exchange(Some("550 permanent failure\r\n")).await;
        let error = permanent.expect_err("5xx explicitly refused DATA");
        assert_eq!(error.code, "email.smtp_permanent_refusal");
        assert!(!error.retryable);

        let message_id = |message: &str| {
            message
                .lines()
                .find(|line| line.starts_with("Message-ID:"))
                .unwrap()
                .to_string()
        };
        assert_eq!(message_id(&first), message_id(&second));
    }

    fn config_with_reset_base_url(reset_base_url: &str) -> EmailConfig {
        EmailConfig {
            reset_base_url: reset_base_url.to_string(),
            ..EmailConfig::default()
        }
    }

    #[test]
    fn password_reset_email_debug_redacts_reset_token() {
        let email = PasswordResetEmail {
            to: "user@example.com".to_string(),
            reset_url: "https://example.test/reset?token=super-secret-reset-token".to_string(),
        };
        let rendered = format!("{email:?}");

        assert!(!rendered.contains("super-secret-reset-token"));
        assert!(!rendered.contains("user@example.com"));
        assert!(rendered.contains("<redacted>"));
    }

    #[test]
    fn password_reset_url_percent_encodes_token() {
        let config = config_with_reset_base_url("https://admin.example.test/reset-password");

        let url = EmailService::password_reset_url(&config, "abc+/=&?");

        assert_eq!(
            url,
            "https://admin.example.test/reset-password?token=abc%2B%2F%3D%26%3F"
        );
    }

    #[test]
    fn password_reset_url_preserves_existing_query() {
        let config =
            config_with_reset_base_url("https://admin.example.test/reset-password?tenant=demo");

        let url = EmailService::password_reset_url(&config, "reset-token");

        assert_eq!(
            url,
            "https://admin.example.test/reset-password?tenant=demo&token=reset-token"
        );
    }

    #[test]
    fn password_reset_url_encodes_token_for_relative_fallback() {
        let config = config_with_reset_base_url("/reset-password?tenant=demo");

        let url = EmailService::password_reset_url(&config, "abc+/=&?");

        assert_eq!(url, "/reset-password?tenant=demo&token=abc%2B%2F%3D%26%3F");
    }

    #[test]
    fn password_reset_url_handles_trailing_separator() {
        let config_q = config_with_reset_base_url("/reset-password?");
        assert_eq!(
            EmailService::password_reset_url(&config_q, "my-token"),
            "/reset-password?token=my-token"
        );

        let config_amp = config_with_reset_base_url("/reset-password?tenant=demo&");
        assert_eq!(
            EmailService::password_reset_url(&config_amp, "my-token"),
            "/reset-password?tenant=demo&token=my-token"
        );
    }

    #[test]
    fn test_html_escape_special_characters() {
        assert_eq!(
            html_escape("https://example.test/reset?token=1&foo=<script>\"'"),
            "https://example.test/reset?token=1&amp;foo=&lt;script&gt;&quot;&#x27;"
        );
    }

    #[test]
    fn submission_port_requires_starttls_without_plaintext_fallback() {
        let parameters = || {
            TlsParameters::builder("smtp.example.test".into())
                .build()
                .unwrap()
        };
        assert!(matches!(smtp_tls(587, parameters()), Tls::Required(_)));
        for port in [465, 25, 1025, 2525] {
            assert!(matches!(smtp_tls(port, parameters()), Tls::Wrapper(_)));
        }
    }

    #[tokio::test]
    async fn required_starttls_does_not_authenticate_on_plaintext_relay() {
        use tokio::{
            io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
            net::TcpListener,
            time::timeout,
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let tls = TlsParameters::builder("localhost".into()).build().unwrap();
        let sender = SmtpEmailSender {
            from: "sender@example.test".parse().unwrap(),
            transport: AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous("127.0.0.1")
                .port(listener.local_addr().unwrap().port())
                .tls(smtp_tls(587, tls))
                .credentials(Credentials::new(
                    "fixture-user".into(),
                    "fixture-secret".into(),
                ))
                .build(),
            providers: Vec::new(),
        };
        timeout(Duration::from_secs(5), async {
            let (result, ()) = tokio::join!(sender.check_connection(), async {
                let (stream, _) = listener.accept().await.unwrap();
                let mut peer = BufReader::new(stream);
                peer.get_mut()
                    .write_all(b"220 test SMTP\r\n")
                    .await
                    .unwrap();
                let mut line = String::new();
                peer.read_line(&mut line).await.unwrap();
                assert!(line.starts_with("EHLO "));
                // Advertise authentication but not STARTTLS.
                peer.get_mut()
                    .write_all(b"250-test SMTP\r\n250 AUTH PLAIN LOGIN\r\n")
                    .await
                    .unwrap();
                line.clear();
                let received = peer.read_line(&mut line).await.unwrap();
                if received != 0 {
                    assert_eq!(line, "QUIT\r\n", "no plaintext authentication or mail");
                    peer.get_mut().write_all(b"221 goodbye\r\n").await.unwrap();
                }
            });
            assert!(result.is_err());
        })
        .await
        .expect("STARTTLS refusal test deadline");
    }

    #[test]
    fn test_smtp_sender_preconditions_and_bounds() {
        // CRLF in from address
        let mut config = EmailConfig {
            enabled: true,
            from: "attacker@example.test\r\nBcc: evil@example.test".to_string(),
            ..EmailConfig::default()
        };
        assert!(matches!(
            SmtpEmailSender::try_new(&config, None),
            Err(EmailError::InvalidAddress(_))
        ));

        // Empty host
        config.from = "valid@example.test".to_string();
        config.smtp.host = "   ".to_string();
        assert!(matches!(
            SmtpEmailSender::try_new(&config, None),
            Err(EmailError::SmtpConfig(_))
        ));

        // Zero port
        config.smtp.host = "localhost".to_string();
        config.smtp.port = 0;
        assert!(matches!(
            SmtpEmailSender::try_new(&config, None),
            Err(EmailError::SmtpConfig(_))
        ));
    }

    #[test]
    fn rendered_message_rejects_multiline_subject() {
        let config = EmailConfig {
            enabled: true,
            ..EmailConfig::default()
        };
        let sender = SmtpEmailSender::try_new(&config, None).unwrap();
        let rendered = RenderedEmail {
            subject: "Subject\r\nBcc: other@example.test".into(),
            text: "Body".into(),
            html: "<p>Body</p>".into(),
        };
        assert!(matches!(
            sender.build_message("user@example.test", &rendered, None),
            Err(EmailError::Build(_))
        ));
    }

    #[test]
    fn owned_template_failure_is_terminal_before_smtp() {
        struct InvalidTemplate;

        impl EmailTemplateProvider for InvalidTemplate {
            fn namespace(&self) -> &str {
                "test"
            }

            fn render(
                &self,
                template_id: &str,
                _: &str,
                _: &serde_json::Value,
            ) -> Option<std::result::Result<RenderedEmail, EmailTemplateError>> {
                (template_id == "test/example").then_some(Err(EmailTemplateError::InvalidVariables))
            }
        }

        let config = EmailConfig {
            enabled: true,
            from: "sender@example.test".into(),
            ..EmailConfig::default()
        };
        let sender = SmtpEmailSender::try_new(&config, None)
            .unwrap()
            .with_provider(std::sync::Arc::new(InvalidTemplate))
            .with_provider(std::sync::Arc::new(TestTemplate));
        let error = sender
            .prepare_transactional(
                "test/example",
                "en",
                "user@example.test",
                &serde_json::json!({"token": "synthetic-secret"}),
                "<test@example.test>".into(),
            )
            .unwrap_err();
        assert_eq!(
            error,
            EmailError::Template("Invalid template variables".into())
        );
    }

    struct DummyProvider;
    impl EmailTemplateProvider for DummyProvider {
        fn namespace(&self) -> &str {
            "test"
        }
        fn render(
            &self,
            _template_id: &str,
            _locale: &str,
            _vars: &serde_json::Value,
        ) -> Option<std::result::Result<RenderedEmail, EmailTemplateError>> {
            None
        }
    }

    #[test]
    fn test_email_service_provider_registration() {
        let dummy = std::sync::Arc::new(DummyProvider);
        let service = EmailService::Disabled.with_provider(dummy.clone());
        assert!(matches!(service, EmailService::Disabled));

        let config = EmailConfig {
            enabled: true,
            from: "valid@example.test".to_string(),
            ..EmailConfig::default()
        };
        let mut smtp_service = EmailService::from_config(&config).expect("valid smtp config");
        smtp_service.add_provider(dummy);
        if let EmailService::Smtp(sender) = smtp_service {
            assert_eq!(sender.providers.len(), 1);
        } else {
            panic!("Expected EmailService::Smtp");
        }
    }

    #[tokio::test]
    async fn test_password_reset_crlf_rejections() {
        let config = EmailConfig {
            enabled: true,
            from: "valid@example.test".to_string(),
            ..EmailConfig::default()
        };
        let sender = SmtpEmailSender::try_new(&config, None).expect("valid config");

        // CRLF in recipient
        let bad_recipient = PasswordResetEmail {
            to: "user@example.test\r\nBcc: evil@example.test".to_string(),
            reset_url: "https://example.test/reset".to_string(),
        };
        assert!(matches!(
            sender.send_password_reset(bad_recipient).await,
            Err(EmailError::InvalidAddress(_))
        ));

        // CRLF in reset_url
        let bad_url = PasswordResetEmail {
            to: "user@example.test".to_string(),
            reset_url: "https://example.test/reset\r\n".to_string(),
        };
        assert!(matches!(
            sender.send_password_reset(bad_url).await,
            Err(EmailError::Build(_))
        ));
    }
}
