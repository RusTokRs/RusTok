//! Type-correct comparison fixture for the format_push_string overlap.
use std::fmt::Write;

// PageBuilder interaction_providers.rs: percent-encoding of a path segment.
pub fn encode_path_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")), // import percent
        }
    }
    encoded
}

// PageBuilder's Dioxus and isolated canvas use this same hex loop.
pub fn hex(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len() * 2);
    for byte in value.as_bytes() {
        encoded.push_str(&format!("{byte:02x}")); // import hex
    }
    encoded
}

// Fly render.rs: CSS numeric escape.
pub fn escape_css_attribute(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | ':') {
            escaped.push(character);
        } else {
            escaped.push_str(&format!("\\{:x} ", character as u32)); // import css
        }
    }
    escaped
}

// Fly component_index.rs: reduced typed path inputs.
pub fn diagnostic_path(page_index: usize, path: &[usize]) -> String {
    let mut result = format!("pages[{page_index}].component");
    for idx in path {
        result.push_str(&format!(".components[{idx}]")); // import path
    }
    result
}

pub fn append(output: &mut String, id: u64) {
    output.push_str(&format!("id={id}")); // import append
    *output += &format!(":{id}"); // import add_assign
    output.push_str(&std::format!("id={id}")); // import qualified
    let retained = format!("retained {id}");
    output.push_str(&retained);
    write!(output, "{id}").expect("String write");
}
