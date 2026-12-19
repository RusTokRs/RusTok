use crate::core::{AuthTransportErrorKind, classify_auth_transport_error};

rustok_ui_i18n::declare_module_i18n!();

pub fn auth_transport_error_message(locale: Option<&str>, error: &str) -> String {
    localized_auth_transport_error(locale, classify_auth_transport_error(error))
}

pub(crate) fn localized_auth_transport_error(
    locale: Option<&str>,
    kind: AuthTransportErrorKind,
) -> String {
    let (key, fallback) = match kind {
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
    format_utc_instant(locale, instant, "security.sessionInstantUtc", fallback)
}

pub(crate) fn invite_instant_utc(locale: Option<&str>, instant: &str) -> String {
    let fallback = t(locale, "users.invites.timeUnavailable", "Unavailable");
    format_utc_instant(locale, instant, "users.invites.instantUtc", fallback)
}

pub(crate) fn invite_revoke_description(locale: Option<&str>, email: &str) -> String {
    let mut args = rustok_ui_i18n::FluentArgs::new();
    args.set("email", email);
    format(
        locale,
        "users.invites.revokeDescription",
        Some(&args),
        &format!("The invitation link for {email} will no longer work if it has not been used."),
    )
}

fn format_utc_instant(locale: Option<&str>, instant: &str, key: &str, fallback: String) -> String {
    let Ok(instant) = chrono::DateTime::parse_from_rfc3339(instant) else {
        return fallback;
    };
    let mut args = rustok_ui_i18n::FluentArgs::new();
    args.set("instant", instant.timestamp_millis());
    format(locale, key, Some(&args), &fallback)
}

#[cfg(test)]
mod tests {
    use super::{
        auth_transport_error_message, invite_instant_utc, invite_revoke_description,
        session_instant_utc, t,
    };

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
    fn invitation_dates_keep_seconds_in_utc() {
        let with_offset = invite_instant_utc(Some("en"), "2026-12-12T00:00:30+03:00");
        let utc = invite_instant_utc(Some("en"), "2026-12-11T21:00:30Z");
        assert_eq!(with_offset, utc);
        assert_ne!(utc, invite_instant_utc(Some("en"), "2026-12-11T21:00:31Z"));
        assert_eq!(invite_instant_utc(Some("en"), "invalid"), "Unavailable");
    }

    #[test]
    fn revoke_confirmation_identifies_the_invitee_in_both_locales() {
        let email = "recipient@example.test";
        let en = invite_revoke_description(Some("en"), email);
        let ru = invite_revoke_description(Some("ru"), email);
        assert!(en.contains(email));
        assert!(ru.contains(email));
        assert!(ru.contains("перестанет действовать"));
        assert_ne!(en, ru);
    }

    #[test]
    fn transport_feedback_does_not_repeat_owner_diagnostics() {
        let diagnostic = "Network driver returned fixture-private-details";
        let result = auth_transport_error_message(Some("ru"), diagnostic);
        assert_eq!(result, "Сетевая ошибка. Проверьте соединение.");
        assert!(!result.contains("fixture-private-details"));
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
