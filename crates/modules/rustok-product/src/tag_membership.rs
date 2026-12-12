//! Exact Product tag membership for a bounded, non-serving comparison.
use std::collections::BTreeSet;

use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use uuid::Uuid;

pub const PRODUCT_TAG_MEMBERSHIP_READ_CLAIM: &str = "product.tag_membership.read";
pub const MAX_PRODUCT_TAG_CANDIDATES: usize = 128;

/// Read-only observation of one current canonical tag in a complete,
/// already Product-admitted batch. This does not grant Product visibility.
pub struct ProductTagMembership {
    tenant_id: Uuid,
    candidates: BTreeSet<Uuid>,
    members: Vec<Uuid>,
}

impl ProductTagMembership {
    pub fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }

    pub fn candidates(&self) -> &BTreeSet<Uuid> {
        &self.candidates
    }

    pub fn members(&self) -> &[Uuid] {
        &self.members
    }
}

/// One statement over the native, co-located Product and Taxonomy owners.
/// Only the exact Product tag identity can be used, never a display label or
/// a Product's JSON metadata. The caller owns the transaction and deadline.
pub async fn read_product_tag_membership(
    tx: &DatabaseTransaction,
    context: &PortContext,
    tag: Uuid,
    candidates: &[Uuid],
) -> Result<ProductTagMembership, PortError> {
    context.require_policy(PortCallPolicy::read())?;
    if context.actor.kind != PortActorKind::Service
        || !context
            .claims
            .iter()
            .any(|claim| claim == PRODUCT_TAG_MEMBERSHIP_READ_CLAIM)
    {
        return Err(PortError::forbidden(
            "product.tag_membership_not_admitted",
            "An admitted Product tag comparison service is required",
        ));
    }
    let invalid = || {
        PortError::validation(
            "product.tag_membership_scope_invalid",
            "A tag and a complete bounded Product batch are required",
        )
    };
    let tenant_id: Uuid = context.tenant_id.parse().map_err(|_| invalid())?;
    if tx.get_database_backend() != DbBackend::Postgres
        || tenant_id.is_nil()
        || tag.is_nil()
        || !(1..=MAX_PRODUCT_TAG_CANDIDATES).contains(&candidates.len())
        || candidates.iter().any(Uuid::is_nil)
        || !context
            .deadline_ms
            .is_some_and(|ms| (1..=30_000).contains(&ms))
    {
        return Err(invalid());
    }
    let scope: BTreeSet<_> = candidates.iter().copied().collect();
    if scope.len() != candidates.len() {
        return Err(invalid());
    }

    let rows = tx.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT product.id,
                EXISTS (SELECT 1 FROM product_tags attached
                         WHERE attached.tenant_id = $1 AND attached.product_id = product.id
                           AND attached.term_id = term.id) AS member
         FROM taxonomy_terms term
         CROSS JOIN pg_catalog.jsonb_array_elements_text($3::jsonb) AS candidate(id)
         JOIN products product ON product.id = candidate.id::uuid AND product.tenant_id = $1
         WHERE term.id = $2 AND term.tenant_id = $1 AND term.kind = 'tag'
           AND term.scope_type = 'module' AND term.scope_value = 'product'
           AND NOT EXISTS (
               SELECT 1 FROM unnest(ARRAY['taxonomy_terms','product_tags','products']) name
               LEFT JOIN pg_catalog.pg_class installed
                 ON installed.oid = pg_catalog.to_regclass(name)
                 AND installed.relnamespace = pg_catalog.to_regnamespace(pg_catalog.current_schema())
                 AND installed.relkind = 'r' AND installed.relpersistence = 'p'
               WHERE installed.oid IS NULL
           )
         ORDER BY product.id",
        [tenant_id.into(), tag.into(), serde_json::json!(scope).into()],
    )).await.map_err(|_| PortError::unavailable(
        "product.tag_membership_unavailable", "Product tag membership could not be read",
    ))?;
    let unverified = || {
        PortError::invariant_violation(
            "product.tag_membership_unverified",
            "The tag and complete Product batch could not be verified",
        )
    };
    if rows.len() != scope.len() {
        return Err(unverified());
    }
    let mut members = Vec::new();
    for (expected, row) in scope.iter().zip(rows) {
        if row.try_get::<Uuid>("", "id").map_err(|_| unverified())? != *expected {
            return Err(unverified());
        }
        if row
            .try_get::<bool>("", "member")
            .map_err(|_| unverified())?
        {
            members.push(*expected);
        }
    }
    Ok(ProductTagMembership {
        tenant_id,
        candidates: scope,
        members,
    })
}
