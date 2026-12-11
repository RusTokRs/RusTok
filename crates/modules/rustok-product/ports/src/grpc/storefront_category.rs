//! Wire validation for the exact Product storefront category predicate.
use std::collections::HashSet;

use rustok_api::PortError;
use uuid::Uuid;

use crate::MAX_CATEGORY_FILTER_SUBTREE;

pub(super) fn root_id(bytes: &[u8]) -> Result<Uuid, PortError> {
    Uuid::from_slice(bytes)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "product.storefront_category_invalid",
                "A non-nil Product category identity is required",
            )
        })
}

fn invalid_response() -> PortError {
    PortError::invariant_violation(
        "product.storefront_category_response_invalid",
        "Product returned an invalid Storefront category predicate",
    )
}

pub(super) fn validate_subtree(root: Uuid, ids: &[Uuid]) -> Result<(), PortError> {
    if ids.len() > MAX_CATEGORY_FILTER_SUBTREE || ids.first().is_some_and(|id| *id != root) {
        return Err(invalid_response());
    }
    let mut seen = HashSet::with_capacity(ids.len());
    if ids.iter().any(|id| id.is_nil() || !seen.insert(id)) {
        return Err(invalid_response());
    }
    Ok(())
}

#[cfg(feature = "grpc-client")]
pub(super) fn decode_subtree(root: Uuid, wire: Vec<Vec<u8>>) -> Result<Vec<Uuid>, PortError> {
    if wire.len() > MAX_CATEGORY_FILTER_SUBTREE {
        return Err(invalid_response());
    }
    let ids = wire
        .iter()
        .map(|id| Uuid::from_slice(id).map_err(|_| invalid_response()))
        .collect::<Result<Vec<_>, _>>()?;
    validate_subtree(root, &ids)?;
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_subtree_and_explicit_empty_are_valid_without_truncating_invalid_results() {
        let root = Uuid::new_v4();
        let child = Uuid::new_v4();
        assert_eq!(root_id(root.as_bytes()).unwrap(), root);
        assert!(root_id(Uuid::nil().as_bytes()).is_err());
        assert!(root_id(&[0; 15]).is_err());
        assert!(validate_subtree(root, &[]).is_ok());
        assert!(validate_subtree(root, &[root, child]).is_ok());
        assert!(validate_subtree(root, &[child, root]).is_err());
        assert!(validate_subtree(root, &[root, Uuid::nil()]).is_err());
        assert!(validate_subtree(root, &[root, child, child]).is_err());
        let oversized = std::iter::once(root)
            .chain((0..MAX_CATEGORY_FILTER_SUBTREE).map(|_| Uuid::new_v4()))
            .collect::<Vec<_>>();
        assert!(validate_subtree(root, &oversized).is_err());
    }
}
