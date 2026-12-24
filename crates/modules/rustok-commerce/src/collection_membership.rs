//! Bounded, read-only native comparison for Commerce-owned collections.
//! This is not mounted catalog serving or a portable provider contract.
use std::collections::BTreeSet;

use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use rustok_product_ports::postgres_projection::POSTGRES_COLLECTION_CANDIDATE_FACTS;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

pub const MANUAL_COLLECTION_MEMBERSHIP_READ_CLAIM: &str =
    "commerce.manual_collection_membership.read";
pub const COLLECTION_MEMBERSHIP_READ_CLAIM: &str = "commerce.collection_membership.read";
pub const MAX_COLLECTION_CANDIDATES: usize = 128;
pub const MAX_MANUAL_COLLECTION_CANDIDATES: usize = MAX_COLLECTION_CANDIDATES;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DynamicCollectionConditions {
    version: u8,
    primary_category_id: Option<Uuid>,
    product_type: Option<String>,
}

impl DynamicCollectionConditions {
    pub(crate) fn parse(value: Option<&Value>) -> Result<Self, &'static str> {
        let rules: Self = value
            .cloned()
            .and_then(|value| serde_json::from_value(value).ok())
            .ok_or("dynamic collection conditions must use the supported versioned format")?;
        if rules.version != 1
            || (rules.primary_category_id.is_none() && rules.product_type.is_none())
            || rules.primary_category_id.is_some_and(|id| id.is_nil())
            || rules.product_type.as_deref().is_some_and(|kind| {
                kind.is_empty() || kind.trim() != kind || kind.chars().count() > 255
            })
        {
            return Err(
                "dynamic collection requires version 1 and a valid category or Product type",
            );
        }
        Ok(rules)
    }

    fn matches(&self, category: Option<Uuid>, product_type: Option<&str>) -> bool {
        self.primary_category_id
            .is_none_or(|id| category == Some(id))
            && self
                .product_type
                .as_deref()
                .is_none_or(|kind| product_type == Some(kind))
    }
}

/// Commerce-owned result. Membership is not Product visibility and the
/// observation must not be reused as an authorization or durable projection.
pub struct CollectionMembership {
    tenant_id: Uuid,
    candidates: BTreeSet<Uuid>,
    members: Vec<Uuid>,
}

impl CollectionMembership {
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

pub type ManualCollectionMembership = CollectionMembership;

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
    read_membership(owner, context, collection_id, candidates, true).await
}

/// Resolve either a manual membership list or the strict dynamic v1 rule on
/// the Product facts in this owner snapshot. This never admits a Product into
/// the catalog. Unsupported and absent collections must not produce a page.
pub async fn read_collection_membership(
    owner: &DatabaseTransaction,
    context: &PortContext,
    collection_id: Uuid,
    candidates: &[Uuid],
) -> Result<CollectionMembership, PortError> {
    read_membership(owner, context, collection_id, candidates, false).await
}

