//! HTTP cache validators shared by the server's read-only surfaces.

pub(crate) fn entity_tag_field(
    headers: &axum::http::HeaderMap,
    name: axum::http::HeaderName,
) -> Option<std::borrow::Cow<'_, [u8]>> {
    // Repeated field lines form one list. Entity tags are opaque bytes, not
    // text: a valid tag can contain obs-text alongside a matching ASCII tag.
    let values = headers.get_all(name);
    let mut values = values.iter();
    let mut combined = std::borrow::Cow::Borrowed(values.next()?.as_bytes());
    for value in values {
        let combined = combined.to_mut();
        combined.push(b',');
        combined.extend_from_slice(value.as_bytes());
    }
    Some(combined)
}

/// Match a wildcard or compare against a quoted opaque tag without its
/// `W/` prefix. Pass `None` if no list member can match (e.g. comparing against
/// a weak current validator under If-Match). Invalid fields return `None`.
pub(crate) fn entity_tag_condition_matches(
    value: &[u8],
    opaque_tag: Option<&[u8]>,
) -> Option<bool> {
    let mut remaining = value.trim_ascii();
    if remaining == b"*" {
        return Some(true);
    }

    let mut matched = false;
    while !remaining.is_empty() {
        if let Some(rest) = remaining.strip_prefix(b",") {
            // Ignore empty list entries as required by HTTP list parsing.
            remaining = rest.trim_ascii_start();
            continue;
        }

        let quoted = remaining.strip_prefix(b"W/").unwrap_or(remaining);
        let content = quoted.strip_prefix(b"\"")?;
        let closing = content.iter().position(|byte| *byte == b'"')?;
        if !content[..closing]
            .iter()
            .all(|byte| matches!(*byte, 0x21 | 0x23..=0x7e | 0x80..=0xff))
        {
            return None;
        }
        matched |= opaque_tag.is_some_and(|tag| &quoted[..closing + 2] == tag);

        remaining = content[closing + 1..].trim_ascii_start();
        if !remaining.is_empty() && !remaining.starts_with(b",") {
            return None;
        }
    }
    Some(matched)
}
