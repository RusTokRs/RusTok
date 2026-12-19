//! Type-correct comparison fixture. See the Doctor plan's Clippy ownership notes.
//! Marker comments associate Cargo diagnostic spans with the sampled expressions.

use serde_json::Value;
use std::{fs, path::PathBuf};

pub fn canonicalize(ui_crate_manifest_path: PathBuf) -> (PathBuf, PathBuf) {
    let actual_ui_manifest_path =
        fs::canonicalize(&ui_crate_manifest_path).unwrap_or(ui_crate_manifest_path.clone()); // path_clone
    (actual_ui_manifest_path, ui_crate_manifest_path)
}

pub fn json_fallback(kind: &str) -> Value {
    serde_json::to_value(kind).unwrap_or(Value::String("page".to_string())) // json_fallback
}

pub fn format_fallback(value: Option<String>, kind: &str) -> String {
    value.unwrap_or(format!("fallback {kind}")) // format_fallback
}

pub fn capacity_fallback(value: Option<Vec<u8>>) -> Vec<u8> {
    value.unwrap_or(Vec::with_capacity(64)) // capacity_fallback
}

pub fn string_capacity_fallback(value: Option<String>) -> String {
    value.unwrap_or(String::with_capacity(64)) // string_capacity_fallback
}

pub fn char_limit(title: &str) -> bool {
    title.chars().count() > 512 // char_limit
}

pub fn intermediate_vec(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ") // split_join
}

pub fn whitespace_filter(value: &str) -> String {
    value
        .split_whitespace()
        .filter(|segment| !segment.is_empty()) // split_filter
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

pub fn whitespace_trim(value: &str) -> String {
    value
        .split_whitespace()
        .map(str::trim) // split_trim
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

pub fn first(values: &[i32]) -> Option<&i32> {
    values.iter().filter(|v| **v > 0).next() // positive_lint_control
}
