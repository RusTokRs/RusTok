use rustok_ui_i18n::UiMessages;

static MESSAGES: UiMessages = UiMessages::new(
    "en",
    &[
        ("en", include_str!("../locales/en.ftl")),
        ("ru", include_str!("../locales/ru.ftl")),
    ],
);

pub fn t(locale: &str, key: &str, fallback: &str) -> String {
    MESSAGES.t_for_locale(Some(locale), key, fallback)
}

/// Resolve menu labels through the same catalog as the workspace.
pub fn translate_ui(locale: Option<&str>, key: &str, fallback: &str) -> String {
    t(locale.unwrap_or("en"), key, fallback)
}