async fn read_membership(
    owner: &DatabaseTransaction,
    context: &PortContext,
    collection_id: Uuid,
    candidates: &[Uuid],
    manual_only: bool,
) -> Result<CollectionMembership, PortError> {
    context.require_policy(PortCallPolicy::read())?;
    let required = if manual_only {
        MANUAL_COLLECTION_MEMBERSHIP_READ_CLAIM
    } else {
        COLLECTION_MEMBERSHIP_READ_CLAIM
    };
    if context.actor.kind != PortActorKind::Service
        || !context.claims.iter().any(|claim| claim == required)
    {
        return Err(PortError::forbidden(
            "commerce.collection_membership_not_admitted",
            "An admitted collection comparison service is required",
        ));
    }
    let invalid = || {
        PortError::validation(
            "commerce.collection_membership_scope_invalid",
            "Choose a nonempty bounded Product batch and a collection",
        )
    };
    let tenant: Uuid = context.tenant_id.parse().map_err(|_| invalid())?;
    if owner.get_database_backend() != DbBackend::Postgres
        || tenant.is_nil()
        || collection_id.is_nil()
        || !(1..=MAX_COLLECTION_CANDIDATES).contains(&candidates.len())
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
    // Compose Product's declared native relation and Commerce's own membership
    // in one statement. No private Product table/column mapping belongs here.
    let sql = format!(
        "SELECT product.product_id, product.primary_category_id, product.product_type,
                collection.type AS collection_type, collection.conditions IS NULL AS rules_absent,
                CASE WHEN octet_length(collection.conditions::text) <= 4096
                    THEN collection.conditions END AS conditions,
                membership.product_id IS NOT NULL AS member
         FROM collections collection
         CROSS JOIN pg_catalog.jsonb_array_elements_text($3::jsonb) AS candidate(id)
         JOIN ({POSTGRES_COLLECTION_CANDIDATE_FACTS}) product
              ON product.product_id = candidate.id::uuid AND product.tenant_id = $1
         LEFT JOIN collection_products membership
              ON collection.type = 'manual'
             AND membership.tenant_id = collection.tenant_id
             AND membership.collection_id = collection.id AND membership.product_id = product.product_id
         WHERE collection.id = $2 AND collection.tenant_id = $1
            AND collection.deleted_at IS NULL
            AND NOT EXISTS (
                SELECT 1 FROM unnest(ARRAY['collections','collection_products']) name
                LEFT JOIN pg_catalog.pg_class installed
                  ON installed.oid = pg_catalog.to_regclass(name)
                  AND installed.relnamespace = pg_catalog.to_regnamespace(pg_catalog.current_schema())
                  AND installed.relkind = 'r' AND installed.relpersistence = 'p'
                WHERE installed.oid IS NULL
            )
         ORDER BY product.product_id"
    );
    let rows = owner
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            [
                tenant.into(),
                collection_id.into(),
                serde_json::json!(scope).into(),
            ],
        ))
        .await
        .map_err(|_| {
            PortError::unavailable(
                "commerce.collection_membership_unavailable",
                "Collection membership could not be read",
            )
        })?;
    if rows.len() != scope.len() {
        return Err(unverified());
    }
    let first = rows.first().ok_or_else(unverified)?;
    let collection_type = first
        .try_get::<String>("", "collection_type")
        .map_err(|_| unverified())?;
    let conditions = first
        .try_get::<Option<Value>>("", "conditions")
        .map_err(|_| unverified())?;
    let unsupported = || {
        PortError::validation(
            "commerce.collection_rules_unsupported",
            "Collection membership rules are not supported",
        )
    };
    let dynamic = match collection_type.as_str() {
        "manual"
            if first
                .try_get::<bool>("", "rules_absent")
                .map_err(|_| unverified())? =>
        {
            None
        }
        "dynamic" if !manual_only => Some(
            DynamicCollectionConditions::parse(conditions.as_ref()).map_err(|_| unsupported())?,
        ),
        _ => return Err(unsupported()),
    };
    let mut members = Vec::new();
    for (id, row) in scope.iter().zip(rows) {
        if row
            .try_get::<Uuid>("", "product_id")
            .map_err(|_| unverified())?
            != *id
        {
            return Err(unverified());
        }
        let member = if let Some(rules) = &dynamic {
            let category = row
                .try_get::<Option<Uuid>>("", "primary_category_id")
                .map_err(|_| unverified())?;
            let product_type = row
                .try_get::<Option<String>>("", "product_type")
                .map_err(|_| unverified())?;
            rules.matches(category, product_type.as_deref())
        } else {
            row.try_get::<bool>("", "member")
                .map_err(|_| unverified())?
        };
        if member {
            members.push(*id);
        }
    }
    Ok(CollectionMembership {
        tenant_id: tenant,
        candidates: scope,
        members,
    })
}
