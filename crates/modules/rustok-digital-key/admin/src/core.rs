use serde_json::{Value, json};

use crate::model::{Field, FieldValues};

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

pub fn editable(field: &Field) -> bool {
    field.is_active
        && !field.is_localized
        && matches!(field.field_type.as_str(), "text" | "integer" | "boolean")
}

pub fn label(field: &Field, locale: &str) -> String {
    field
        .label
        .get(locale)
        .or_else(|| field.label.get(locale.split('-').next().unwrap_or(locale)))
        .or_else(|| field.label.get("en"))
        .or_else(|| field.label.values().next())
        .cloned()
        .unwrap_or_else(|| field.field_key.clone())
}

pub fn input_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(value)) => value.clone(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::Number(value)) => value.to_string(),
        _ => String::new(),
    }
}

pub fn set_edit(patch: &mut FieldValues, field: &Field, raw: &str) -> Result<(), ()> {
    let value = match (field.field_type.as_str(), raw) {
        (_, "") => Value::Null,
        ("text", text) => json!(text),
        ("integer", number) => json!(
            number
                .parse::<i64>()
                .ok()
                .filter(|value| (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(value))
                .ok_or(())?
        ),
        ("boolean", "true") => json!(true),
        ("boolean", "false") => json!(false),
        _ => return Err(()),
    };
    patch.insert(field.field_key.clone(), value);
    Ok(())
}

pub fn manual_csv(input: &str) -> Vec<u8> {
    let mut csv = String::from("product_key\n");
    for key in input.lines().filter(|line| !line.is_empty()) {
        csv.push('"');
        csv.push_str(&key.replace('"', "\"\""));
        csv.push_str("\"\n");
    }
    csv.into_bytes()
}

#[cfg(target_arch = "wasm32")]
pub fn file_format(name: &str) -> Option<&'static str> {
    match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "csv" => Some("csv"),
        "xlsx" => Some("xlsx"),
        "xml" => Some("xml"),
        _ => None,
    }
}
