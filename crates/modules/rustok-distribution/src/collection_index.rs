//! Explicit non-serving composition of Commerce membership and Index queries.
use rustok_api::PortError;
use rustok_commerce::collection_membership::CollectionMembership;
use rustok_index::{FieldPath, FilterExpr, IndexQuery, IndexValue};

pub use apply_collection_filter as apply_manual_collection_filter;

/// Refine the original query before sorting, paging and exact counts. The
/// selected field is the root Product UUID. A changed membership changes
/// the query fingerprint; a cursor from the old membership cannot replay.
pub fn apply_collection_filter(
    mut query: IndexQuery,
    product_id: FieldPath,
    membership: &CollectionMembership,
) -> Result<IndexQuery, PortError> {
    if query.scope.tenant_id != membership.tenant_id() {
        return Err(PortError::validation(
            "commerce.collection_membership_tenant_mismatch",
            "Collection membership and the Index query must use the same tenant",
        ));
    }
    let values = |ids: &[uuid::Uuid]| ids.iter().copied().map(IndexValue::Uuid).collect();
    let filter = if membership.members().is_empty() {
        // Index rejects an empty IN expression. A proven empty intersection
        // is the conjunction of one nonempty scope and its complement.
        let scope = FilterExpr::In(
            product_id,
            membership
                .candidates()
                .iter()
                .copied()
                .map(IndexValue::Uuid)
                .collect(),
        );
        FilterExpr::And(vec![scope.clone(), FilterExpr::Not(Box::new(scope))])
    } else {
        FilterExpr::In(product_id, values(membership.members()))
    };
    query.filter = Some(match query.filter.take() {
        Some(existing) => FilterExpr::And(vec![existing, filter]),
        None => filter,
    });
    Ok(query)
}
