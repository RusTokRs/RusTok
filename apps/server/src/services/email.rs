// Re-export from rustok-email for backward compatibility.
pub use rustok_email::{EmailService, PasswordResetEmail, PasswordResetEmailSender};

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::AbortHandle;
use uuid::Uuid;

/// Cached SMTP transport stored in `shared_store` to reuse the connection pool.
#[derive(Clone)]
pub struct SharedSmtpEmailService(pub Arc<rustok_email::SmtpEmailSender>);

use crate::models::{_entities::tenants as tenant_rows, users};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_email::EmailError;
use rustok_email_ports::RenderedEmail;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

use crate::common::settings::EmailProvider;
use crate::error::{Error, Result};
use crate::services::server_runtime_context::ServerRuntimeContext;

const AUTH_EMAIL_ADMISSION_TIMEOUT: Duration = Duration::from_secs(5);

mod recovery_delivery;
mod recovery_worker;
pub(crate) use recovery_worker::{RecoveryEmailWorkerHandle, spawn_recovery_email_worker};

/// Candidate host binding. Deliberately not inserted into runtime extensions
/// until the durable retry, retention and contract admission gates are closed.
pub(crate) fn recovery_email_listener_binding(
    ctx: &ServerRuntimeContext,
    config: crate::auth::AuthConfig,
) -> rustok_auth::recovery_email::RecoveryEmailListenerBinding {
    rustok_auth::recovery_email::RecoveryEmailListenerBinding(Arc::new(
        recovery_delivery::ServerRecoveryEmailDelivery::attached(ctx, config),
    ))
}

static EMAIL_SEND_SUCCESS_TOTAL: AtomicU64 = AtomicU64::new(0);
static EMAIL_SEND_FAILURE_TOTAL: AtomicU64 = AtomicU64::new(0);
static EMAIL_SEND_SKIPPED_TOTAL: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EmailDeliveryMetricsSnapshot {
    pub success_total: u64,
    pub failure_total: u64,
    pub skipped_total: u64,
}

#[derive(Clone)]
pub struct EmailVerificationEmail {
    pub to: String,
    pub verification_token: String,
    pub verification_url: String,
}

impl std::fmt::Debug for EmailVerificationEmail {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EmailVerificationEmail")
            .field("to", &"<redacted>")
            .field("verification_token", &"<redacted>")
            .field("verification_url", &"<redacted>")
            .finish()
    }
}

#[derive(Clone)]
pub struct EmailChangeConfirmationEmail {
    pub to: String,
    pub token: String,
}

#[derive(Clone)]
pub struct EmailChangeNotificationEmail {
    pub to: String,
    pub new_email: String,
}

#[async_trait]
pub trait BuiltInAuthEmailSender: Send + Sync {
    async fn send_password_reset(
        &self,
        email: PasswordResetEmail,
    ) -> std::result::Result<(), EmailError>;

    async fn send_email_verification(
        &self,
        email: EmailVerificationEmail,
    ) -> std::result::Result<(), EmailError>;

    async fn send_email_change_confirmation(
        &self,
        email: EmailChangeConfirmationEmail,
    ) -> std::result::Result<(), EmailError>;

    async fn send_email_change_notification(
        &self,
        email: EmailChangeNotificationEmail,
    ) -> std::result::Result<(), EmailError>;
}

#[derive(Default)]
struct DisabledBuiltInAuthEmailSender;

pub fn email_delivery_metrics_snapshot() -> EmailDeliveryMetricsSnapshot {
    EmailDeliveryMetricsSnapshot {
        success_total: EMAIL_SEND_SUCCESS_TOTAL.load(Ordering::Relaxed),
        failure_total: EMAIL_SEND_FAILURE_TOTAL.load(Ordering::Relaxed),
        skipped_total: EMAIL_SEND_SKIPPED_TOTAL.load(Ordering::Relaxed),
    }
}

