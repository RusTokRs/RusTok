//! Shared conventional backend-error binding selector for transport reviews.
use super::binding;
use syn::Pat;

pub(super) fn error_arm(pat: &Pat) -> Option<(&syn::Ident, bool)> {
    let Pat::TupleStruct(pattern) = pat else {
        return None;
    };
    if !pattern.attrs.is_empty() || pattern.qself.is_some() || pattern.elems.len() != 1 {
        return None;
    }
    let inner = pattern.elems.first()?;
    if pattern.path.is_ident("Err") {
        return binding(inner)
            .map(|name| (name, false))
            .or_else(|| internal_variant(inner));
    }
    internal_variant(pat)
}

fn internal_variant(pat: &Pat) -> Option<(&syn::Ident, bool)> {
    let Pat::TupleStruct(pattern) = pat else {
        return None;
    };
    if !pattern.attrs.is_empty()
        || pattern.qself.is_some()
        || pattern.elems.len() != 1
        || pattern.path.segments.len() < 2
    {
        return None;
    }
    let variant = &pattern.path.segments.last()?.ident;
    matches!(
        variant.to_string().as_str(),
        "Database"
            | "Storage"
            | "Backend"
            | "Core"
            | "Rich"
            | "Configuration"
            | "Internal"
            | "Serialization"
            | "Io"
            | "Transport"
            | "Provider"
            | "Network"
    )
    .then_some(())?;
    Some((binding(pattern.elems.first()?)?, true))
}
