//! Settings document validation, redaction and immutable deployment audit
//! mirror. The host persists a credential-free document and never interprets
//! a backend URL or redirects a live cache.
use serde_json::Value;

use crate::{
    CacheService, CacheSettings, REDACTED_SECRET, preserve_url_password,
    redis_url_without_credentials, redis_url_without_password, same_redis_target,
};

pub fn validate_cache_settings_document(settings: &Value) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();

    if let Some(port) = settings.get("redis_port") {
        if let Some(n) = port.as_i64() {
            if !(1..=65535).contains(&n) {
                errors.push("redis_port must be between 1 and 65535".to_string());
            }
        } else {
            errors.push("redis_port must be an integer".to_string());
        }
    }

    if let Some(db) = settings.get("redis_db") {
        if let Some(n) = db.as_i64() {
            if !(0..=255).contains(&n) {
                errors.push("redis_db must be between 0 and 255".to_string());
            }
        } else {
            errors.push("redis_db must be an integer".to_string());
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let parsed: CacheSettings = serde_json::from_value(settings.clone())
        .map_err(|e| vec![format!("Invalid cache settings schema: {e}")])?;
    parsed.validate()
}

pub fn redact_cache_document(mut settings: Value) -> Value {
    if let Some(object) = settings.as_object_mut() {
        for key in ["redis_password", "redisPassword"] {
            if object.contains_key(key) {
                object.insert(key.to_string(), Value::String(String::new()));
            }
        }
        for key in ["redis_url", "redisUrl"] {
            if let Some(url) = object.get(key).and_then(Value::as_str) {
                let redacted = redis_url_without_password(url);
                object.insert(key.to_string(), Value::String(redacted));
            }
        }
    }
    settings
}

pub fn preserve_cache_secret_fields(existing: Value, mut incoming: Value) -> Value {
    let (Some(existing_object), Some(incoming_object)) =
        (existing.as_object(), incoming.as_object_mut())
    else {
        return incoming;
    };

    // Secrets belong to a *target*, not to a document. `crate::same_redis_target` is the
    // canonical identity (the password is excluded, scheme/host/port/database/username are not), so
    // a save that redirects the cache to another target can never inherit the stored password and a
    // redaction mask is never persisted as if it were the credential.
    let existing_url = existing_object
        .get("redis_url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let incoming_url = incoming_object
        .get("redis_url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let same_target = !existing_url.is_empty()
        && !incoming_url.is_empty()
        && same_redis_target(incoming_url, existing_url);

    if !same_target {
        let masked = Value::String(REDACTED_SECRET.to_string());
        for key in ["redis_password", "redisPassword"] {
            if incoming_object.get(key) == Some(&masked) {
                incoming_object.insert(key.to_string(), Value::String(String::new()));
            }
        }
        return incoming;
    }

    // Reads redact the password inside `redis_url` (see `redact_secrets`). Without this step a
    // save that only touches another field would persist the redacted URL and destroy the secret.
    let restored_url = existing_object
        .get("redis_url")
        .and_then(Value::as_str)
        .and_then(|existing_url| {
            incoming_object
                .get("redis_url")
                .and_then(Value::as_str)
                .and_then(|incoming_url| preserve_url_password(incoming_url, existing_url))
        });
    if let Some(restored_url) = restored_url {
        incoming_object.insert("redis_url".to_string(), Value::String(restored_url));
    }

    let existing_password = existing_object
        .get("redis_password")
        .or_else(|| existing_object.get("redisPassword"))
        .filter(|value| !value.as_str().unwrap_or_default().is_empty())
        .filter(|value| value.as_str() != Some(REDACTED_SECRET))
        .cloned();

    if let Some(existing_password) = existing_password {
        for key in ["redis_password", "redisPassword"] {
            let is_unset = incoming_object
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|value| value.is_empty() || value == REDACTED_SECRET);
            if is_unset {
                incoming_object.insert(key.to_string(), existing_password.clone());
            }
        }
    } else {
        // Nothing to restore: clear a mask so it is not stored as a credential.
        for key in ["redis_password", "redisPassword"] {
            if incoming_object
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|value| value == REDACTED_SECRET)
            {
                incoming_object.insert(key.to_string(), Value::String(String::new()));
            }
        }
    }

    incoming
}

fn mirrors_same_target(incoming: &CacheSettings, deployment: &CacheSettings) -> bool {
    if incoming.mode != deployment.mode {
        return false;
    }
    match (incoming.resolved_url(), deployment.resolved_url()) {
        (None, None) => true,
        (Some(incoming), Some(deployment)) => {
            // Match the complete non-secret URL (including query) and the
            // ACL identity, not merely host/port. Invalid URLs are never
            // considered equivalent because their redacted forms are empty.
            let stripped = redis_url_without_credentials(&incoming);
            !stripped.is_empty()
                && stripped == redis_url_without_credentials(&deployment)
                && same_redis_target(&incoming, &deployment)
        }
        _ => false,
    }
}

fn prepare_audit_mirror(
    deployment: CacheSettings,
    mut incoming: Value,
) -> Result<Value, Vec<String>> {
    if let Some(object) = incoming.as_object_mut() {
        let restored = object
            .get("redis_url")
            .and_then(Value::as_str)
            .and_then(|url| preserve_url_password(url, &deployment.redis_url));
        if let Some(restored) = restored {
            object.insert("redis_url".into(), Value::String(restored));
        }
    }
    validate_cache_settings_document(&incoming)?;
    let parsed: CacheSettings = serde_json::from_value(incoming)
        .map_err(|error| vec![format!("Invalid cache settings schema: {error}")])?;
    if !mirrors_same_target(&parsed, &deployment) {
        return Err(vec!["cache Redis target is deployment configuration (rustok.cache.redis_url / RUSTOK_REDIS_URL / REDIS_URL): change it there and restart, the settings API cannot redirect a running cache runtime".into()]);
    }
    // The stored row is an audit mirror that serving runtime never reads.
    // Store canonical projection fields, not redundant client selectors,
    // and remove all credentials including the ACL username from storage.
    let mut storable = deployment;
    storable.redis_password.clear();
    storable.redis_url = redis_url_without_credentials(storable.redis_url.trim());
    serde_json::to_value(storable)
        .map_err(|error| vec![format!("Invalid cache settings schema: {error}")])
}

impl CacheService {
    pub fn prepare_settings_audit_mirror(&self, incoming: Value) -> Result<Value, Vec<String>> {
        prepare_audit_mirror(self.settings_projection(), incoming)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cache_document_debug_does_not_expose_credentials_or_unparsed_targets() {
        let settings = CacheSettings {
            redis_password: "secret-password".into(),
            redis_url: "malformed-secret-url".into(),
            redis_host: "malformed-secret-host".into(),
            ..Default::default()
        };
        let debug = format!("{settings:?}");
        assert!(!debug.contains("secret"));
        assert!(debug.contains("redis_password_configured: true"));
    }

    #[test]
    fn deployment_mirror_rejects_acl_identity_change_and_never_stores_credentials() {
        let deployment = CacheSettings::for_resolved_target(Some(
            "redis://app:private-password@cache.internal:6379/0",
        ));
        let accepted = prepare_audit_mirror(
            deployment.clone(),
            json!({
                "mode": "redis", "redis_url": "redis://app@cache.internal:6379/0",
            }),
        )
        .unwrap();
        assert_eq!(accepted["redis_url"], "redis://cache.internal:6379/0");
        assert_eq!(accepted["redis_password"], "");
        assert!(!accepted.to_string().contains("private-password"));
        for target in [
            "redis://other@cache.internal:6379/0",
            "redis://app@other.internal:6379/0",
            "redis://app@cache.internal:6379/0?protocol=resp3",
        ] {
            let error = prepare_audit_mirror(
                deployment.clone(),
                json!({
                    "mode": "redis", "redis_url": target,
                }),
            )
            .unwrap_err();
            assert!(
                error
                    .iter()
                    .any(|message| message.contains("deployment configuration"))
            );
        }
    }

    #[test]
    fn redaction_scrubs_both_document_spellings_and_invalid_urls() {
        let redacted = redact_cache_document(json!({
            "redis_password": "secret-1", "redisPassword": "secret-2",
            "redis_url": "redis://app:secret-3@cache.internal:6379/0",
            "redisUrl": "not-a-url-secret-4",
        }));
        assert!(!redacted.to_string().contains("secret"));
        assert_eq!(redacted["redis_url"], "redis://app@cache.internal:6379/0");
        assert_eq!(redacted["redisUrl"], "");
    }

    #[test]
    fn raw_document_validation_keeps_legacy_bounds() {
        let errors = validate_cache_settings_document(&json!({
            "redis_port": 70000, "redis_db": -1,
        }))
        .unwrap_err();
        assert!(errors.iter().any(|error| error.contains("redis_port")));
        assert!(errors.iter().any(|error| error.contains("redis_db")));
        assert!(
            validate_cache_settings_document(
                &json!({"mode": "redis", "redis_port": 6379, "redis_db": 0})
            )
            .is_ok()
        );
    }

    #[test]
    fn legacy_merge_cannot_inherit_secret_without_matching_full_target() {
        let existing = json!({"redis_url": "redis://app:secret@cache.internal:6379/0", "redis_password": "secret"});
        let wrong = preserve_cache_secret_fields(
            existing.clone(),
            json!({"redis_url": "redis://other@cache.internal:6379/0", "redis_password": REDACTED_SECRET}),
        );
        assert!(!wrong.to_string().contains("secret"));
        let missing = preserve_cache_secret_fields(
            json!({"redis_password": "secret"}),
            json!({"redis_password": "", "mode": "redis"}),
        );
        assert_eq!(missing["redis_password"], "");
        let same = preserve_cache_secret_fields(
            existing,
            json!({"redis_url": "redis://app@cache.internal:6379/0", "redis_password": ""}),
        );
        assert_eq!(same["redis_password"], "secret");
    }
}
