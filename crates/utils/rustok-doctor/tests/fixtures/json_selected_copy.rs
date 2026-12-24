//! Typed controls for PageBuilder's KeyStroke selection, Search/Modules
//! string projections and the SEO translation snapshot decoder.
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
struct ModifierState {
    shift: bool,
    alt: bool,
    control: bool,
    meta: bool,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
struct KeyStroke {
    key: String,
    code: Option<String>,
    modifiers: ModifierState,
    repeat: bool,
    editing_text: bool,
}

fn stroke_owned(payload: &Value) -> Result<KeyStroke, String> {
    let stroke_value = payload
        .get("stroke")
        .cloned()
        .unwrap_or_else(|| payload.clone());
    serde_json::from_value::<KeyStroke>(stroke_value).map_err(|error| error.to_string())
}

fn stroke_borrowed(payload: &Value) -> Result<KeyStroke, String> {
    KeyStroke::deserialize(payload.get("stroke").unwrap_or(payload))
        .map_err(|error| error.to_string())
}

fn strings_owned(value: &Value) -> Vec<String> {
    value
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|value| value.as_str().map(ToOwned::to_owned))
        .collect()
}

fn strings_borrowed(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_str().map(ToOwned::to_owned))
        .collect()
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
struct SeoMetaTranslationInput {
    locale: String,
    title: Option<String>,
    description: Option<String>,
    keywords: Option<String>,
    og_title: Option<String>,
    og_description: Option<String>,
    og_image: Option<String>,
}

// Keep ordered errors in the replay rather than logging them so the
// accepted rows and individual rejection behavior can both be compared.
fn translations_owned(payload: &Value) -> Vec<Result<SeoMetaTranslationInput, String>> {
    payload
        .get("translations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|value| serde_json::from_value(value).map_err(|error| error.to_string()))
        .collect()
}

fn translations_borrowed(payload: &Value) -> Vec<Result<SeoMetaTranslationInput, String>> {
    payload
        .get("translations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|value| SeoMetaTranslationInput::deserialize(value).map_err(|error| error.to_string()))
        .collect()
}

fn stroke_input() -> Value {
    json!({
        "key": "s", "code": "KeyS", "modifiers": {"shift":false,"alt":false,"control":true,"meta":false},
        "repeat": false, "editing_text": false, "ignored": ["x", "y"]
    })
}

#[test]
fn nested_json_selection_and_array_replay_preserves_values_and_errors() {
    let root = stroke_input();
    let nested = json!({"stroke": &root});
    let mut present_null = root.clone();
    present_null["stroke"] = Value::Null;
    let mut present_invalid = root.clone();
    present_invalid["stroke"] = json!({"key": 42});
    for value in [
        &root,
        &nested,
        &present_null,
        &present_invalid,
        &Value::Null,
    ] {
        assert_eq!(stroke_owned(value), stroke_borrowed(value));
    }
    assert!(stroke_owned(&root).is_ok());
    assert!(stroke_owned(&nested).is_ok());
    assert!(stroke_owned(&present_null).is_err());
    assert!(stroke_owned(&present_invalid).is_err());

    let mixed = json!(["a", {"invalid": ["large", "nested"]}, "b", null, "a"]);
    for value in [&mixed, &json!({}), &Value::Null] {
        assert_eq!(strings_owned(value), strings_borrowed(value));
    }
    assert_eq!(strings_borrowed(&mixed), ["a", "b", "a"]);
    let translations = json!({"translations":[
        {"locale":"ru","title":"ok","ignored":[1,2]},
        {"locale":42},
        {"locale":"en","description":null}
    ]});
    for value in [&translations, &json!({"translations":null}), &json!({})] {
        assert_eq!(translations_owned(value), translations_borrowed(value));
    }
    assert!(translations_borrowed(&translations)[1].is_err());
}
