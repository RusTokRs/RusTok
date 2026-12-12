//! Bounded, read-only membership for the Commerce-owned manual collection.
use std::collections::BTreeSet;

use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use uuid::Uuid;

pub const MANUAL_COLLECTION_MEMBERSHIP_READ_CLAIM: &str =
    "commerce.manual_collection_membership.read";
pub const MAX_MANUAL_COLLECTION_CANDIDATES: usize = 128;

/// Commerce-owned result. Membership is not Product visibility and the
/// observation must not be reused as an authorization or durable projection.
pub struct ManualCollectionMembership {
    tenant_id: Uuid,
    candidates: BTreeSet<Uuid>,
    members: Vec<Uuid>,
}

impl ManualCollectionMembership {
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

/// Intersect one active manual collection with the entire bounded Product
/// batch already admitted by its owner. A known collection can be empty;
/// absent, deleted, foreign and rule-based collections never prove emptiness.
/// The caller owns the PostgreSQL read transaction and its deadline.
pub async fn read_manual_collection_membership(
    owner: &DatabaseTransaction,
    context: &PortContext,
    collection_id: Uuid,
    candidates: &[Uuid],
) -> Result<ManualCollectionMembership, PortError> {
    context.require_policy(PortCallPolicy::read())?;
    if context.actor.kind != PortActorKind::Service
        || !context
            .claims
            .iter()
            .any(|claim| claim == MANUAL_COLLECTION_MEMBERSHIP_READ_CLAIM)
    {
        return Err(PortError::forbidden(
            "commerce.collection_membership_not_admitted",
            "An admitted collection comparison service is required",
        ));
    }
    let invalid = || {
        PortError::validation(
            "commerce.collection_membership_scope_invalid",
            "Choose a nonempty bounded Product batch and a manual collection",
        )
    };
    let tenant: Uuid = context.tenant_id.parse().map_err(|_| invalid())?;
    if owner.get_database_backend() != DbBackend::Postgres
        || tenant.is_nil()
        || collection_id.is_nil()
        || !(1..=MAX_MANUAL_COLLECTION_CANDIDATES).contains(&candidates.len())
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

    let unverified = || {
        PortError::invariant_violation(
            "commerce.collection_membership_unverified",
            "The complete collection and Product scope could not be verified",
        )
    };
    let rows = owner.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT product.id AS product_id, membership.product_id IS NOT NULL AS member
         FROM collections collection
         CROSS JOIN pg_catalog.jsonb_array_elements_text($3::jsonb) AS candidate(id)
         JOIN products product ON product.id = candidate.id::uuid AND product.tenant_id = $1
         LEFT JOIN collection_products membership
              ON membership.collection_id = collection.id AND membership.product_id = product.id
         WHERE collection.id = $2 AND collection.tenant_id = $1
            AND collection.deleted_at IS NULL AND collection.type = 'manual'
            AND collection.conditions IS NULL
            AND NOT EXISTS (
                SELECT 1 FROM unnest(ARRAY['collections','collection_products','products']) name
                LEFT JOIN pg_catalog.pg_class installed
                  ON installed.oid = pg_catalog.to_regclass(name)
                  AND installed.relnamespace = pg_catalog.to_regnamespace(pg_catalog.current_schema())
                  AND installed.relkind = 'r' AND installed.relpersistence = 'p'
                WHERE installed.oid IS NULL
            )
         ORDER BY product.id",
        [tenant.into(), collection_id.into(), serde_json::json!(scope).into()],
    )).await.map_err(|_| PortError::unavailable(
        "commerce.collection_membership_unavailable", "Collection membership could not be read",
    ))?;
    if rows.len() != scope.len() {
        return Err(unverified());
    }
    let mut members = Vec::new();
    for (id, row) in scope.iter().zip(rows) {
        if row
            .try_get::<Uuid>("", "product_id")
            .map_err(|_| unverified())?
            != *id
        {
            return Err(unverified());
        }
        if row
            .try_get::<bool>("", "member")
            .map_err(|_| unverified())?
        {
            members.push(*id);
        }
    }
    Ok(ManualCollectionMembership {
        tenant_id: tenant,
        candidates: scope,
        members,
    })
}
