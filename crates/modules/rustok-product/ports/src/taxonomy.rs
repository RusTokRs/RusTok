/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Product-owned Taxonomy collaboration on a caller-selected borrowed connection or transaction.
//! Concrete persistence, domain-error mapping and trusted native image scope are supplied
//! by composition; the declarations do not import any owner runtime.

use crate::{
    CategoryImageSnapshot, CategoryImageWrite, ProductTaxonomyCategoryCopySnapshot,
    category_image_unavailable,
};
use async_trait::async_trait;
use rustok_api::PortError;
use rustok_taxonomy_ports::TaxonomyTermNamesReadPort;
use std::collections::HashMap;
use uuid::Uuid;

/// Input for synchronizing a newly created or updated product category translation into taxonomy.
#[derive(Debug, Clone)]
pub struct ProductTaxonomyCategoryTranslationInput {
    pub category_id: Uuid,
    pub module_scope: String,
    pub canonical_key: String,
    pub locale: String,
    pub name: String,
    pub slug: String,
    pub aliases: Vec<String>,
    pub description: Option<String>,
    pub parent_id: Option<Uuid>,
    pub position: i32,
}

/// Exact Taxonomy-owned dependency facts for a deletion preflight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProductTaxonomyCategoryDeleteFacts {
    pub has_children: bool,
    pub has_image: bool,
    pub has_cover: bool,
}

/// Category metadata projected from the taxonomy provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductTaxonomyCategorySnapshot {
    pub id: Uuid,
    pub parent_id: Option<Uuid>,
    pub canonical_key: String,
    pub scope_type: String,
    pub scope_value: Option<String>,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub position: i32,
    pub available_locales: Vec<String>,
    pub image_media_id: Option<Uuid>,
}

/// Borrowed pool or transaction. A transaction implementation must operate on
/// the exact supplied transaction, never start and commit an independent one.
pub enum ProductTaxonomyConnection<'a, C, T> {
    Connection(&'a C),
    Transaction(&'a T),
}

impl<C, T> Copy for ProductTaxonomyConnection<'_, C, T> {}
impl<C, T> Clone for ProductTaxonomyConnection<'_, C, T> {
    fn clone(&self) -> Self {
        *self
    }
}

/// Optional capability is absent, not an authoritative negative result.
/// The native owner translates this into a retryable dependency error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProductTaxonomyCapabilityUnavailable(pub &'static str);

