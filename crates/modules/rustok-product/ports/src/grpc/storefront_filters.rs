//! Protobuf mappings for bounded Product attribute-filter resolution.
use rustok_api::PortError;

use super::proto::{StorefrontPredicate, StorefrontPredicateGroup, storefront_predicate::Kind};
use crate::{ProductAttributeFilter, ProductAttributeTermExpr};

pub(super) fn validate_input(filters: &[ProductAttributeFilter]) -> Result<(), PortError> {
    if filters.len() > crate::MAX_ATTRIBUTE_FILTER_ENTRIES
        || filters.iter().any(|entry| {
            entry.code.is_empty()
                || entry.code.len() > crate::MAX_ATTRIBUTE_FILTER_CODE_LENGTH
                || !entry
                    .code
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || entry.value.is_empty()
                || entry.value.len() > crate::MAX_ATTRIBUTE_FILTER_VALUE_LENGTH
        })
    {
        return Err(invalid_request());
    }
    Ok(())
}

pub(super) fn invalid_request() -> PortError {
    PortError::validation(
        "product.storefront_attribute_filters_invalid",
        "Invalid Storefront attribute filter request",
    )
}

#[cfg(feature = "grpc-server")]
pub(super) fn encode_expression(value: ProductAttributeTermExpr) -> StorefrontPredicate {
    use ProductAttributeTermExpr::{And, Never, Not, Or, Term};
    let group = |items: Vec<ProductAttributeTermExpr>| StorefrontPredicateGroup {
        items: items.into_iter().map(encode_expression).collect(),
    };
    StorefrontPredicate {
        kind: Some(match value {
            Term(value) => Kind::Term(value),
            And(items) => Kind::All(group(items)),
            Or(items) => Kind::Any(group(items)),
            Not(item) => Kind::Negated(Box::new(encode_expression(*item))),
            Never => Kind::Never(super::proto::StorefrontNever {}),
        }),
    }
}

#[cfg(feature = "grpc-client")]
pub(super) fn invalid_response() -> PortError {
    PortError::invariant_violation(
        "product.storefront_attribute_filter_response_invalid",
        "Product returned an invalid Storefront attribute filter projection",
    )
}

#[cfg(feature = "grpc-client")]
pub(super) fn decode_expression(
    value: StorefrontPredicate,
    depth: usize,
    remaining: &mut usize,
) -> Result<ProductAttributeTermExpr, PortError> {
    if depth > 4 || *remaining == 0 {
        return Err(invalid_response());
    }
    *remaining -= 1;
    let group = |items: StorefrontPredicateGroup, remaining: &mut usize| {
        if items.items.len() < 2 || items.items.len() > *remaining {
            return Err(invalid_response());
        }
        items
            .items
            .into_iter()
            .map(|item| decode_expression(item, depth + 1, remaining))
            .collect::<Result<Vec<_>, _>>()
    };
    use ProductAttributeTermExpr::{And, Never, Not, Or, Term};
    Ok(match value.kind.ok_or_else(invalid_response)? {
        Kind::Term(value) if !value.is_empty() && value.len() <= 2048 => Term(value),
        Kind::Term(_) => return Err(invalid_response()),
        Kind::All(items) => And(group(items, remaining)?),
        Kind::Any(items) => Or(group(items, remaining)?),
        Kind::Negated(value) => Not(Box::new(decode_expression(*value, depth + 1, remaining)?)),
        Kind::Never(_) => Never,
    })
}

#[cfg(all(test, feature = "grpc-client", feature = "grpc-server"))]
mod tests {
    use super::*;
    use ProductAttributeTermExpr::{And, Never, Not, Or, Term};

    #[test]
    fn filter_wire_rejects_malformed_and_oversized_selections() {
        let good = ProductAttributeFilter {
            code: "weight".into(),
            value: "7".into(),
        };
        assert!(validate_input(std::slice::from_ref(&good)).is_ok());
        assert!(
            validate_input(&vec![good.clone(); crate::MAX_ATTRIBUTE_FILTER_ENTRIES + 1]).is_err()
        );
        assert!(
            validate_input(&[ProductAttributeFilter {
                code: "weight!bad".into(),
                ..good.clone()
            }])
            .is_err()
        );
        assert!(
            validate_input(&[ProductAttributeFilter {
                value: "я".repeat(300),
                ..good
            }])
            .is_err()
        );
    }

    #[test]
    fn exact_locale_expression_and_never_round_trip_with_bounded_decode() {
        let term = |value: &str| Term(value.into());
        let value = Or(vec![
            Never,
            Or(vec![
                term("requested"),
                And(vec![Not(Box::new(term("present"))), term("fallback")]),
            ]),
        ]);
        let wire = encode_expression(value.clone());
        assert_eq!(
            decode_expression(wire.clone(), 0, &mut 1024).unwrap(),
            value
        );
        assert!(decode_expression(wire, 0, &mut 3).is_err());
        assert!(decode_expression(StorefrontPredicate { kind: None }, 0, &mut 1024).is_err());
    }
}
