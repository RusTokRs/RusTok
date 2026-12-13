use std::collections::BTreeSet;

use rustok_index::{FieldPath, FilterExpr, IndexQuery, IndexValue};
use uuid::Uuid;

/// Apply an owner-proved subset before sort, cursor and exact count.
pub(crate) fn restrict_product_query(
    mut query: IndexQuery,
    product_id: FieldPath,
    candidates: &BTreeSet<Uuid>,
    members: &[Uuid],
) -> IndexQuery {
    let values = |ids: &[uuid::Uuid]| ids.iter().copied().map(IndexValue::Uuid).collect();
    let filter = if members.is_empty() {
        // Index rejects an empty IN expression. A proven empty intersection
        // is the conjunction of one nonempty scope and its complement.
        let scope = FilterExpr::In(
            product_id,
            candidates.iter().copied().map(IndexValue::Uuid).collect(),
        );
        FilterExpr::And(vec![scope.clone(), FilterExpr::Not(Box::new(scope))])
    } else {
        FilterExpr::In(product_id, values(members))
    };
    query.filter = Some(match query.filter.take() {
        Some(existing) => FilterExpr::And(vec![existing, filter]),
        None => filter,
    });
    query
}
