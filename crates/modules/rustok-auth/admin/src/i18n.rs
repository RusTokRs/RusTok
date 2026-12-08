use crate::core::{AuthTransportErrorKind, classify_auth_transport_error};

rustok_ui_i18n::declare_module_i18n!();

pub fn auth_transport_error_message(locale: Option<&str>, error: &str) -> String {
    let (key, fallback) = match classify_auth_transport_error(error) {
        AuthTransportErrorKind::Unauthorized => (
            "errors.auth.unauthorized",
            "You are not authorized to perform this action.",
        ),
        AuthTransportErrorKind::Http => ("errors.http", "Server error. Please try again."),
        AuthTransportErrorKind::Network => {
            ("errors.network", "Network error. Check your connection.")
        }
        AuthTransportErrorKind::Unknown => {
            ("errors.unknown", "Something went wrong. Please try again.")
        }
    };
    t(locale, key, fallback)
}

/// The activity timestamps are owner-issued instants, not local wall times.
pub fn session_instant_utc(locale: Option<&str>, instant: Option<&str>) -> String {
    let Some(instant) = instant else {
        return t(locale, "security.sessionNotRecorded", "Not recorded");
    };
    let fallback = t(locale, "security.sessionTimeUnavailable", "Unavailable");
    let Ok(instant) = chrono::DateTime::parse_from_rfc3339(instant) else {
        return fallback;
    };
    let mut args = rustok_ui_i18n::FluentArgs::new();
    args.set("instant", instant.timestamp_millis());
    format(locale, "security.sessionInstantUtc", Some(&args), &fallback)
}

#[cfg(test)]
mod tests {
    use super::{auth_transport_error_message, session_instant_utc, t};

    #[test]
    fn session_time_keeps_date_and_normalizes_offsets() {
        let local = session_instant_utc(Some("en"), Some("2026-01-02T00:30:00+02:00"));
        let utc = session_instant_utc(Some("en"), Some("2026-01-01T22:30:00Z"));
        assert_eq!(local, utc);
        assert!(utc.contains("2026"));
        assert_ne!(
            utc,
            session_instant_utc(Some("en"), Some("2026-01-02T22:30:00Z"))
        );
        assert_eq!(session_instant_utc(Some("en"), None), "Not recorded");
        assert_eq!(
            session_instant_utc(Some("en"), Some("2026-01-01T22:30:00")),
            "Unavailable"
        );
    }

    #[test]
    fn resolves_host_locale_and_falls_back_to_english() {
        assert_eq!(t(Some("ru-RU"), "users.title", "Users"), "Пользователи");
        assert_eq!(t(Some("fr"), "users.title", "Users"), "Users");
        assert_eq!(
            auth_transport_error_message(Some("ru"), "Unauthorized"),
            "Недостаточно прав для выполнения действия."
        );
        assert_eq!(
            auth_transport_error_message(Some("en"), "GraphQL failed"),
            "Something went wrong. Please try again."
        );
    }
}
