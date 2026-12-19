use serde::{Deserialize, Serialize};

static MESSAGES: rustok_ui_i18n::UiMessages = rustok_ui_i18n::UiMessages::new(
    "en",
    &[
        ("en", include_str!("../../locales/en.ftl")),
        ("ru", include_str!("../../locales/ru.ftl")),
        ("fr", include_str!("../../locales/fr.ftl")),
    ],
);

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LocaleStrings {
    pub hero_title: String,
    pub hero_subtitle: String,
    pub cta_primary: String,
    pub cta_secondary: String,
    pub story_title: String,
    pub story_body: String,
    pub nav_home: String,
    pub nav_catalog: String,
    pub nav_about: String,
    pub nav_contact: String,
    pub nav_language: String,
    pub footer_tagline: String,
}

pub(crate) fn message(locale: &str, key: &str) -> String {
    MESSAGES.t(Some(locale), key, key)
}

pub fn module_policy_loading(locale: &str) -> String {
    message(locale, "module.policy.loading")
}

pub fn module_policy_strings(locale: &str) -> (String, String, String) {
    (
        message(locale, "module.policy.title"),
        message(locale, "module.policy.description"),
        message(locale, "module.policy.retry"),
    )
}

pub fn route_not_found_strings(locale: &str) -> (String, String) {
    (
        message(locale, "route.not.found.title"),
        message(locale, "route.not.found.description"),
    )
}

pub fn invalid_query_strings(locale: &str) -> (String, String) {
    (
        message(locale, "query.invalid.title"),
        message(locale, "query.invalid.description"),
    )
}

pub fn locale_strings(locale: &str) -> LocaleStrings {
    LocaleStrings {
        hero_title: message(locale, "hero.title"),
        hero_subtitle: message(locale, "hero.subtitle"),
        cta_primary: message(locale, "cta.primary"),
        cta_secondary: message(locale, "cta.secondary"),
        story_title: message(locale, "story.title"),
        story_body: message(locale, "story.body"),
        nav_home: message(locale, "nav.home"),
        nav_catalog: message(locale, "nav.catalog"),
        nav_about: message(locale, "nav.about"),
        nav_contact: message(locale, "nav.contact"),
        nav_language: message(locale, "nav.language"),
        footer_tagline: message(locale, "footer.tagline"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MESSAGES, invalid_query_strings, locale_strings, module_policy_loading,
        module_policy_strings,
    };

    #[test]
    fn host_catalogs_are_valid_and_locale_specific() {
        assert!(MESSAGES.initialization_diagnostics().is_empty());
        assert_eq!(locale_strings("en").nav_home, "Home");
        assert_eq!(locale_strings("ru").nav_home, "Главная");
        assert_eq!(locale_strings("fr").hero_title, "Vitrine RusToK");
        assert_eq!(locale_strings("fr-FR").nav_home, "Accueil");
        assert_eq!(invalid_query_strings("ru").0, "Некорректный адрес");
        assert_eq!(invalid_query_strings("fr").0, "Adresse invalide");
        assert_eq!(module_policy_strings("en").2, "Try again");
        assert_eq!(module_policy_strings("ru").2, "Повторить");
        assert_eq!(module_policy_strings("fr").2, "Réessayer");
        assert!(module_policy_loading("ru").starts_with("Проверяем"));
    }
}
