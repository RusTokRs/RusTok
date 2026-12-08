rustok_ui_i18n::declare_module_i18n!();

#[cfg(feature = "ssr")]
pub(crate) fn native_form_messages(
    locale: Option<&str>,
) -> rustok_ui_i18n::UiLocaleTranslator<'static> {
    MESSAGES.for_locale(locale)
}
