use crate::core::{active_settings, delivery_enabled};
use crate::model::SettingsSnapshot;

#[test]
fn active_email_settings_require_the_typed_deployment_snapshot() {
    let document = serde_json::json!({
        "schemaVersion": 0,
        "settings": {
            "enabled": true,
            "provider": "smtp",
            "from": "sender@example.test",
            "resetBaseUrl": null,
            "smtp": {"host": "smtp.example.test", "port": 465, "username": "sender"}
        }
    });
    let settings = active_settings(serde_json::from_value(document.clone()).unwrap()).unwrap();
    assert!(delivery_enabled(&settings));
    assert_eq!(settings.smtp.port, 465);
    assert!(settings.reset_base_url.is_none());
    assert!(serde_json::from_str::<SettingsSnapshot>("{}").is_err());
    assert!(serde_json::from_str::<SettingsSnapshot>("[]").is_err());

    let mut unsupported_revision = document;
    unsupported_revision["schemaVersion"] = serde_json::json!(1);
    assert!(active_settings(serde_json::from_value(unsupported_revision).unwrap()).is_err());
}

#[test]
fn email_owner_copy_is_localized() {
    let en = crate::i18n::t(Some("en"), "email.title", "fallback");
    let ru = crate::i18n::t(Some("ru"), "email.title", "fallback");
    assert_eq!(en, "Email Settings");
    assert_eq!(ru, "Настройки Email");
}