fn record_email_send_result(result: &std::result::Result<(), EmailError>) {
    match result {
        Ok(()) => {
            EMAIL_SEND_SUCCESS_TOTAL.fetch_add(1, Ordering::Relaxed);
        }
        Err(_) => {
            EMAIL_SEND_FAILURE_TOTAL.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn record_email_send_skipped() {
    EMAIL_SEND_SKIPPED_TOTAL.fetch_add(1, Ordering::Relaxed);
}

/// Server error bridge: convert `EmailError` into the host error type.
pub fn email_err(err: EmailError) -> Error {
    Error::Message(err.to_string())
}

/// Build a direct email-verification URL using the configured admin origin.
pub fn email_verification_url(
    ctx: &ServerRuntimeContext,
    token: &str,
    tenant_slug: &str,
) -> Result<String> {
    email_verification_url_from_base(&ctx.settings().email.reset_base_url, token, tenant_slug)
}

fn email_verification_url_from_base(
    base_url: &str,
    token: &str,
    tenant_slug: &str,
) -> Result<String> {
    let mut url = url::Url::parse(base_url)
        .map_err(|error| Error::Message(format!("Invalid email verification URL: {error}")))?;
    validate_recovery_origin(&url)?;
    let reset_path = url.path().trim_end_matches('/');
    let base_path = reset_path
        .rsplit_once('/')
        .map(|(prefix, _)| prefix)
        .unwrap_or_default();
    url.set_path(&format!("{base_path}/verify-email"));
    url.set_query(None);
    url.set_fragment(None);
    url.query_pairs_mut()
        .append_pair("token", token)
        .append_pair("tenant", tenant_slug);
    Ok(url.to_string())
}

/// Build password reset URL from settings + token.
pub fn password_reset_url(
    ctx: &ServerRuntimeContext,
    token: &str,
    tenant_slug: &str,
) -> Result<String> {
    password_reset_url_from_base(&ctx.settings().email.reset_base_url, token, tenant_slug)
}

fn password_reset_url_from_base(base_url: &str, token: &str, tenant_slug: &str) -> Result<String> {
    let mut url = url::Url::parse(base_url)
        .map_err(|_| Error::Message("Invalid password reset URL".into()))?;
    validate_recovery_origin(&url)?;
    let query: Vec<_> = url
        .query_pairs()
        .into_owned()
        .filter(|(key, _)| key != "token" && key != "tenant")
        .collect();
    url.set_query(None);
    url.set_fragment(None);
    url.query_pairs_mut()
        .extend_pairs(query)
        .append_pair("token", token);
    add_tenant_to_password_reset_url(url.as_str(), tenant_slug)
}

fn validate_recovery_origin(url: &url::Url) -> Result<()> {
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::Message("Invalid email recovery URL origin".into()));
    }
    Ok(())
}

fn add_tenant_to_password_reset_url(reset_url: &str, tenant_slug: &str) -> Result<String> {
    let mut url = url::Url::parse(reset_url)
        .map_err(|error| Error::Message(format!("Invalid password reset URL: {error}")))?;
    validate_recovery_origin(&url)?;
    let query: Vec<_> = url
        .query_pairs()
        .into_owned()
        .filter(|(key, _)| key != "tenant")
        .collect();
    url.set_query(None);
    url.set_fragment(None);
    url.query_pairs_mut()
        .extend_pairs(query)
        .append_pair("tenant", tenant_slug);
    Ok(url.to_string())
}

// ── Template rendering for the built-in auth emails ─────────────────────────

/// Embedded Tera template strings for auth emails (compiled in at build time).
mod templates {
    pub const PASSWORD_RESET_EN_SUBJECT: &str =
        include_str!("../mailers/auth/password_reset/en/subject.t");
    pub const PASSWORD_RESET_EN_TEXT: &str =
        include_str!("../mailers/auth/password_reset/en/text.t");
    pub const PASSWORD_RESET_EN_HTML: &str =
        include_str!("../mailers/auth/password_reset/en/html.t");

    pub const PASSWORD_RESET_RU_SUBJECT: &str =
        include_str!("../mailers/auth/password_reset/ru/subject.t");
    pub const PASSWORD_RESET_RU_TEXT: &str =
        include_str!("../mailers/auth/password_reset/ru/text.t");
    pub const PASSWORD_RESET_RU_HTML: &str =
        include_str!("../mailers/auth/password_reset/ru/html.t");

    pub const EMAIL_VERIFICATION_EN_SUBJECT: &str =
        include_str!("../mailers/auth/email_verification/en/subject.t");
    pub const EMAIL_VERIFICATION_EN_TEXT: &str =
        include_str!("../mailers/auth/email_verification/en/text.t");
    pub const EMAIL_VERIFICATION_EN_HTML: &str =
        include_str!("../mailers/auth/email_verification/en/html.t");

    pub const EMAIL_VERIFICATION_RU_SUBJECT: &str =
        include_str!("../mailers/auth/email_verification/ru/subject.t");
    pub const EMAIL_VERIFICATION_RU_TEXT: &str =
        include_str!("../mailers/auth/email_verification/ru/text.t");
    pub const EMAIL_VERIFICATION_RU_HTML: &str =
        include_str!("../mailers/auth/email_verification/ru/html.t");

    pub const EMAIL_CHANGE_CONFIRMATION_EN_SUBJECT: &str =
        include_str!("../mailers/auth/email_change_confirmation/en/subject.t");
    pub const EMAIL_CHANGE_CONFIRMATION_EN_TEXT: &str =
        include_str!("../mailers/auth/email_change_confirmation/en/text.t");
    pub const EMAIL_CHANGE_CONFIRMATION_EN_HTML: &str =
        include_str!("../mailers/auth/email_change_confirmation/en/html.t");
    pub const EMAIL_CHANGE_CONFIRMATION_RU_SUBJECT: &str =
        include_str!("../mailers/auth/email_change_confirmation/ru/subject.t");
    pub const EMAIL_CHANGE_CONFIRMATION_RU_TEXT: &str =
        include_str!("../mailers/auth/email_change_confirmation/ru/text.t");
    pub const EMAIL_CHANGE_CONFIRMATION_RU_HTML: &str =
        include_str!("../mailers/auth/email_change_confirmation/ru/html.t");

    pub const EMAIL_CHANGE_NOTIFICATION_EN_SUBJECT: &str =
        include_str!("../mailers/auth/email_change_notification/en/subject.t");
    pub const EMAIL_CHANGE_NOTIFICATION_EN_TEXT: &str =
        include_str!("../mailers/auth/email_change_notification/en/text.t");
    pub const EMAIL_CHANGE_NOTIFICATION_EN_HTML: &str =
        include_str!("../mailers/auth/email_change_notification/en/html.t");
    pub const EMAIL_CHANGE_NOTIFICATION_RU_SUBJECT: &str =
        include_str!("../mailers/auth/email_change_notification/ru/subject.t");
    pub const EMAIL_CHANGE_NOTIFICATION_RU_TEXT: &str =
        include_str!("../mailers/auth/email_change_notification/ru/text.t");
    pub const EMAIL_CHANGE_NOTIFICATION_RU_HTML: &str =
        include_str!("../mailers/auth/email_change_notification/ru/html.t");
}

type AuthTemplateTriple = (&'static str, &'static str, &'static str);

fn localized_auth_templates(
    locale: &str,
    en: AuthTemplateTriple,
    ru: AuthTemplateTriple,
) -> AuthTemplateTriple {
    // Match the BCP 47 language subtag, not an arbitrary string prefix.
    // Values such as "ruby" are not Russian locales; case variants such as
    // "RU-RU" are valid and should still use the Russian templates.
    let language = locale.split(['-', '_']).next().unwrap_or("");
    if language.eq_ignore_ascii_case("ru") {
        ru
    } else {
        en
    }
}

/// Render the password-reset email for the given locale.
///
/// Falls back to English for unknown locales.
pub fn render_password_reset(
    locale: &str,
    reset_url: &str,
) -> std::result::Result<RenderedEmail, EmailError> {
    use rustok_email::template::render_tera_string;

    let vars = serde_json::json!({ "reset_url": reset_url });

    let (subj_t, text_t, html_t) = localized_auth_templates(
        locale,
        (
            templates::PASSWORD_RESET_EN_SUBJECT,
            templates::PASSWORD_RESET_EN_TEXT,
            templates::PASSWORD_RESET_EN_HTML,
        ),
        (
            templates::PASSWORD_RESET_RU_SUBJECT,
            templates::PASSWORD_RESET_RU_TEXT,
            templates::PASSWORD_RESET_RU_HTML,
        ),
    );

    Ok(RenderedEmail {
        subject: render_tera_string(subj_t.trim(), &vars)?,
        text: render_tera_string(text_t, &vars)?,
        html: render_tera_string(
            html_t,
            &serde_json::json!({ "reset_url": escape_html(reset_url) }),
        )?,
    })
}

pub fn render_email_verification(
    locale: &str,
    verification_token: &str,
    verification_url: &str,
) -> std::result::Result<RenderedEmail, EmailError> {
    use rustok_email::template::render_tera_string;

    let vars = serde_json::json!({
        "verification_token": verification_token,
        "verification_url": verification_url
    });

    let (subj_t, text_t, html_t) = localized_auth_templates(
        locale,
        (
            templates::EMAIL_VERIFICATION_EN_SUBJECT,
            templates::EMAIL_VERIFICATION_EN_TEXT,
            templates::EMAIL_VERIFICATION_EN_HTML,
        ),
        (
            templates::EMAIL_VERIFICATION_RU_SUBJECT,
            templates::EMAIL_VERIFICATION_RU_TEXT,
            templates::EMAIL_VERIFICATION_RU_HTML,
        ),
    );

    Ok(RenderedEmail {
        subject: render_tera_string(subj_t.trim(), &vars)?,
        text: render_tera_string(text_t, &vars)?,
        html: render_tera_string(
            html_t,
            &serde_json::json!({
                "verification_token": escape_html(verification_token),
                "verification_url": escape_html(verification_url),
            }),
        )?,
    })
}

pub fn render_email_change_confirmation(
    locale: &str,
    token: &str,
) -> std::result::Result<RenderedEmail, EmailError> {
    use rustok_email::template::render_tera_string;

    let vars = serde_json::json!({ "token": token });
    let (subject, text, html) = localized_auth_templates(
        locale,
        (
            templates::EMAIL_CHANGE_CONFIRMATION_EN_SUBJECT,
            templates::EMAIL_CHANGE_CONFIRMATION_EN_TEXT,
            templates::EMAIL_CHANGE_CONFIRMATION_EN_HTML,
        ),
        (
            templates::EMAIL_CHANGE_CONFIRMATION_RU_SUBJECT,
            templates::EMAIL_CHANGE_CONFIRMATION_RU_TEXT,
            templates::EMAIL_CHANGE_CONFIRMATION_RU_HTML,
        ),
    );

    Ok(RenderedEmail {
        subject: render_tera_string(subject.trim(), &vars)?,
        text: render_tera_string(text, &vars)?,
        html: render_tera_string(html, &serde_json::json!({ "token": escape_html(token) }))?,
    })
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn render_email_change_notification(
    locale: &str,
    new_email: &str,
) -> std::result::Result<RenderedEmail, EmailError> {
    use rustok_email::template::render_tera_string;

    let vars = serde_json::json!({ "new_email": new_email });
    let (subject, text, html) = localized_auth_templates(
        locale,
        (
            templates::EMAIL_CHANGE_NOTIFICATION_EN_SUBJECT,
            templates::EMAIL_CHANGE_NOTIFICATION_EN_TEXT,
            templates::EMAIL_CHANGE_NOTIFICATION_EN_HTML,
        ),
        (
            templates::EMAIL_CHANGE_NOTIFICATION_RU_SUBJECT,
            templates::EMAIL_CHANGE_NOTIFICATION_RU_TEXT,
            templates::EMAIL_CHANGE_NOTIFICATION_RU_HTML,
        ),
    );

    Ok(RenderedEmail {
        subject: render_tera_string(subject.trim(), &vars)?,
        text: render_tera_string(text, &vars)?,
        html: render_tera_string(
            html,
            &serde_json::json!({ "new_email": escape_html(new_email) }),
        )?,
    })
}

// ── SMTP mailer adapter ──────────────────────────────────────────────────────

/// SMTP bridge that preserves app-level localized templates while reusing the
/// shared SMTP transport across requests.
pub struct TemplatedSmtpMailerAdapter {
    sender: Arc<rustok_email::SmtpEmailSender>,
    locale: String,
}

impl TemplatedSmtpMailerAdapter {
    pub fn new(sender: Arc<rustok_email::SmtpEmailSender>, locale: impl Into<String>) -> Self {
        Self {
            sender,
            locale: locale.into(),
        }
    }
}

#[async_trait]
impl BuiltInAuthEmailSender for DisabledBuiltInAuthEmailSender {
    async fn send_password_reset(
        &self,
        _email: PasswordResetEmail,
    ) -> std::result::Result<(), EmailError> {
        tracing::info!("Password reset email provider disabled; skipping outbound send");
        record_email_send_skipped();
        Ok(())
    }

    async fn send_email_verification(
        &self,
        _email: EmailVerificationEmail,
    ) -> std::result::Result<(), EmailError> {
        tracing::info!("Email verification provider disabled; skipping outbound send");
        record_email_send_skipped();
        Ok(())
    }

    async fn send_email_change_confirmation(
        &self,
        _email: EmailChangeConfirmationEmail,
    ) -> std::result::Result<(), EmailError> {
        tracing::info!("Email change confirmation provider disabled; skipping outbound send");
        record_email_send_skipped();
        Ok(())
    }

    async fn send_email_change_notification(
        &self,
        _email: EmailChangeNotificationEmail,
    ) -> std::result::Result<(), EmailError> {
        tracing::info!("Email change notification provider disabled; skipping outbound send");
        record_email_send_skipped();
        Ok(())
    }
}

#[async_trait]
impl BuiltInAuthEmailSender for TemplatedSmtpMailerAdapter {
    async fn send_password_reset(
        &self,
        email: PasswordResetEmail,
    ) -> std::result::Result<(), EmailError> {
        let rendered = match render_password_reset(&self.locale, &email.reset_url) {
            Ok(rendered) => rendered,
            Err(error) => {
                let result = Err(error);
                record_email_send_result(&result);
                return result;
            }
        };
        let result = self.sender.send_rendered(&email.to, &rendered).await;
        record_email_send_result(&result);
        result
    }

    async fn send_email_verification(
        &self,
        email: EmailVerificationEmail,
    ) -> std::result::Result<(), EmailError> {
        let rendered = match render_email_verification(
            &self.locale,
            &email.verification_token,
            &email.verification_url,
        ) {
            Ok(rendered) => rendered,
            Err(error) => {
                let result = Err(error);
                record_email_send_result(&result);
                return result;
            }
        };
        let result = self.sender.send_rendered(&email.to, &rendered).await;
        record_email_send_result(&result);
        result
    }

    async fn send_email_change_confirmation(
        &self,
        email: EmailChangeConfirmationEmail,
    ) -> std::result::Result<(), EmailError> {
        let rendered = match render_email_change_confirmation(&self.locale, &email.token) {
            Ok(rendered) => rendered,
            Err(error) => {
                let result = Err(error);
                record_email_send_result(&result);
                return result;
            }
        };
        let result = self.sender.send_rendered(&email.to, &rendered).await;
        record_email_send_result(&result);
        result
    }

    async fn send_email_change_notification(
        &self,
        email: EmailChangeNotificationEmail,
    ) -> std::result::Result<(), EmailError> {
        let rendered = match render_email_change_notification(&self.locale, &email.new_email) {
            Ok(rendered) => rendered,
            Err(error) => {
                let result = Err(error);
                record_email_send_result(&result);
                return result;
            }
        };
        let result = self.sender.send_rendered(&email.to, &rendered).await;
        record_email_send_result(&result);
        result
    }
}

// ── Factory ──────────────────────────────────────────────────────────────────

pub use rustok_auth::recovery_email::{
    EMAIL_VERIFICATION_TOKEN_TTL_SECS, PASSWORD_RESET_TOKEN_TTL_SECS,
};

/// Email-change confirmation challenges are short-lived and one-time.
pub const EMAIL_CHANGE_TOKEN_TTL_SECS: u64 = 30 * 60;

/// Tracks best-effort authentication email sends in the host runtime. The
/// registry remains installed after shutdown so a concurrent request cannot
/// create a fresh, unobserved registry while the drain is in progress.
struct AuthEmailTaskRegistry {
    state: Mutex<AuthEmailTaskState>,
    active_tasks: watch::Sender<usize>,
}

#[derive(Default)]
struct AuthEmailTaskState {
    closed: bool,
    handles: HashMap<Uuid, AbortHandle>,
}

impl AuthEmailTaskRegistry {
    fn new() -> Self {
        let (active_tasks, _receiver) = watch::channel(0);
        Self {
            state: Mutex::new(AuthEmailTaskState::default()),
            active_tasks,
        }
    }

    fn finish(&self, task_id: Uuid) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.handles.remove(&task_id).is_some() {
            self.active_tasks.send_replace(state.handles.len());
        }
    }

    fn close(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .closed = true;
    }

    fn abort_remaining(&self) -> usize {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for handle in state.handles.values() {
            handle.abort();
        }
        state.handles.len()
    }
}

/// Runs even when a task is cancelled before its first poll. Otherwise a
/// pre-poll abort would strand the registry's active count indefinitely.
struct AuthEmailTaskCompletion {
    registry: Arc<AuthEmailTaskRegistry>,
    task_id: Uuid,
}

impl Drop for AuthEmailTaskCompletion {
    fn drop(&mut self) {
        self.registry.finish(self.task_id);
    }
}

async fn wait_for_auth_email_idle(active: &mut watch::Receiver<usize>) {
    loop {
        if *active.borrow_and_update() == 0 {
            return;
        }
        if active.changed().await.is_err() {
            return;
        }
    }
}

/// Cooperatively waits for accepted auth sends after host shutdown. A bounded
/// timeout aborts blocked sends; this is not durable delivery across crashes.
pub(crate) async fn drain_auth_email_tasks(ctx: &ServerRuntimeContext) -> bool {
    let registry = ctx.shared_get_or_insert_with(|| Arc::new(AuthEmailTaskRegistry::new()));
    let mut active = registry.active_tasks.subscribe();
    registry.close();
    let pending = *active.borrow();
    if pending == 0 {
        return true;
    }

    tracing::info!(pending, "Waiting for in-flight auth email deliveries");
    if tokio::time::timeout(
        Duration::from_secs(5),
        wait_for_auth_email_idle(&mut active),
    )
    .await
    .is_err()
    {
        let aborted = registry.abort_remaining();
        tracing::warn!(
            aborted,
            error_code = "auth_email_shutdown_timeout",
            "Timed out draining auth email deliveries; cancelling remaining tasks"
        );
        if tokio::time::timeout(
            Duration::from_secs(1),
            wait_for_auth_email_idle(&mut active),
        )
        .await
        .is_err()
        {
            tracing::warn!(
                error_code = "auth_email_shutdown_cancellation_timeout",
                "Some cancelled auth email tasks did not finish during shutdown"
            );
        }
        return false;
    }
    true
}

/// Dispatches a tracked best-effort email task. Return a normal Tokio join
/// handle for existing callers, but retain independent cancellation ownership
/// even if those callers drop their handles. The shutdown fence is serialized
/// with task registration by the same registry mutex.
pub fn spawn_auth_email_task<F, Fut>(
    ctx: &ServerRuntimeContext,
    task_name: &'static str,
    future_factory: F,
) -> tokio::task::JoinHandle<()>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = std::result::Result<(), EmailError>> + Send + 'static,
{
    spawn_email_task(ctx, task_name, None, future_factory)
}

/// Credentials are checked at dispatch, not at task registration. JWTs are
/// revalidated against the current keyring; opaque challenges carry the
/// committed deadline. Never log the credential.
enum RecoveryEmailCredential {
    PasswordReset {
        config: crate::auth::AuthConfig,
        token: String,
        recipient: String,
    },
    Verification {
        config: crate::auth::AuthConfig,
        token: String,
        recipient: String,
    },
    EmailChange {
        tenant_id: Uuid,
        user_id: Uuid,
        recipient: String,
        token_hash: String,
        expires_at: DateTime<Utc>,
    },
}

fn recovery_email_deadline_live(
    verified_at: DateTime<Utc>,
    observed_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> bool {
    verified_at <= observed_at && observed_at < expires_at
}

// Revalidate the exact signed credential after the final asynchronous gate.
fn recovery_email_key_is_current(
    credential: &RecoveryEmailCredential,
    expires_at: DateTime<Utc>,
) -> bool {
    match credential {
        RecoveryEmailCredential::PasswordReset { config, token, .. } => {
            crate::auth::decode_password_reset_token(config, token)
                .is_ok_and(|claims| claims.expires_at == expires_at)
        }
        RecoveryEmailCredential::Verification { config, token, .. } => {
            crate::auth::decode_email_verification_token(config, token)
                .is_ok_and(|claims| claims.expires_at == expires_at)
        }
        RecoveryEmailCredential::EmailChange { .. } => true,
    }
}

async fn recovery_email_admitted(
    db: &sea_orm::DatabaseConnection,
    credential: &RecoveryEmailCredential,
) -> bool {
    // Fail fast on a local fault. The authoritative durable observation
    // belongs after the potentially blocking account/challenge reads.
    if rustok_auth::application_clock::check_local().is_err() {
        return false;
    }
    let window = match credential {
        RecoveryEmailCredential::PasswordReset {
            config,
            token,
            recipient,
        } => {
            let Ok(claims) = crate::auth::decode_password_reset_token(config, token) else {
                return false;
            };
            let Ok(Some(user)) = users::Entity::find_by_id(claims.user_id)
                .inner_join(tenant_rows::Entity)
                .filter(tenant_rows::Column::IsActive.eq(true))
                .filter(users::Column::TenantId.eq(claims.tenant_id))
                .one(db)
                .await
            else {
                return false;
            };
            if recipient != &claims.sub
                || !user.is_active()
                || !user.matches_recovery_identity(
                    claims.tenant_id,
                    claims.user_id,
                    &claims.sub,
                    claims.recovery_revision,
                )
                || !crate::auth::password_reset_credential_matches(
                    config,
                    &user.password_hash,
                    &claims.credential_fingerprint,
                )
            {
                return false;
            }
            Some((None, claims.expires_at))
        }
        RecoveryEmailCredential::Verification {
            config,
            token,
            recipient,
        } => {
            let Ok(claims) = crate::auth::decode_email_verification_token(config, token) else {
                return false;
            };
            let Ok(Some(user)) = users::Entity::find_by_id(claims.user_id)
                .inner_join(tenant_rows::Entity)
                .filter(tenant_rows::Column::IsActive.eq(true))
                .filter(users::Column::TenantId.eq(claims.tenant_id))
                .one(db)
                .await
            else {
                return false;
            };
            if recipient != &claims.sub
                || !user.is_active()
                || user.is_email_verified()
                || !user.matches_recovery_identity(
                    claims.tenant_id,
                    claims.user_id,
                    &claims.sub,
                    claims.recovery_revision,
                )
            {
                return false;
            }
            Some((None, claims.expires_at))
        }
        RecoveryEmailCredential::EmailChange {
            tenant_id,
            user_id,
            recipient,
            token_hash,
            expires_at,
        } => {
            match super::auth_email_change::pending_email_change_window(
                db, *tenant_id, *user_id, recipient, token_hash,
            )
            .await
            {
                Ok(Some((created_at, stored))) => {
                    Some((Some(created_at), (*expires_at).min(stored)))
                }
                _ => None,
            }
        }
    };
    let Some((not_before, expires_at)) = window else {
        return false;
    };
    // Independently persist the final database-corroborated observation.
    // No domain transaction or business row lock is held during this wait.
    let Ok(verified_at) = rustok_auth::application_clock::admit_now(db).await else {
        return false;
    };
    if verified_at >= expires_at || not_before.is_some_and(|created_at| verified_at < created_at) {
        return false;
    }
    // The clock admission itself can wait. Revalidate the live JWT key
    // gate after that last async step and retain the original deadline.
    let still_valid = recovery_email_key_is_current(credential, expires_at);
    let observed_at = Utc::now();
    still_valid
        && rustok_auth::application_clock::check_local().is_ok()
        && recovery_email_deadline_live(verified_at, observed_at, expires_at)
}

async fn admit_auth_email_with_budget(
    budget: Duration,
    admission: impl std::future::Future<Output = bool>,
) -> bool {
    tokio::time::timeout(budget, admission)
        .await
        .unwrap_or(false)
}

fn spawn_email_task<F, Fut>(
    ctx: &ServerRuntimeContext,
    task_name: &'static str,
    credential: Option<RecoveryEmailCredential>,
    future_factory: F,
) -> tokio::task::JoinHandle<()>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = std::result::Result<(), EmailError>> + Send + 'static,
{
    let db = ctx.db_clone();
    let stop_handle = crate::services::app_lifecycle::StopHandle::ensure(ctx);
    let registry = ctx.shared_get_or_insert_with(|| Arc::new(AuthEmailTaskRegistry::new()));
    let mut state = registry
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if stop_handle.is_stopping() || state.closed {
        drop(state);
        record_email_send_skipped();
        tracing::warn!(
            task = task_name,
            "Server runtime is stopping; skipping background email delivery"
        );
        return tokio::spawn(std::future::ready(()));
    }

    let task_id = Uuid::new_v4();
    let completion = AuthEmailTaskCompletion {
        registry: Arc::clone(&registry),
        task_id,
    };
    let handle = tokio::spawn(async move {
        use futures_util::FutureExt;
        use std::panic::AssertUnwindSafe;
        let _completion = completion;

        // Include future construction in the panic boundary: FnOnce itself
        // can panic before returning the asynchronous operation.
        let result = AssertUnwindSafe(async move {
            if let Some(credential) = credential {
                // A blocked database or clock admission must not keep recovery
                // credentials and task registrations alive indefinitely.
                if !admit_auth_email_with_budget(
                    AUTH_EMAIL_ADMISSION_TIMEOUT,
                    recovery_email_admitted(&db, &credential),
                )
                .await
                {
                    return None;
                }
            }
            Some(future_factory().await)
        })
        .catch_unwind()
        .await;
        match result {
            Ok(None) => {
                record_email_send_skipped();
                tracing::warn!(
                    task = task_name,
                    error_code = "auth_email_credential_not_admitted",
                    "Skipping recovery email without a currently admissible credential"
                );
            }
            Ok(Some(Ok(()))) => {
                tracing::debug!(task = task_name, "Background email operation completed");
            }
            Ok(Some(Err(error))) => {
                let error_code = match error {
                    EmailError::SmtpTemporaryRefusal => "email.smtp_temporary_refusal",
                    EmailError::SmtpPermanentRefusal => "email.smtp_permanent_refusal",
                    EmailError::Send(_) => "email.smtp_outcome_unknown",
                    _ => "auth_email_delivery_failed",
                };
                tracing::warn!(
                    task = task_name,
                    error_code,
                    "Background email delivery failed"
                );
            }
            Err(_) => {
                tracing::error!(
                    task = task_name,
                    "Background email delivery panicked unexpectedly"
                );
            }
        }
    });
    state.handles.insert(task_id, handle.abort_handle());
    registry.active_tasks.send_replace(state.handles.len());
    handle
}

/// Spawns a monitored background task to deliver a password reset email.
pub fn spawn_password_reset_email(
    ctx: &ServerRuntimeContext,
    email_service: Box<dyn BuiltInAuthEmailSender>,
    recipient: String,
    reset_url: String,
    config: &crate::auth::AuthConfig,
    token: String,
) -> tokio::task::JoinHandle<()> {
    let credential = RecoveryEmailCredential::PasswordReset {
        config: config.clone(),
        token,
        recipient: recipient.clone(),
    };
    spawn_email_task(
        ctx,
        "send_password_reset",
        Some(credential),
        move || async move {
            email_service
                .send_password_reset(PasswordResetEmail {
                    to: recipient,
                    reset_url,
                })
                .await
        },
    )
}

/// Spawns a monitored background task to deliver an email verification email.
pub fn spawn_email_verification_send(
    ctx: &ServerRuntimeContext,
    email_service: Box<dyn BuiltInAuthEmailSender>,
    recipient: String,
    verification_token: String,
    tenant_id: Uuid,
    config: &crate::auth::AuthConfig,
) -> tokio::task::JoinHandle<()> {
    let credential = RecoveryEmailCredential::Verification {
        config: config.clone(),
        token: verification_token.clone(),
        recipient: recipient.clone(),
    };
    let email_ctx = ctx.clone();
    spawn_email_task(
        ctx,
        "send_email_verification",
        Some(credential),
        move || async move {
            let tenant = crate::models::tenants::Entity::find_by_id(tenant_id)
                .one(email_ctx.db())
                .await
                .map_err(|error| EmailError::Build(error.to_string()))?
                .ok_or_else(|| EmailError::Build("Verification tenant was not found".into()))?;
            let verification_url =
                email_verification_url(&email_ctx, &verification_token, &tenant.slug)
                    .map_err(|error| EmailError::Build(error.to_string()))?;
            email_service
                .send_email_verification(EmailVerificationEmail {
                    to: recipient,
                    verification_token,
                    verification_url,
                })
                .await
        },
    )
}

/// Spawns a monitored email-change confirmation message.
pub fn spawn_email_change_confirmation_send(
    ctx: &ServerRuntimeContext,
    email_service: Box<dyn BuiltInAuthEmailSender>,
    recipient: String,
    token: String,
    expires_at: DateTime<Utc>,
    tenant_id: Uuid,
    user_id: Uuid,
) -> tokio::task::JoinHandle<()> {
    let credential = RecoveryEmailCredential::EmailChange {
        tenant_id,
        user_id,
        recipient: recipient.clone(),
        token_hash: crate::auth::hash_refresh_token(&token),
        expires_at,
    };
    spawn_email_task(
        ctx,
        "send_email_change_confirmation",
        Some(credential),
        move || async move {
            email_service
                .send_email_change_confirmation(EmailChangeConfirmationEmail {
                    to: recipient,
                    token,
                })
                .await
        },
    )
}

/// Spawns a monitored notification to the previously verified mailbox.
pub fn spawn_email_change_notification_send(
    ctx: &ServerRuntimeContext,
    email_service: Box<dyn BuiltInAuthEmailSender>,
    recipient: String,
    new_email: String,
) -> tokio::task::JoinHandle<()> {
    spawn_auth_email_task(ctx, "send_email_change_notification", move || async move {
        email_service
            .send_email_change_notification(EmailChangeNotificationEmail {
                to: recipient,
                new_email,
            })
            .await
    })
}

/// Sticky per-runtime choice, elected only by explicit host composition.
pub(crate) struct DurableRecoveryEmailAdmission;

/// Return whether the durable route owns this request. Even a refused or
/// unconfirmed owner commit must not fall through to the legacy sender.
async fn admit_selected_recovery_email(
    ctx: &ServerRuntimeContext,
    user: &users::Model,
    locale: &str,
    purpose: rustok_auth::recovery_email::RecoveryEmailPurpose,
    requested_at: DateTime<Utc>,
) -> bool {
    use rustok_auth::recovery_email::{
        RecoveryEmailListenerBinding, RecoveryEmailRequest, admit_recovery_email_intent,
    };
    if !ctx.shared_contains::<DurableRecoveryEmailAdmission>() {
        // The immutable deployment choice is already authoritative even if
        // composition has not published its marker/binding yet. Never start a
        // legacy effect on a configured durable host during a failed startup.
        return (ctx.settings().email.durable_auth_recovery_enabled
            && !ctx.settings().runtime.is_registry_only())
            || ctx
                .shared_get::<Arc<rustok_core::ModuleRuntimeExtensions>>()
                .is_some_and(|extensions| {
                    extensions.get::<RecoveryEmailListenerBinding>().is_some()
                });
    }
    if ctx
        .shared_get::<crate::services::stop_handle::StopHandle>()
        .is_some_and(|stop| stop.is_stopping())
    {
        return true;
    }
    let Ok(locale) = rustok_api::locale::RuntimeLocale::new(locale) else {
        tracing::warn!(
            error_code = "auth_recovery_email_locale_invalid",
            "Recovery email admission refused"
        );
        return true;
    };
    let events = crate::services::event_bus::transactional_event_bus_from_context(ctx);
    let request = RecoveryEmailRequest {
        tenant_id: user.tenant_id,
        user_id: user.id,
        recovery_revision: user.recovery_revision,
        purpose,
        locale,
        requested_at,
    };
    if let Err(error) = admit_recovery_email_intent(ctx.db(), &events, request).await {
        // Auth's admission error has fixed, credential-free variants. Never
        // retry a potentially committed intent or reveal account existence.
        tracing::warn!(error_code = "auth_recovery_email_admission_unconfirmed", %error,
            "Recovery email admission could not be confirmed");
    }
    true
}

/// Common public-request boundary for both recovery purposes. Capture the
/// corroborated clock before lookup, preserve the timing mask even when the
/// tenant is inactive, and do not expose account-dependent preparation errors.
pub(crate) async fn request_recovery_email_runtime(
    ctx: &ServerRuntimeContext,
    config: &crate::auth::AuthConfig,
    tenant_id: Uuid,
    address: &str,
    locale: &str,
    purpose: rustok_auth::recovery_email::RecoveryEmailPurpose,
) -> std::result::Result<(), super::auth_lifecycle::AuthLifecycleError> {
    use super::auth_lifecycle::AuthLifecycleError;
    use rustok_auth::recovery_email::RecoveryEmailPurpose;
    let requested_at = rustok_auth::application_clock::admit_now(ctx.db()).await?;
    let tenant = tenant_rows::Entity::find_by_id(tenant_id)
        .filter(tenant_rows::Column::IsActive.eq(true))
        .one(ctx.db())
        .await
        .map_err(AuthLifecycleError::from)?;
    let user = match (tenant.is_some(), rustok_auth::normalize_email(address)) {
        (true, Ok(email)) => users::Entity::find_by_email(ctx.db(), tenant_id, &email)
            .await
            .map_err(AuthLifecycleError::from)?,
        _ => None,
    };
    crate::auth::mask_auth_lookup_timing()
        .await
        .map_err(AuthLifecycleError::from)?;
    let (Some(tenant), Some(user)) = (tenant, user.filter(users::Model::is_active)) else {
        return Ok(());
    };
    if admit_selected_recovery_email(ctx, &user, locale, purpose, requested_at).await {
        return Ok(());
    }
    match purpose {
        RecoveryEmailPurpose::PasswordReset => {
            let prepared = (|| {
                let deadline = requested_at
                    .checked_add_signed(chrono::Duration::seconds(
                        PASSWORD_RESET_TOKEN_TTL_SECS as i64,
                    ))
                    .ok_or(Error::InternalServerError)?;
                let token = crate::auth::encode_password_reset_token_bounded(
                    config,
                    &user,
                    PASSWORD_RESET_TOKEN_TTL_SECS,
                    Some(deadline),
                )?;
                let service = email_service_from_ctx(ctx, locale)?;
                let url = password_reset_url(ctx, &token, &tenant.slug)?;
                Ok::<_, Error>((service, url, token))
            })();
            match prepared {
                Ok((service, url, token)) => {
                    let _task =
                        spawn_password_reset_email(ctx, service, user.email, url, config, token);
                }
                Err(_) => tracing::warn!(
                    error_code = "password_reset_preparation_failed",
                    "Password reset email could not be prepared"
                ),
            }
        }
        RecoveryEmailPurpose::EmailVerification => {
            spawn_email_verification_at(ctx, config, &user, locale, requested_at);
        }
    }
    Ok(())
}

/// Best-effort post-commit verification for registration and administrative
/// account changes. Failure cannot undo an already committed account mutation.
pub async fn spawn_email_verification(
    ctx: &ServerRuntimeContext,
    config: &crate::auth::AuthConfig,
    user: &users::Model,
    locale: &str,
) {
    if !user.is_active() || user.is_email_verified() {
        return;
    }
    let Ok(requested_at) = rustok_auth::application_clock::admit_now(ctx.db()).await else {
        tracing::warn!(
            error_code = "email_verification_clock_unavailable",
            "Email verification request could not be admitted"
        );
        return;
    };
    if admit_selected_recovery_email(
        ctx,
        user,
        locale,
        rustok_auth::recovery_email::RecoveryEmailPurpose::EmailVerification,
        requested_at,
    )
    .await
    {
        return;
    }
    spawn_email_verification_at(ctx, config, user, locale, requested_at);
}

fn prepare_verification_token(
    config: &crate::auth::AuthConfig,
    user: &users::Model,
    requested_at: DateTime<Utc>,
) -> Option<String> {
    if !user.is_active() || user.is_email_verified() {
        return None;
    }
    let deadline = requested_at.checked_add_signed(chrono::Duration::seconds(
        EMAIL_VERIFICATION_TOKEN_TTL_SECS as i64,
    ))?;
    match crate::auth::encode_email_verification_token_bounded(
        config,
        user,
        EMAIL_VERIFICATION_TOKEN_TTL_SECS,
        Some(deadline),
    ) {
        Ok(token) => Some(token),
        Err(_) => {
            tracing::warn!(
                error_code = "email_verification_token_encode_failed",
                "Failed to encode email verification token"
            );
            None
        }
    }
}

fn spawn_email_verification_at(
    ctx: &ServerRuntimeContext,
    config: &crate::auth::AuthConfig,
    user: &users::Model,
    locale: &str,
    requested_at: DateTime<Utc>,
) {
    let Some(token) = prepare_verification_token(config, user, requested_at) else {
        return;
    };
    let email_service = match email_service_from_ctx(ctx, locale) {
        Ok(service) => service,
        Err(_) => {
            tracing::warn!(
                error_code = "email_verification_sender_unavailable",
                "Failed to prepare email verification sender"
            );
            return;
        }
    };
    let _task = spawn_email_verification_send(
        ctx,
        email_service,
        user.email.clone(),
        token,
        user.tenant_id,
        config,
    );
}

/// Build a localized built-in auth email sender from server runtime context.
///
/// `locale` is used to render localized built-in auth templates. The underlying SMTP transport is cached in
/// `shared_store` to reuse the connection pool.
///
/// Dispatches on `email.provider`:
/// - `smtp` (default) → localized SMTP adapter over cached `SmtpEmailSender`
/// - `none` → `EmailService::Disabled`
pub fn auth_email_delivery_enabled(ctx: &ServerRuntimeContext) -> bool {
    let settings = ctx.settings();
    settings.email.enabled && matches!(settings.email.provider, EmailProvider::Smtp)
}

fn smtp_sender_from_ctx(
    ctx: &ServerRuntimeContext,
) -> Result<Option<Arc<rustok_email::SmtpEmailSender>>> {
    if !auth_email_delivery_enabled(ctx) {
        return Ok(None);
    }
    if let Some(shared) = ctx.shared_get::<SharedSmtpEmailService>() {
        return Ok(Some(shared.0));
    }

    let settings = &ctx.settings().email;
    let config = rustok_email::EmailConfig {
        enabled: settings.enabled,
        smtp: rustok_email::SmtpConfig {
            host: settings.smtp.host.clone(),
            port: settings.smtp.port,
            username: settings.smtp.username.clone(),
            password: settings.smtp.password.clone(),
        },
        from: settings.from.clone(),
        reset_base_url: settings.reset_base_url.clone(),
    };
    let service = match &settings.smtp.ca_pem {
        Some(pem) => EmailService::from_config_with_ca(&config, pem.as_bytes()),
        None => EmailService::from_config(&config),
    }
    .map_err(email_err)?;
    let EmailService::Smtp(sender) = service else {
        return Ok(None);
    };
    let shared = ctx.shared_get_or_insert(SharedSmtpEmailService(Arc::new(*sender)));
    Ok(Some(shared.0))
}

/// Readiness checks use the same configured sender as the actual auth path.
/// The health controller supplies the overall timeout and circuit guard.
pub(crate) async fn check_email_backend(
    ctx: &ServerRuntimeContext,
) -> std::result::Result<(), String> {
    let sender = smtp_sender_from_ctx(ctx)
        .map_err(|_| "SMTP transport configuration is invalid".to_string())?
        .ok_or_else(|| "SMTP provider is disabled".to_string())?;
    sender
        .check_connection()
        .await
        .map_err(|_| "SMTP connection probe failed".to_string())
}

pub fn email_service_from_ctx(
    ctx: &ServerRuntimeContext,
    locale: &str,
) -> Result<Box<dyn BuiltInAuthEmailSender>> {
    match smtp_sender_from_ctx(ctx)? {
        Some(sender) => Ok(Box::new(TemplatedSmtpMailerAdapter::new(sender, locale))),
        None => Ok(Box::new(DisabledBuiltInAuthEmailSender)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn explicitly_selected_recovery_admission_never_falls_back_to_legacy_sender() {
        use crate::models::{tenants, users};
        use rustok_auth::recovery_email::RecoveryEmailPurpose;
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{ActiveModelTrait, ConnectionTrait, Statement};

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Recovery tenant", "durable-recovery")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "recovery@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let ctx = crate::services::event_bus::outbox_test_context(db.clone(), Default::default());
        let config = crate::auth::test_auth_config("durable-recovery-request-test".to_string());
        ctx.shared_insert(DurableRecoveryEmailAdmission);
        let requested_at = rustok_auth::application_clock::admit_now(&db)
            .await
            .unwrap();
        for purpose in [
            RecoveryEmailPurpose::PasswordReset,
            RecoveryEmailPurpose::EmailVerification,
        ] {
            assert!(
                admit_selected_recovery_email(&ctx, &user, "ru-RU", purpose, requested_at).await
            );
        }
        let count = |table: &'static str| {
            let db = db.clone();
            async move {
                db.query_one_raw(Statement::from_string(
                    sea_orm::DbBackend::Sqlite,
                    format!("SELECT COUNT(*) AS total FROM {table}"),
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<i64>("", "total")
                .unwrap()
            }
        };
        assert_eq!(count("auth_recovery_email_intents").await, 2);
        assert_eq!(count("sys_events").await, 2);
        assert!(!ctx.shared_contains::<Arc<AuthEmailTaskRegistry>>());

        // With no selected writer the owner rolls back; the public request
        // still has its generic response and cannot start a detached send.
        let unavailable = ServerRuntimeContext::new(db.clone(), Default::default());
        unavailable.shared_insert(DurableRecoveryEmailAdmission);
        request_recovery_email_runtime(
            &unavailable,
            &config,
            tenant.id,
            &user.email,
            "en",
            RecoveryEmailPurpose::PasswordReset,
        )
        .await
        .unwrap();
        spawn_email_verification(&unavailable, &config, &user, "en").await;
        assert!(!unavailable.shared_contains::<Arc<AuthEmailTaskRegistry>>());
        let row = unavailable
            .db()
            .query_one_raw(Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT COUNT(*) AS total FROM auth_recovery_email_intents",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "total").unwrap(), 2);

        // Even a working writer must not admit work or launch a legacy
        // sender before the configured durable composition is confirmed.
        let mut settings = crate::common::settings::RustokSettings::default();
        settings.email.durable_auth_recovery_enabled = true;
        let configuring = crate::services::event_bus::outbox_test_context(db.clone(), settings);
        request_recovery_email_runtime(
            &configuring,
            &config,
            tenant.id,
            &user.email,
            "en",
            RecoveryEmailPurpose::PasswordReset,
        )
        .await
        .unwrap();
        spawn_email_verification(&configuring, &config, &user, "en").await;
        assert!(!configuring.shared_contains::<Arc<AuthEmailTaskRegistry>>());
        assert_eq!(count("auth_recovery_email_intents").await, 2);
        assert_eq!(count("sys_events").await, 2);
    }

    #[tokio::test]
    async fn verification_request_preserves_original_deadline_and_masks_signing_failure() {
        use crate::models::{tenants, users};
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::ActiveModelTrait;

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Verification tenant", "verify-signing")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "verify@example.com", "hash")
            .insert(&db)
            .await
            .unwrap();
        let config = crate::auth::test_auth_config(
            "verification-request-signing-failure-test-secret".to_string(),
        );
        let requested_at = Utc::now() - chrono::Duration::minutes(5);
        let token = prepare_verification_token(&config, &user, requested_at)
            .expect("healthy signer prepares a verification token");
        let claims = crate::auth::decode_email_verification_token(&config, &token).unwrap();
        assert_eq!(
            claims.expires_at.timestamp(),
            requested_at.timestamp() + EMAIL_VERIFICATION_TOKEN_TTL_SECS as i64
        );
        let expired = Utc::now() - chrono::Duration::days(2);
        assert!(prepare_verification_token(&config, &user, expired).is_none());

        let (unleased, _publisher) = config
            .into_cluster_jwt(1)
            .expect("prepare runtime without granting a signing lease");
        assert!(prepare_verification_token(&unleased, &user, requested_at).is_none());
    }

    #[tokio::test]
    async fn auth_email_admission_fails_closed_on_timeout_or_denial() {
        assert!(admit_auth_email_with_budget(Duration::from_secs(1), async { true }).await);
        assert!(!admit_auth_email_with_budget(Duration::from_secs(1), async { false }).await);
        assert!(
            !admit_auth_email_with_budget(
                Duration::from_millis(20),
                std::future::pending::<bool>(),
            )
            .await
        );
    }

    #[test]
    fn email_verification_url_uses_configured_origin_and_tenant_slug() {
        let url = email_verification_url_from_base(
            "https://admin.example.test/control/reset-password?legacy=ignored",
            "verification-token",
            "tenant-green",
        )
        .unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        assert_eq!(parsed.path(), "/control/verify-email");
        let query: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(
            query.get("token").map(String::as_str),
            Some("verification-token")
        );
        assert_eq!(
            query.get("tenant").map(String::as_str),
            Some("tenant-green")
        );
        assert!(!query.contains_key("legacy"));
    }

    #[test]
    fn password_reset_url_keeps_token_and_adds_tenant_slug() {
        let url = add_tenant_to_password_reset_url(
            "https://admin.example.com/reset-password?token=reset-token",
            "tenant-blue",
        )
        .unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        let query: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(query.get("token").map(String::as_str), Some("reset-token"));
        assert_eq!(query.get("tenant").map(String::as_str), Some("tenant-blue"));
    }

    #[test]
    fn recovery_links_reject_non_web_origins_and_replace_stale_credentials() {
        for base in [
            "javascript:alert(1)",
            "ftp://example.test/reset",
            "https://user:secret@example.test/reset",
        ] {
            assert!(email_verification_url_from_base(base, "token", "tenant").is_err());
            assert!(password_reset_url_from_base(base, "token", "tenant").is_err());
        }
        let result = password_reset_url_from_base(
            "https://example.test/reset?token=old&tenant=old&lang=ru#stale",
            "current",
            "new",
        )
        .unwrap();
        assert_eq!(
            result,
            "https://example.test/reset?lang=ru&token=current&tenant=new"
        );
    }

    #[test]
    fn auth_html_escapes_dynamic_values_once_in_both_locales() {
        for locale in ["en", "ru"] {
            let url = "https://example.test/reset?token=t&tenant=demo";
            let reset = render_password_reset(locale, url).unwrap();
            assert!(reset.html.contains("token=t&amp;tenant=demo"));
            assert!(reset.text.contains(url));
            let verification = render_email_verification(locale, "<tag>&", url).unwrap();
            assert!(verification.html.contains("&lt;tag&gt;&amp;"));
            assert!(verification.html.contains("token=t&amp;tenant=demo"));
            assert!(!verification.html.contains("&amp;amp;"));
            assert!(verification.text.contains("<tag>&"));
            let confirmation = render_email_change_confirmation(locale, "<tag>&").unwrap();
            assert!(confirmation.html.contains("&lt;tag&gt;&amp;"));
            assert!(confirmation.text.contains("<tag>&"));
        }
    }

    #[test]
    fn verification_debug_omits_recipient_and_credentials() {
        let email = EmailVerificationEmail {
            to: "private@example.test".into(),
            verification_token: "private-token".into(),
            verification_url: "https://example.test/verify?token=private-token".into(),
        };
        let debug = format!("{email:?}");
        assert!(!debug.contains("private@example.test"));
        assert!(!debug.contains("private-token"));
    }

    #[test]
    fn render_password_reset_en_contains_url() {
        let rendered = render_password_reset("en", "https://example.com/reset?token=abc").unwrap();
        assert!(
            rendered
                .html
                .contains("https://example.com/reset?token=abc")
        );
        assert!(
            rendered
                .text
                .contains("https://example.com/reset?token=abc")
        );
        assert!(!rendered.subject.is_empty());
    }

    #[test]
    fn render_password_reset_ru_contains_url() {
        let rendered = render_password_reset("ru", "https://example.com/reset?token=xyz").unwrap();
        assert!(
            rendered
                .html
                .contains("https://example.com/reset?token=xyz")
        );
        assert!(
            rendered
                .text
                .contains("https://example.com/reset?token=xyz")
        );
        assert!(!rendered.subject.is_empty());
    }

    #[test]
    fn render_password_reset_unknown_locale_falls_back_to_en() {
        let en = render_password_reset("en", "https://x.com/r").unwrap();
        let de = render_password_reset("de", "https://x.com/r").unwrap();
        assert_eq!(
            en.subject, de.subject,
            "unknown locale should fall back to English subject"
        );
    }

    #[test]
    fn render_password_reset_ru_subject_is_non_empty() {
        let rendered = render_password_reset("ru", "https://x.com/r").unwrap();
        assert!(!rendered.subject.trim().is_empty());
    }

    #[test]
    fn render_password_reset_regional_russian_locale_uses_russian_templates() {
        let base = render_password_reset("ru", "https://x.com/r").unwrap();
        let regional = render_password_reset("ru-RU", "https://x.com/r").unwrap();

        assert_eq!(regional.subject, base.subject);
        assert_eq!(regional.text, base.text);
        assert_eq!(regional.html, base.html);
    }

    #[test]
    fn auth_email_locale_matches_the_primary_language_not_a_prefix() {
        let en = render_password_reset("en", "https://example.test/reset").unwrap();
        for locale in ["ruby", "russian", "rus", "ruin"] {
            let rendered = render_password_reset(locale, "https://example.test/reset").unwrap();
            assert_eq!(rendered.subject, en.subject, "{locale} is not Russian");
        }

        let ru = render_password_reset("ru", "https://example.test/reset").unwrap();
        for locale in ["RU", "RU-RU", "ru_RU"] {
            let rendered = render_password_reset(locale, "https://example.test/reset").unwrap();
            assert_eq!(rendered.subject, ru.subject, "{locale} is Russian");
        }
    }

    #[test]
    fn render_email_verification_en_contains_token() {
        let rendered = render_email_verification(
            "en",
            "verify-token-123",
            "https://admin.example.test/verify-email?token=verify-token-123&tenant=demo",
        )
        .unwrap();
        assert!(rendered.html.contains("verify-token-123"));
        assert!(rendered.text.contains("verify-token-123"));
        assert!(rendered.html.contains(
            "https://admin.example.test/verify-email?token=verify-token-123&amp;tenant=demo"
        ));
        assert!(rendered.text.contains(
            "https://admin.example.test/verify-email?token=verify-token-123&tenant=demo"
        ));
        assert!(!rendered.subject.is_empty());
    }

    #[test]
    fn render_email_verification_ru_contains_token() {
        let rendered = render_email_verification(
            "ru",
            "verify-token-xyz",
            "https://admin.example.test/verify-email?token=verify-token-xyz&tenant=demo",
        )
        .unwrap();
        assert!(rendered.html.contains("verify-token-xyz"));
        assert!(rendered.text.contains("verify-token-xyz"));
        assert!(!rendered.subject.is_empty());
    }

    #[test]
    fn render_email_verification_unknown_locale_falls_back_to_en() {
        let en = render_email_verification(
            "en",
            "verify-token",
            "https://admin.example.test/verify-email?token=verify-token&tenant=demo",
        )
        .unwrap();
        let de = render_email_verification(
            "de",
            "verify-token",
            "https://admin.example.test/verify-email?token=verify-token&tenant=demo",
        )
        .unwrap();
        assert_eq!(
            en.subject, de.subject,
            "unknown locale should fall back to English subject"
        );
    }

    #[test]
    fn render_email_verification_regional_russian_locale_uses_russian_templates() {
        let base = render_email_verification(
            "ru",
            "verify-token",
            "https://admin.example.test/verify-email?token=verify-token&tenant=demo",
        )
        .unwrap();
        let regional = render_email_verification(
            "ru-RU",
            "verify-token",
            "https://admin.example.test/verify-email?token=verify-token&tenant=demo",
        )
        .unwrap();

        assert_eq!(regional.subject, base.subject);
        assert_eq!(regional.text, base.text);
        assert_eq!(regional.html, base.html);
    }

    #[test]
    fn render_email_change_confirmation_uses_token_in_both_locales() {
        let en_token = "a".repeat(64);
        let ru_token = "b".repeat(64);
        let en = render_email_change_confirmation("en", &en_token).unwrap();
        let ru = render_email_change_confirmation("ru-RU", &ru_token).unwrap();
        assert!(en.text.contains(en_token.as_str()));
        assert!(en.html.contains(en_token.as_str()));
        assert!(ru.text.contains(ru_token.as_str()));
        assert!(ru.html.contains(ru_token.as_str()));
        assert_ne!(en.subject, ru.subject);
    }

    #[test]
    fn render_email_change_notification_escapes_html_content() {
        let rendered = render_email_change_notification("en", "new&<script>@example.test").unwrap();
        assert!(rendered.text.contains("new&<script>@example.test"));
        assert!(
            rendered
                .html
                .contains("new&amp;&lt;script&gt;@example.test")
        );
        assert!(!rendered.html.contains("<script>"));
        assert!(!rendered.subject.trim().is_empty());
    }

    #[tokio::test]
    async fn disabled_email_sender_records_skipped_metric() {
        let sender = DisabledBuiltInAuthEmailSender;
        let before = email_delivery_metrics_snapshot();

        sender
            .send_password_reset(PasswordResetEmail {
                to: "user@example.test".to_string(),
                reset_url: "https://example.test/reset?token=t".to_string(),
            })
            .await
            .unwrap();
        sender
            .send_email_verification(EmailVerificationEmail {
                to: "user@example.test".to_string(),
                verification_token: "verify-token".to_string(),
                verification_url:
                    "https://admin.example.test/verify-email?token=verify-token&tenant=demo"
                        .to_string(),
            })
            .await
            .unwrap();
        sender
            .send_email_change_confirmation(EmailChangeConfirmationEmail {
                to: "new@example.test".to_string(),
                token: "email-change-token".to_string(),
            })
            .await
            .unwrap();
        sender
            .send_email_change_notification(EmailChangeNotificationEmail {
                to: "old@example.test".to_string(),
                new_email: "new@example.test".to_string(),
            })
            .await
            .unwrap();

        let after = email_delivery_metrics_snapshot();
        assert_eq!(after.skipped_total, before.skipped_total + 4);
        assert_eq!(after.success_total, before.success_total);
        assert_eq!(after.failure_total, before.failure_total);
    }

    #[test]
    fn recovery_email_deadline_is_exclusive_and_rejects_backwards_observation() {
        let verified = DateTime::<Utc>::from_timestamp(1_700_000_000, 0).unwrap();
        let expiry = verified + chrono::Duration::seconds(1);
        assert!(recovery_email_deadline_live(verified, verified, expiry));
        assert!(!recovery_email_deadline_live(verified, expiry, expiry));
        assert!(!recovery_email_deadline_live(
            verified,
            verified - chrono::Duration::milliseconds(1),
            expiry,
        ));
    }

    #[tokio::test]
    async fn recovery_email_dispatch_revalidates_account_and_clock() {
        use crate::common::settings::RustokSettings;
        use crate::models::{auth_email_change_requests, tenants};
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{ActiveModelTrait, ConnectionTrait, Set};

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Email tenant", "email-dispatch")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "owner@example.com", "old-hash")
            .insert(&db)
            .await
            .unwrap();
        let config = crate::auth::test_auth_config(
            "recovery-email-state-revalidation-test-secret".to_string(),
        );
        let reset = crate::auth::encode_password_reset_token(&config, &user, 900).unwrap();
        let verify = crate::auth::encode_email_verification_token(&config, &user, 900).unwrap();
        let reset_credential = |recipient: &str| RecoveryEmailCredential::PasswordReset {
            config: config.clone(),
            token: reset.clone(),
            recipient: recipient.to_string(),
        };
        let verify_credential = || RecoveryEmailCredential::Verification {
            config: config.clone(),
            token: verify.clone(),
            recipient: user.email.clone(),
        };
        let reset_expiry = crate::auth::decode_password_reset_token(&config, &reset)
            .unwrap()
            .expires_at;
        let verify_expiry = crate::auth::decode_email_verification_token(&config, &verify)
            .unwrap()
            .expires_at;
        assert!(recovery_email_key_is_current(
            &reset_credential(&user.email),
            reset_expiry
        ));
        assert!(recovery_email_key_is_current(
            &verify_credential(),
            verify_expiry
        ));
        assert!(!recovery_email_key_is_current(
            &reset_credential(&user.email),
            reset_expiry + chrono::Duration::seconds(1),
        ));
        assert!(!recovery_email_key_is_current(
            &RecoveryEmailCredential::Verification {
                config: config.clone(),
                token: reset.clone(),
                recipient: user.email.clone(),
            },
            reset_expiry,
        ));
        let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
        let dispatch = |credential, expected| {
            let ctx = ctx.clone();
            async move {
                let (called_tx, mut called_rx) = tokio::sync::mpsc::channel(1);
                spawn_email_task(
                    &ctx,
                    "test_recovery",
                    Some(credential),
                    move || async move {
                        called_tx.send(()).await.unwrap();
                        Ok(())
                    },
                )
                .await
                .unwrap();
                assert_eq!(called_rx.try_recv().is_ok(), expected);
            }
        };
        dispatch(reset_credential(&user.email), true).await;
        dispatch(reset_credential("other@example.com"), false).await;
        dispatch(verify_credential(), true).await;

        // Exercise the opaque dispatch boundary with a real persisted
        // challenge. Neither the queued deadline nor the row may extend
        // the other. Deleting the exact challenge suppresses delivery.
        let now = Utc::now();
        let challenge = auth_email_change_requests::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            user_id: Set(user.id),
            current_email: Set(user.email.clone()),
            new_email: Set("new@example.com".to_string()),
            password_changed_at: Set(user.password_changed_at),
            recovery_revision: Set(Some(user.recovery_revision)),
            token_hash: Set("a".repeat(64)),
            expires_at: Set((now + chrono::Duration::minutes(5)).into()),
            created_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let opaque = |expires_at| RecoveryEmailCredential::EmailChange {
            tenant_id: tenant.id,
            user_id: user.id,
            recipient: challenge.new_email.clone(),
            token_hash: challenge.token_hash.clone(),
            expires_at,
        };
        dispatch(opaque(now + chrono::Duration::minutes(10)), true).await;
        dispatch(opaque(now - chrono::Duration::seconds(1)), false).await;
        auth_email_change_requests::ActiveModel {
            id: Set(challenge.id),
            created_at: Set((now + chrono::Duration::minutes(1)).into()),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        dispatch(opaque(now + chrono::Duration::minutes(10)), false).await;
        auth_email_change_requests::ActiveModel {
            id: Set(challenge.id),
            created_at: Set(now.into()),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        auth_email_change_requests::ActiveModel {
            id: Set(challenge.id),
            expires_at: Set((now - chrono::Duration::seconds(1)).into()),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        dispatch(opaque(now + chrono::Duration::minutes(10)), false).await;
        auth_email_change_requests::Entity::delete_by_id(challenge.id)
            .exec(&db)
            .await
            .unwrap();
        dispatch(opaque(now + chrono::Duration::minutes(10)), false).await;

        users::ActiveModel {
            id: Set(user.id),
            email_verified_at: Set(Some(Utc::now().into())),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        dispatch(verify_credential(), false).await;
        dispatch(reset_credential(&user.email), true).await;

        // Restoring the old hash must not resurrect either credential.
        for hash in ["new-hash", "old-hash"] {
            users::ActiveModel {
                id: Set(user.id),
                password_hash: Set(hash.to_string()),
                ..Default::default()
            }
            .update(&db)
            .await
            .unwrap();
            dispatch(reset_credential(&user.email), false).await;
        }
        // The clock failure fixture must retain a valid account/token;
        // a missing users table or stale revision would mask the clock gate.
        let current = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let fresh = crate::auth::encode_password_reset_token(&config, &current, 900).unwrap();
        let fresh_credential = || RecoveryEmailCredential::PasswordReset {
            config: config.clone(),
            token: fresh.clone(),
            recipient: current.email.clone(),
        };
        dispatch(fresh_credential(), true).await;
        db.execute_unprepared("DROP TABLE auth_application_clock")
            .await
            .unwrap();
        dispatch(fresh_credential(), false).await;
    }

    #[tokio::test]
    async fn verification_dispatch_rejects_stale_identity_and_accepts_current_identity() {
        use crate::common::settings::RustokSettings;
        use crate::models::tenants;
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{ActiveModelTrait, EntityTrait, Set};

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Email tenant", "verification-revision")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "before@example.com", "hash")
            .insert(&db)
            .await
            .unwrap();
        let config =
            crate::auth::test_auth_config("verification-revision-dispatch-secret".to_string());
        let stale_token =
            crate::auth::encode_email_verification_token(&config, &user, 900).unwrap();

        users::ActiveModel {
            id: Set(user.id),
            email: Set("after@example.com".to_string()),
            email_verified_at: Set(None),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        let current_user = users::Entity::find_by_id(user.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(current_user.recovery_revision > user.recovery_revision);
        let current_token =
            crate::auth::encode_email_verification_token(&config, &current_user, 900).unwrap();

        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let dispatch = |token: String, recipient: String| {
            let ctx = ctx.clone();
            let config = config.clone();
            async move {
                let (called_tx, mut called_rx) = tokio::sync::mpsc::channel(1);
                let handle = spawn_email_task(
                    &ctx,
                    "test_verification_revision",
                    Some(RecoveryEmailCredential::Verification {
                        config,
                        token,
                        recipient,
                    }),
                    move || async move {
                        called_tx.send(()).await.unwrap();
                        Ok(())
                    },
                );
                handle.await.unwrap();
                called_rx.try_recv().is_ok()
            }
        };
        assert!(
            !dispatch(stale_token, user.email.clone()).await,
            "a token bound to the old mailbox/recovery revision must not be dispatched"
        );
        assert!(
            dispatch(current_token, current_user.email.clone()).await,
            "a token bound to the settled account state must be dispatched"
        );
    }

    #[tokio::test]
    async fn spawn_auth_email_task_executes_and_logs() {
        use crate::common::settings::RustokSettings;
        use sea_orm::DatabaseConnection;

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let (called_tx, mut called_rx) = tokio::sync::mpsc::channel(1);

        let handle = spawn_auth_email_task(&ctx, "test_task", move || async move {
            called_tx.send(()).await.unwrap();
            Ok(())
        });

        handle.await.unwrap();
        assert!(called_rx.recv().await.is_some());
    }

    #[tokio::test]
    async fn shutdown_drains_detached_email_and_blocks_new_work() {
        use crate::common::settings::RustokSettings;
        use crate::services::app_lifecycle::StopHandle;
        use sea_orm::DatabaseConnection;

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        // Explicitly discard the returned handle, as real HTTP callers do.
        drop(spawn_auth_email_task(
            &ctx,
            "detached_send",
            move || async move {
                started_tx.send(()).expect("notify send started");
                release_rx.await.expect("release email");
                Ok(())
            },
        ));
        started_rx.await.expect("email started");

        StopHandle::ensure(&ctx).stop().await;
        let shutdown_ctx = ctx.clone();
        let drain = tokio::spawn(async move {
            drain_auth_email_tasks(&shutdown_ctx).await;
        });
        tokio::task::yield_now().await;
        assert!(!drain.is_finished(), "drain must await the detached send");

        let (late_tx, late_rx) = tokio::sync::oneshot::channel::<()>();
        spawn_auth_email_task(&ctx, "late_send", move || async move {
            if late_tx.send(()).is_err() {
                tracing::debug!("late auth email receiver already closed");
            }
            Ok(())
        })
        .await
        .expect("late spawn returns a completed handle");
        assert!(
            late_rx.await.is_err(),
            "a stopped host must reject new sends"
        );

        release_tx.send(()).expect("complete existing send");
        drain.await.expect("drain completes");
        let registry = ctx
            .shared_get::<Arc<AuthEmailTaskRegistry>>()
            .expect("registry");
        assert_eq!(
            registry.state.lock().expect("registry mutex").handles.len(),
            0
        );
    }

    #[tokio::test]
    async fn cancellation_before_first_poll_releases_auth_email_registration() {
        use crate::common::settings::RustokSettings;
        use sea_orm::DatabaseConnection;

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let handle = spawn_auth_email_task(&ctx, "cancelled_before_poll", || {
            std::future::pending::<std::result::Result<(), EmailError>>()
        });
        handle.abort();
        drop(handle.await);
        drain_auth_email_tasks(&ctx).await;
        let registry = ctx
            .shared_get::<Arc<AuthEmailTaskRegistry>>()
            .expect("registry");
        assert_eq!(
            registry.state.lock().expect("registry mutex").handles.len(),
            0
        );
    }

    #[tokio::test]
    async fn email_factory_panics_are_contained_and_registry_is_released() {
        use crate::common::settings::RustokSettings;
        use sea_orm::DatabaseConnection;

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let handle = spawn_auth_email_task(
            &ctx,
            "factory_panic",
            || -> std::future::Ready<std::result::Result<(), EmailError>> {
                panic!("deliberate factory panic");
            },
        );
        handle
            .await
            .expect("factory panic must be caught by the task");
        drain_auth_email_tasks(&ctx).await;
        let registry = ctx
            .shared_get::<Arc<AuthEmailTaskRegistry>>()
            .expect("registry");
        assert_eq!(
            registry.state.lock().expect("registry mutex").handles.len(),
            0
        );
    }

    #[tokio::test]
    async fn spawn_auth_email_task_skips_when_stopping() {
        use crate::common::settings::RustokSettings;
        use crate::services::app_lifecycle::StopHandle;
        use sea_orm::DatabaseConnection;

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let stop_handle = StopHandle::ensure(&ctx);
        stop_handle.stop().await;

        let (called_tx, mut called_rx) = tokio::sync::mpsc::channel(1);
        let handle = spawn_auth_email_task(&ctx, "test_stopping_task", move || async move {
            called_tx.send(()).await.unwrap();
            Ok(())
        });

        handle.await.unwrap();
        assert!(called_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn spawn_auth_email_task_catches_panics_cleanly() {
        use crate::common::settings::RustokSettings;
        use sea_orm::DatabaseConnection;

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let handle = spawn_auth_email_task(&ctx, "test_panicking_task", || async {
            panic!("deliberate panic for test");
            #[allow(unreachable_code)]
            Ok(())
        });

        // The join handle should resolve Ok(()) because the panic is caught inside the task
        let join_res = handle.await;
        assert!(join_res.is_ok());
    }
}
