//! Type-correct controls copied from PageBuilder locale-policy input and
//! Pages metadata construction. The extra input field is intentionally
//! ignored by the derived deserializer.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
struct SsrLocalePolicyRequest {
    #[serde(default)]
    default_locale: String,
    #[serde(default)]
    supported_locales: String,
    #[serde(default)]
    required_locales: String,
    #[serde(default)]
    fallback_locales: String,
    #[serde(default)]
    enforce_required_locales: bool,
}

fn decode_owned(payload: &Value) -> Result<SsrLocalePolicyRequest, String> {
    serde_json::from_value::<SsrLocalePolicyRequest>(payload.clone())
        .map_err(|error| error.to_string())
}

fn decode_borrowed(payload: &Value) -> Result<SsrLocalePolicyRequest, String> {
    SsrLocalePolicyRequest::deserialize(payload).map_err(|error| error.to_string())
}

fn metadata_owned(template: &str, existing: Option<&serde_json::Value>) -> Value {
    let mut metadata = existing
        .cloned()
        .filter(|value| value.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(object) = metadata.as_object_mut() {
        object.remove("seo");
        object.insert("template".to_string(), serde_json::json!(template));
    }
    metadata
}

fn metadata_borrowed(template: &str, existing: Option<&serde_json::Value>) -> Value {
    let mut metadata = existing
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(object) = metadata.as_object_mut() {
        object.remove("seo");
        object.insert("template".to_string(), serde_json::json!(template));
    }
    metadata
}

#[test]
fn json_clone_ownership_replay_preserves_accepted_and_rejected_values() {
    let large = Value::Array((0..200).map(|_| Value::String("x".repeat(128))).collect());
    let good = json!({"default_locale":"ru","supported_locales":"en,ru","ignored":large.clone()});
    let bad = json!({"default_locale":42,"ignored":large.clone()});
    let valid_object = json!({"seo":{"title":"x"},"keep":"value"});
    for value in [&good, &bad, &json!({}), &Value::Null] {
        assert_eq!(decode_owned(value), decode_borrowed(value));
    }
    assert!(decode_owned(&good).is_ok());
    assert!(decode_owned(&bad).is_err());
    for value in [None, Some(&large), Some(&valid_object), Some(&Value::Null)] {
        assert_eq!(
            metadata_owned("test", value),
            metadata_borrowed("test", value)
        );
    }
}
