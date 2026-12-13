//! Explicit non-serving composition of Commerce membership and Index queries.
use rustok_api::PortError;
use rustok_commerce::collection_membership::CollectionMembership;
use rustok_index::{FieldPath, IndexQuery};

pub use apply_collection_filter as apply_manual_collection_filter;

/// Refine the original query before sorting, paging and exact counts. The
/// selected field is the root Product UUID. A changed membership changes
/// the query fingerprint; a cursor from the old membership cannot replay.
pub fn apply_collection_filter(
    query: IndexQuery,
    product_id: FieldPath,
    membership: &CollectionMembership,
) -> Result<IndexQuery, PortError> {
    if query.scope.tenant_id != membership.tenant_id() {
        return Err(PortError::validation(
            "commerce.collection_membership_tenant_mismatch",
            "Collection membership and the Index query must use the same tenant",
        ));
    }
    Ok(crate::product_scope::restrict_product_query(
        query,
        product_id,
        membership.candidates(),
        membership.members(),
    ))
}
