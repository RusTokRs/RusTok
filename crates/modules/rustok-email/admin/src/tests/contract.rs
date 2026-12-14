use crate::core::EmailSettings;

#[test]
fn active_email_settings_require_the_canonical_document() {
    let settings = EmailSettings::parse(r#"{"enabled":true,"provider":"smtp","from":"sender@example.test","reset_base_url":null,"smtp":{"host":"smtp.example.test","port":465,"username":"sender"}}"#).unwrap();
    assert!(settings.enabled);
    assert_eq!(settings.smtp.port, 465);
    assert!(settings.reset_base_url.is_none());
    assert!(EmailSettings::parse("{}").is_err());
    assert!(EmailSettings::parse("[]").is_err());
}

#[test]
fn email_owner_copy_is_localized() {
    let en = crate::i18n::t(Some("en"), "email.title", "fallback");
    let ru = crate::i18n::t(Some("ru"), "email.title", "fallback");
    assert_eq!(en, "Email Settings");
    assert_eq!(ru, "Настройки Email");
}
