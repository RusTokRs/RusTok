//! Published Taxonomy contracts for owner-scoped vocabulary reads.

mod category_owner;
pub use category_owner::*;

use std::collections::BTreeMap;

use async_trait::async_trait;
use rustok_api::{
    PLATFORM_FALLBACK_LOCALE, PortActorKind, PortCallPolicy, PortContext, PortError,
    locale::normalize_locale_code,
};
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

/// Tenant- and kind-bounded vocabulary names for attached Taxonomy terms.
///
/// Consumers with owner-specific locale preference chains can resolve the same
/// attached term without reading Taxonomy persistence entities. Exact consumer
/// locales are tried in order, then Taxonomy retains its platform fallback,
/// deterministic first-available fallback, and canonical-key terminal fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxonomyOwnerTermNames {
    pub id: Uuid,
    pub canonical_key: String,
    pub names_by_locale: BTreeMap<String, String>,
}

impl TaxonomyOwnerTermNames {
    /// Exact consumer-selected publication candidates: no unrelated locale
    /// or canonical-key substitution when a translation is unavailable.
    pub fn resolve_exact_name_for_locale_chain(&self, locales: &[String]) -> Option<&str> {
        locales.iter().find_map(|locale| {
            normalize_locale_code(locale)
                .and_then(|locale| self.names_by_locale.get(&locale))
                .map(String::as_str)
        })
    }

    pub fn resolve_name_for_locale_chain(&self, locales: &[String]) -> String {
        if let Some(name) = self.resolve_exact_name_for_locale_chain(locales) {
            return name.to_owned();
        }

        if let Some(name) = self.names_by_locale.get(PLATFORM_FALLBACK_LOCALE) {
            return name.clone();
        }

        self.names_by_locale
            .values()
            .next()
            .cloned()
            .unwrap_or_else(|| self.canonical_key.clone())
    }
}

#[cfg(test)]
mod exact_publication_names_tests {
    use super::*;

    #[test]
    fn exact_chain_does_not_substitute_platform_or_canonical_names() {
        let term = TaxonomyOwnerTermNames {
            id: Uuid::new_v4(),
            canonical_key: "tag-key".into(),
            names_by_locale: [
                ("en".into(), "English".into()),
                ("fr".into(), "Français".into()),
            ]
            .into_iter()
            .collect(),
        };
        assert_eq!(
            term.resolve_exact_name_for_locale_chain(&["fr-CA".into(), "fr".into()]),
            Some("Français")
        );
        assert_eq!(
            term.resolve_exact_name_for_locale_chain(&["de".into()]),
            None
        );
        assert_eq!(
            term.resolve_name_for_locale_chain(&["de".into()]),
            "English"
        );
        let no_names = TaxonomyOwnerTermNames {
            names_by_locale: Default::default(),
            ..term
        };
        assert_eq!(
            no_names.resolve_exact_name_for_locale_chain(&["en".into()]),
            None
        );
        assert_eq!(
            no_names.resolve_name_for_locale_chain(&["en".into()]),
            "tag-key"
        );
    }
}

/// Reads names for attached Tag identities without committing to a single
/// locale chain. This is a trusted owner read: tenants and term kinds remain
/// Taxonomy-owned; missing and foreign identities are absent from the response.
/// Consumers such as Profiles can resolve several audience-specific locale
/// chains over the same bounded vocabulary snapshot.
#[async_trait]
pub trait TaxonomyAttachedTagNamesReadPort: Send + Sync {
    async fn read_attached_tag_names(
        &self,
        context: PortContext,
        term_ids: Vec<Uuid>,
    ) -> Result<BTreeMap<Uuid, TaxonomyOwnerTermNames>, PortError>;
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

/// Stable key of the owner entity exposed to extension capabilities.
pub const TAXONOMY_CATEGORY_ENTITY_TYPE: &str = "taxonomy.category";
