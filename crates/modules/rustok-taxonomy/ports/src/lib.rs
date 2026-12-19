//! Published Taxonomy contracts for owner-scoped vocabulary reads.

use std::collections::BTreeMap;

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const TAXONOMY_TERM_NAMES_READ_CLAIM: &str = "taxonomy.term_names.read";
pub const MAX_TAXONOMY_TERM_NAMES_PER_CALL: usize = 256;

#[cfg(any(feature = "grpc-client", feature = "grpc-server"))]
pub mod grpc;

pub fn authorize_term_names_read(context: &PortContext) -> Result<(), PortError> {
    context.require_policy(PortCallPolicy::read())?;
    if context.actor.kind == PortActorKind::User
        || context.actor.id.trim().is_empty()
        || !context
            .claims
            .iter()
            .any(|claim| claim == TAXONOMY_TERM_NAMES_READ_CLAIM)
    {
        return Err(PortError::forbidden(
            "taxonomy.term_names_forbidden",
            "Taxonomy term name access is denied",
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadTaxonomyTermNamesRequest {
    pub term_ids: Vec<Uuid>,
    pub fallback_locale: Option<String>,
}

/// Resolves names for terms attached by another owner. Taxonomy scopes the read
/// to the authenticated tenant and uses its canonical locale fallback rules.
/// Missing and foreign-tenant IDs are both absent from the result.
/// An empty batch returns an empty map only after validating the caller and
/// both requested and optional fallback locale; no storage lookup is needed.
#[async_trait]
pub trait TaxonomyTermNamesReadPort: Send + Sync {
    async fn read_term_names(
        &self,
        context: PortContext,
        request: ReadTaxonomyTermNamesRequest,
    ) -> Result<BTreeMap<Uuid, String>, PortError>;
}

pub const TAXONOMY_PRODUCT_CATEGORY_PARENTS_READ_CLAIM: &str =
    "taxonomy.product_category_parents.read";
/// Shared maximum parent-edge depth for every Taxonomy category path.
pub const MAX_TAXONOMY_CATEGORY_DEPTH: usize = 16;
/// Bound for a single membership snapshot, including Product rows retained after deletion.
pub const MAX_PRODUCT_CATEGORY_PARENT_IDS: usize = 10_000;

pub fn validate_product_category_parent_ids(ids: &[Uuid]) -> Result<(), PortError> {
    let mut seen = std::collections::HashSet::new();
    if ids.len() > MAX_PRODUCT_CATEGORY_PARENT_IDS
        || ids.iter().any(|id| id.is_nil() || !seen.insert(*id))
    {
        return Err(PortError::validation(
            "taxonomy.product_category_ids_invalid",
            "Taxonomy requires bounded distinct Product category identities",
        ));
    }
    Ok(())
}

pub fn authorize_product_category_parents_read(context: &PortContext) -> Result<(), PortError> {
    context.require_policy(PortCallPolicy::read())?;
    if context.actor.kind != PortActorKind::Service
        || context.actor.id.trim().is_empty()
        || !context
            .claims
            .iter()
            .any(|claim| claim == TAXONOMY_PRODUCT_CATEGORY_PARENTS_READ_CLAIM)
    {
        return Err(PortError::forbidden(
            "taxonomy.product_category_parents_forbidden",
            "Taxonomy Product category hierarchy access denied",
        ));
    }
    Ok(())
}

/// Every requested identity appears exactly once. A missing parent identity is
/// a root only when the owner explicitly returns it with no parent.
#[async_trait]
pub trait ProductCategoryParentsReadPort: Send + Sync {
    async fn read_product_category_parents(
        &self,
        context: PortContext,
        category_ids: Vec<Uuid>,
    ) -> Result<BTreeMap<Uuid, Option<Uuid>>, PortError>;
}