/// Transactional and projection port for product taxonomy (tags & categories).
#[async_trait]
pub trait ProductTaxonomyPort<C, T, E, S>: TaxonomyTermNamesReadPort
where
    C: Sync + 'static,
    T: Sync + 'static,
    E: From<ProductTaxonomyCapabilityUnavailable> + Send + 'static,
    S: Send + 'static,
{
    async fn read_category_image(
        &self,
        _scope: S,
        _category_id: Uuid,
    ) -> Result<CategoryImageSnapshot, PortError> {
        Err(category_image_unavailable())
    }

    async fn write_category_image(
        &self,
        _scope: S,
        _category_id: Uuid,
        _mutation: CategoryImageWrite,
    ) -> Result<CategoryImageSnapshot, PortError> {
        Err(category_image_unavailable())
    }

    /// Reads the canonical Product Category parent map in the caller's transaction.
    /// Every requested identity must be a canonical Product-scoped Taxonomy Category;
    /// missing/foreign placements are errors, never fabricated roots. Product applies
    /// its own live/active category policy to the returned ancestor identities.
    async fn load_product_category_parents_in_tx(
        &self,
        _txn: &T,
        _tenant_id: Uuid,
        _category_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Option<Uuid>>, E> {
        Err(ProductTaxonomyCapabilityUnavailable("Product category hierarchy requires an active transaction-bound Taxonomy read capability").into())
    }

    /// Resolves tag names inside an aggregate transaction that may have uncommitted writes.
    async fn resolve_term_names_in_tx(
        &self,
        txn: &T,
        tenant_id: Uuid,
        term_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Result<HashMap<Uuid, String>, E>;

    /// Ensures tag terms exist in the taxonomy provider within a product write transaction.
    async fn ensure_product_tags_in_tx(
        &self,
        txn: &T,
        tenant_id: Uuid,
        locale: &str,
        tag_names: &[String],
    ) -> Result<Vec<Uuid>, E>;

    /// Synchronizes a product category translation into the taxonomy provider in transaction.
    async fn sync_category_translation_in_tx(
        &self,
        txn: &T,
        tenant_id: Uuid,
        input: ProductTaxonomyCategoryTranslationInput,
    ) -> Result<(), E>;

    /// Read exact locale and aggregate revision on the supplied transaction.
    async fn read_category_copy_in_tx(
        &self,
        _txn: &T,
        _tenant_id: Uuid,
        _category_id: Uuid,
        _locale: &str,
    ) -> Result<ProductTaxonomyCategoryCopySnapshot, E> {
        Err(ProductTaxonomyCapabilityUnavailable(
            "Product category copy requires an active Taxonomy read capability",
        )
        .into())
    }

    /// Lock the canonical Product Category hierarchy and target owner in Taxonomy lock order.
    async fn lock_category_move_owner_in_tx(
        &self,
        _txn: &T,
        _tenant_id: Uuid,
        _category_id: Uuid,
    ) -> Result<i64, E> {
        Err(ProductTaxonomyCapabilityUnavailable(
            "Product category move requires an active Taxonomy owner lock capability",
        )
        .into())
    }

    /// Read exact destination siblings in canonical position/identity order.
    async fn load_category_sibling_ids_in_tx(
        &self,
        _txn: &T,
        _tenant_id: Uuid,
        _parent_id: Option<Uuid>,
    ) -> Result<Vec<Uuid>, E> {
        Err(ProductTaxonomyCapabilityUnavailable(
            "Product category move requires an active Taxonomy hierarchy read capability",
        )
        .into())
    }

    /// Compare the locked canonical owner revision before updating one locale.
    async fn update_category_copy_in_tx(
        &self,
        _txn: &T,
        _tenant_id: Uuid,
        _expected_owner_revision: i64,
        _input: ProductTaxonomyCategoryTranslationInput,
    ) -> Result<ProductTaxonomyCategoryCopySnapshot, E> {
        Err(ProductTaxonomyCapabilityUnavailable(
            "Product category copy requires an active Taxonomy write capability",
        )
        .into())
    }

    /// Lock the exact scoped owner before checking dependencies; no deletion
    /// is admitted by a provider without the selected cleanup capability.
    async fn lock_category_delete_owner_in_tx(
        &self,
        _txn: &T,
        _tenant_id: Uuid,
        _category_id: Uuid,
        _expected_owner_revision: i64,
    ) -> Result<(), E> {
        Err(ProductTaxonomyCapabilityUnavailable(
            "Product category deletion requires an active owner cleanup capability",
        )
        .into())
    }

    /// Delete the canonical leaf and attached capability data in the same
    /// transaction, returning remaining siblings for Product event publication.
    async fn delete_category_in_tx(
        &self,
        _txn: &T,
        _tenant_id: Uuid,
        _category_id: Uuid,
        _expected_owner_revision: i64,
        _parent_id: Option<Uuid>,
    ) -> Result<Vec<Uuid>, E> {
        Err(ProductTaxonomyCapabilityUnavailable(
            "Product category deletion requires an active owner cleanup capability",
        )
        .into())
    }

    /// Read direct canonical deletion dependencies in the caller's snapshot.
    async fn category_delete_facts_in_tx(
        &self,
        _txn: &T,
        _tenant_id: Uuid,
        _category_id: Uuid,
    ) -> Result<ProductTaxonomyCategoryDeleteFacts, E> {
        Err(ProductTaxonomyCapabilityUnavailable(
            "Product category deletion preflight requires an active Taxonomy capability",
        )
        .into())
    }

    /// Move a Product-owned category and return every affected sibling identity.
    /// The caller owns the transaction and Product schema-policy admission.
    async fn move_category_in_tx(
        &self,
        _txn: &T,
        _tenant_id: Uuid,
        _category_id: Uuid,
        _parent_id: Option<Uuid>,
        _position: i32,
    ) -> Result<Vec<Uuid>, E> {
        Err(ProductTaxonomyCapabilityUnavailable(
            "Product category move requires an active Taxonomy write capability",
        )
        .into())
    }

    /// Loads scoped product categories from the taxonomy provider using the supplied
    /// connection/transaction. The provider must reject missing requested owners, missing
    /// hierarchy rows for requested categories, and missing or foreign-scope Taxonomy
    /// parent terms, even when a valid parent is outside the requested ID set. Product may render that validated parent
    /// outside its live subset as a visible-root boundary while preserving its owner ID.
    /// Only an explicitly empty ID selection may succeed without an available provider.
    async fn load_scoped_categories(
        &self,
        conn: ProductTaxonomyConnection<'_, C, T>,
        tenant_id: Uuid,
        category_ids: Option<&[Uuid]>,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Result<Vec<ProductTaxonomyCategorySnapshot>, E>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortContext, PortError};
    use rustok_taxonomy_ports::ReadTaxonomyTermNamesRequest;
    use std::collections::BTreeMap;

    struct Fixture;
    #[async_trait]
    impl TaxonomyTermNamesReadPort for Fixture {
        async fn read_term_names(
            &self,
            _: PortContext,
            _: ReadTaxonomyTermNamesRequest,
        ) -> Result<BTreeMap<Uuid, String>, PortError> {
            Ok(BTreeMap::new())
        }
    }
    #[async_trait]
    impl ProductTaxonomyPort<(), u64, ProductTaxonomyCapabilityUnavailable, ()> for Fixture {
        async fn resolve_term_names_in_tx(
            &self,
            _: &u64,
            _: Uuid,
            _: &[Uuid],
            _: &str,
            _: Option<&str>,
        ) -> Result<HashMap<Uuid, String>, ProductTaxonomyCapabilityUnavailable> {
            Ok(HashMap::new())
        }
        async fn ensure_product_tags_in_tx(
            &self,
            _: &u64,
            _: Uuid,
            _: &str,
            _: &[String],
        ) -> Result<Vec<Uuid>, ProductTaxonomyCapabilityUnavailable> {
            Ok(Vec::new())
        }
        async fn sync_category_translation_in_tx(
            &self,
            _: &u64,
            _: Uuid,
            _: ProductTaxonomyCategoryTranslationInput,
        ) -> Result<(), ProductTaxonomyCapabilityUnavailable> {
            Ok(())
        }
        async fn load_scoped_categories(
            &self,
            conn: ProductTaxonomyConnection<'_, (), u64>,
            _: Uuid,
            _: Option<&[Uuid]>,
            _: &str,
            _: Option<&str>,
        ) -> Result<Vec<ProductTaxonomyCategorySnapshot>, ProductTaxonomyCapabilityUnavailable>
        {
            assert!(matches!(conn, ProductTaxonomyConnection::Transaction(value) if *value == 42));
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn generic_native_contract_has_no_storage_type_and_fails_closed_by_default() {
        let port: &dyn ProductTaxonomyPort<(), u64, ProductTaxonomyCapabilityUnavailable, ()> =
            &Fixture;
        let tenant = Uuid::new_v4();
        let category = Uuid::new_v4();
        let txn = 42;
        assert!(
            port.load_scoped_categories(
                ProductTaxonomyConnection::Transaction(&txn),
                tenant,
                Some(&[]),
                "en",
                None
            )
            .await
            .unwrap()
            .is_empty()
        );
        assert!(
            port.lock_category_move_owner_in_tx(&txn, tenant, category)
                .await
                .is_err()
        );
        assert!(
            port.delete_category_in_tx(&txn, tenant, category, 1, None)
                .await
                .is_err()
        );
        assert_eq!(
            port.read_category_image((), category)
                .await
                .unwrap_err()
                .kind,
            rustok_api::PortErrorKind::Unavailable
        );
    }
}
