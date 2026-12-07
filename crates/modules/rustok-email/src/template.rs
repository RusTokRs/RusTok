use crate::error::{EmailError, Result};

pub const FORUM_MENTION_EMAIL_TEMPLATE_ID: &str = "notifications/forum_mention";

/// A rendered, ready-to-send email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedEmail {
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// Contract for providing email templates.
///
/// Modules that need to send transactional emails (order confirmations,
/// forum notifications, etc.) implement this trait and register their
/// templates with the server on startup.
///
/// # Template IDs
/// Convention: `{module_slug}/{action}`, e.g. `commerce/order_confirmed`,
/// `forum/new_reply`.
///
/// For core auth templates the IDs are:
/// - `auth/password_reset`
/// - `auth/email_verification` (future)
/// - `auth/invite` (future)
pub trait EmailTemplateProvider: Send + Sync {
    /// A unique prefix for all template IDs provided by this provider.
    /// Typically the module slug, e.g. `"commerce"`, `"forum"`, `"auth"`.
    fn namespace(&self) -> &str;

    /// Render a template identified by `template_id` for the given `locale`.
    ///
    /// `vars` is a JSON object whose keys depend on the template.
    /// Returns `None` if this provider doesn't handle the given `template_id`.
    fn render(
        &self,
        template_id: &str,
        locale: &str,
        vars: &serde_json::Value,
    ) -> Option<Result<RenderedEmail>>;
}

/// Generic copy for the opt-in Forum mention email. It exposes no Forum content.
pub struct ForumMentionEmailTemplate;

impl EmailTemplateProvider for ForumMentionEmailTemplate {
    fn namespace(&self) -> &str {
        "notifications"
    }

    fn render(
        &self,
        template_id: &str,
        locale: &str,
        vars: &serde_json::Value,
    ) -> Option<Result<RenderedEmail>> {
        if template_id != FORUM_MENTION_EMAIL_TEMPLATE_ID {
            return None;
        }
        Some(render_forum_mention(locale, vars))
    }
}

fn render_forum_mention(locale: &str, vars: &serde_json::Value) -> Result<RenderedEmail> {
    let inbox_url = vars
        .get("inbox_url")
        .and_then(serde_json::Value::as_str)
        .filter(|url| url.len() <= 2048)
        .and_then(|url| url::Url::parse(url).ok())
        .filter(|url| {
            url.scheme() == "https"
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
        .ok_or_else(|| EmailError::Template("Invalid mention notification inbox link".into()))?;

    let (subject, action) = match rustok_api::locale_primary_language(locale).as_deref() {
        Some("ru") => ("Вас упомянули на форуме", "Открыть уведомления"),
        _ => ("You were mentioned on the forum", "Open notifications"),
    };
    let html_url = html_escape(inbox_url.as_str());
    Ok(RenderedEmail {
        subject: subject.into(),
        text: format!("{subject}\n\n{action}: {inbox_url}\n"),
        html: format!("<p>{subject}</p><p><a href=\"{html_url}\">{action}</a></p>"),
    })
}

pub(crate) fn html_escape(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#x27;"),
            _ => escaped.push(c),
        }
    }
    escaped
}

/// Render a Tera template string, returning the rendered output.
pub fn render_tera_string(template: &str, vars: &serde_json::Value) -> Result<String> {
    let ctx = if vars.is_null() {
        tera::Context::new()
    } else if vars.is_object() {
        tera::Context::from_serialize(vars)
            .map_err(|e| EmailError::Template(format!("Failed to build Tera context: {e}")))?
    } else {
        return Err(EmailError::Template(
            "Tera template context vars must be a JSON object or null".to_string(),
        ));
    };
    tera::Tera::one_off(template, &ctx, /*autoescape=*/ false)
        .map_err(|e| EmailError::Template(format!("Tera render error: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn forum_mention_uses_generic_localized_copy_and_a_private_inbox_link() {
        let vars = json!({
            "inbox_url": "https://example.test/ru/notifications",
            "title": "Private forum content",
        });
        let russian = render_forum_mention("ru-RU", &vars).unwrap();
        assert_eq!(russian.subject, "Вас упомянули на форуме");
        assert!(
            russian
                .html
                .contains("https://example.test/ru/notifications")
        );
        assert!(!russian.text.contains("Private forum content"));
        assert!(!russian.html.contains("Private forum content"));
        let english = render_forum_mention("fr", &vars).unwrap();
        assert_eq!(english.subject, "You were mentioned on the forum");

        for url in [
            "//example.test/notifications",
            "javascript:alert(1)",
            "https://user:secret@example.test/notifications",
            "https://example.test/notifications?token=secret",
        ] {
            assert!(render_forum_mention("en", &json!({"inbox_url": url})).is_err());
        }
    }

    #[test]
    fn test_render_tera_string_with_object() {
        let template = "Hello {{ name }}!";
        let vars = json!({ "name": "Alice" });
        let res = render_tera_string(template, &vars).unwrap();
        assert_eq!(res, "Hello Alice!");
    }

    #[test]
    fn test_render_tera_string_with_null() {
        let template = "Hello Static World!";
        let res = render_tera_string(template, &serde_json::Value::Null).unwrap();
        assert_eq!(res, "Hello Static World!");
    }

    #[test]
    fn test_render_tera_string_invalid_vars() {
        let template = "Hello {{ name }}!";
        let vars = json!(["not", "an", "object"]);
        let err = render_tera_string(template, &vars).unwrap_err();
        assert!(matches!(err, EmailError::Template(_)));
    }
}
