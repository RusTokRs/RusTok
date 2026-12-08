use crate::core::{EmailEdits, EmailField};
use serde_json::json;

#[test]
fn smtp_edits_preserve_unrelated_settings_and_the_secret_marker() {
    let settings = json!({"enabled": true, "smtp": {"port": 25, "password": ""}});
    let mut edits = EmailEdits::default();
    edits.set(EmailField::Port, "587".into());
    assert_eq!(
        edits.apply(&settings),
        Ok(json!({"enabled": true, "smtp": {"port": 587, "password": ""}}))
    );
    edits.set(EmailField::Port, "0".into());
    assert_eq!(edits.apply(&settings), Err("email.invalidPort"));
}
#[test]
fn existing_flat_smtp_documents_keep_their_fields() {
    let settings = json!({"smtp_host": "previous", "smtpPort": 25, "provider": "smtp"});
    assert_eq!(EmailField::Host.display(&settings), "previous");
    assert_eq!(EmailField::Port.display(&settings), "25");
    let mut edits = EmailEdits::default();
    edits.set(EmailField::Host, "updated".into());
    edits.set(EmailField::Port, "587".into());
    assert_eq!(
        edits.apply(&settings),
        Ok(json!({"smtp_host":"updated","smtpPort":587,"provider":"smtp"}))
    );
}
#[test]
fn email_owner_copy_is_localized() {
    let en = crate::i18n::t(Some("en"), "email.title", "fallback");
    let ru = crate::i18n::t(Some("ru"), "email.title", "fallback");
    assert_eq!(en, "Email Settings");
    assert_eq!(ru, "Настройки Email");
}
