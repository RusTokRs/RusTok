/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Product-owned port boundary for taxonomy collaboration (tags and categories).
//!
//! Provides transport-neutral and persistence-neutral contracts for product tag
//! resolution, tag creation, category synchronization, and category tree reading.
//! No Taxonomy tables, SeaORM entities, or foreign types are imported here.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_taxonomy_ports::{ReadTaxonomyTermNamesRequest, TaxonomyTermNamesReadPort};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use uuid::Uuid;

use crate::error::CommerceError;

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

/// Exact locale copy, never populated from fallback text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductTaxonomyCategoryCopy {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductTaxonomyCategoryCopySnapshot {
    pub category_id: Uuid,
    pub locale: String,
    pub owner_revision: i64,
    pub copy: Option<ProductTaxonomyCategoryCopy>,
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

/// Either an open database transaction or a connection pool handle.
#[derive(Copy, Clone)]
pub enum TaxonomyConnection<'a> {
    Connection(&'a DatabaseConnection),
    Transaction(&'a DatabaseTransaction),
}

impl<'a> From<&'a DatabaseConnection> for TaxonomyConnection<'a> {
    fn from(c: &'a DatabaseConnection) -> Self {
        TaxonomyConnection::Connection(c)
    }
}

impl<'a> From<&'a DatabaseTransaction> for TaxonomyConnection<'a> {
    fn from(tx: &'a DatabaseTransaction) -> Self {
        TaxonomyConnection::Transaction(tx)
    }
}

pub trait AsTaxonomyConnection {
    fn as_taxonomy_connection(&self) -> TaxonomyConnection<'_>;
}

impl AsTaxonomyConnection for DatabaseConnection {
    fn as_taxonomy_connection(&self) -> TaxonomyConnection<'_> {
        TaxonomyConnection::Connection(self)
    }
}

impl AsTaxonomyConnection for DatabaseTransaction {
    fn as_taxonomy_connection(&self) -> TaxonomyConnection<'_> {
        TaxonomyConnection::Transaction(self)
    }
}

impl AsTaxonomyConnection for crate::services::write_transaction::ProductWriteTransaction {
    fn as_taxonomy_connection(&self) -> TaxonomyConnection<'_> {
        TaxonomyConnection::Transaction(self)
    }
}

/// Transactional and projection port for product taxonomy (tags & categories).
#[async_trait]
pub trait ProductTaxonomyPort: TaxonomyTermNamesReadPort {
    async fn read_category_image(
        &self,
        _scope: crate::category_image_admin::CategoryImageScope,
        _category_id: Uuid,
    ) -> Result<crate::category_image_admin::CategoryImageSnapshot, PortError> {
        Err(crate::category_image_admin::category_image_unavailable())
    }

    async fn write_category_image(
        &self,
        _scope: crate::category_image_admin::CategoryImageScope,
        _category_id: Uuid,
        _mutation: crate::category_image_admin::CategoryImageWrite,
    ) -> Result<crate::category_image_admin::CategoryImageSnapshot, PortError> {
        Err(crate::category_image_admin::category_image_unavailable())
    }

    /// Reads the canonical Product Category parent map in the caller's transaction.
    /// Every requested identity must be a canonical Product-scoped Taxonomy Category;
    /// missing/foreign placements are errors, never fabricated roots. Product applies
    /// its own live/active category policy to the returned ancestor identities.
    async fn load_product_category_parents_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _category_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Option<Uuid>>, CommerceError> {
        Err(rustok_core::error::Error::External(
            "Product category hierarchy requires an active transaction-bound Taxonomy read capability".to_owned(),
        ).into())
    }

    /// Resolves tag names inside an aggregate transaction that may have uncommitted writes.
    async fn resolve_term_names_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        term_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Result<HashMap<Uuid, String>, CommerceError>;

    /// Ensures tag terms exist in the taxonomy provider within a product write transaction.
    async fn ensure_product_tags_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        locale: &str,
        tag_names: &[String],
    ) -> Result<Vec<Uuid>, CommerceError>;

    /// Synchronizes a product category translation into the taxonomy provider in transaction.
    async fn sync_category_translation_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        input: ProductTaxonomyCategoryTranslationInput,
    ) -> Result<(), CommerceError>;

    /// Read exact locale and aggregate revision on the supplied transaction.
    async fn read_category_copy_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _category_id: Uuid,
        _locale: &str,
    ) -> Result<ProductTaxonomyCategoryCopySnapshot, CommerceError> {
        Err(rustok_core::error::Error::External(
            "Product category copy requires an active Taxonomy read capability".to_owned(),
        )
        .into())
    }

    /// Lock the canonical Product Category hierarchy and target owner in Taxonomy lock order.
    async fn lock_category_move_owner_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _category_id: Uuid,
    ) -> Result<i64, CommerceError> {
        Err(rustok_core::error::Error::External(
            "Product category move requires an active Taxonomy owner lock capability".to_owned(),
        )
        .into())
    }

    /// Read exact destination siblings in canonical position/identity order.
    async fn load_category_sibling_ids_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _parent_id: Option<Uuid>,
    ) -> Result<Vec<Uuid>, CommerceError> {
        Err(rustok_core::error::Error::External(
            "Product category move requires an active Taxonomy hierarchy read capability"
                .to_owned(),
        )
        .into())
    }

    /// Compare the locked canonical owner revision before updating one locale.
    async fn update_category_copy_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _expected_owner_revision: i64,
        _input: ProductTaxonomyCategoryTranslationInput,
    ) -> Result<ProductTaxonomyCategoryCopySnapshot, CommerceError> {
        Err(rustok_core::error::Error::External(
            "Product category copy requires an active Taxonomy write capability".to_owned(),
        )
        .into())
    }

    /// Lock the exact scoped owner before checking dependencies; no deletion
    /// is admitted by a provider without the selected cleanup capability.
    async fn lock_category_delete_owner_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _category_id: Uuid,
        _expected_owner_revision: i64,
    ) -> Result<(), CommerceError> {
        Err(rustok_core::error::Error::External(
            "Product category deletion requires an active owner cleanup capability".into(),
        )
        .into())
    }

    /// Delete the canonical leaf and attached capability data in the same
    /// transaction, returning remaining siblings for Product event publication.
    async fn delete_category_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _category_id: Uuid,
        _expected_owner_revision: i64,
        _parent_id: Option<Uuid>,
    ) -> Result<Vec<Uuid>, CommerceError> {
        Err(rustok_core::error::Error::External(
            "Product category deletion requires an active owner cleanup capability".into(),
        )
        .into())
    }

    /// Read direct canonical deletion dependencies in the caller's snapshot.
    async fn category_delete_facts_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _category_id: Uuid,
    ) -> Result<ProductTaxonomyCategoryDeleteFacts, CommerceError> {
        Err(rustok_core::error::Error::External(
            "Product category deletion preflight requires an active Taxonomy capability".to_owned(),
        )
        .into())
    }

    /// Move a Product-owned category and return every affected sibling identity.
    /// The caller owns the transaction and Product schema-policy admission.
    async fn move_category_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _category_id: Uuid,
        _parent_id: Option<Uuid>,
        _position: i32,
    ) -> Result<Vec<Uuid>, CommerceError> {
        Err(rustok_core::error::Error::External(
            "Product category move requires an active Taxonomy write capability".to_owned(),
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
        conn: TaxonomyConnection<'_>,
        tenant_id: Uuid,
        category_ids: Option<&[Uuid]>,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Result<Vec<ProductTaxonomyCategorySnapshot>, CommerceError>;
}

/// Shared Product Taxonomy provider selected by the host composition.
pub type SharedProductTaxonomyPort = Arc<dyn ProductTaxonomyPort>;

/// Distribution binds the native provider to the host's database.
#[derive(Clone, Copy)]
pub struct ProductTaxonomyPortFactory(pub fn(DatabaseConnection) -> SharedProductTaxonomyPort);

/// Refuses Taxonomy-dependent operations when Product has no provider.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopProductTaxonomyPort;

#[async_trait]
impl TaxonomyTermNamesReadPort for NoopProductTaxonomyPort {
    async fn read_term_names(
        &self,
        _context: PortContext,
        request: ReadTaxonomyTermNamesRequest,
    ) -> Result<BTreeMap<Uuid, String>, PortError> {
        if request.term_ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        Err(PortError::unavailable(
            "taxonomy.term_names_unavailable",
            "Taxonomy term names are temporarily unavailable",
        ))
    }
}

#[async_trait]
impl ProductTaxonomyPort for NoopProductTaxonomyPort {
    async fn resolve_term_names_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        term_ids: &[Uuid],
        _locale: &str,
        _fallback_locale: Option<&str>,
    ) -> Result<HashMap<Uuid, String>, CommerceError> {
        if term_ids.is_empty() {
            return Ok(HashMap::new());
        }
        Err(rustok_core::error::Error::External(
            "Product tag resolution requires an active Taxonomy capability".to_owned(),
        )
        .into())
    }

    async fn ensure_product_tags_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _locale: &str,
        tag_names: &[String],
    ) -> Result<Vec<Uuid>, CommerceError> {
        if tag_names.is_empty() {
            return Ok(Vec::new());
        }
        Err(rustok_core::error::Error::External(
            "Product tag operations require an active Taxonomy capability".to_owned(),
        )
        .into())
    }

    async fn sync_category_translation_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _tenant_id: Uuid,
        _input: ProductTaxonomyCategoryTranslationInput,
    ) -> Result<(), CommerceError> {
        Err(rustok_core::error::Error::External(
            "Category taxonomy synchronization requires an active Taxonomy capability".to_owned(),
        )
        .into())
    }

    async fn load_scoped_categories(
        &self,
        _conn: TaxonomyConnection<'_>,
        _tenant_id: Uuid,
        category_ids: Option<&[Uuid]>,
        _locale: &str,
        _fallback_locale: Option<&str>,
    ) -> Result<Vec<ProductTaxonomyCategorySnapshot>, CommerceError> {
        if category_ids.is_some_and(|ids| ids.is_empty()) {
            return Ok(Vec::new());
        }
        Err(rustok_core::error::Error::External(
            "Product category reads require an active Taxonomy capability".to_owned(),
        )
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_taxonomy_writes_are_retryable_dependency_failures() {
        use sea_orm::TransactionTrait;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let txn = db.begin().await.unwrap();
        let tenant_id = Uuid::new_v4();
        let category_id = Uuid::new_v4();
        let tag_error = NoopProductTaxonomyPort
            .ensure_product_tags_in_tx(&txn, tenant_id, "en", &["tag".to_owned()])
            .await
            .unwrap_err();
        let category_error = NoopProductTaxonomyPort
            .sync_category_translation_in_tx(
                &txn,
                tenant_id,
                ProductTaxonomyCategoryTranslationInput {
                    category_id,
                    module_scope: "product".to_owned(),
                    canonical_key: format!("product-category-{category_id}"),
                    locale: "en".to_owned(),
                    name: "Category".to_owned(),
                    slug: "category".to_owned(),
                    aliases: Vec::new(),
                    description: None,
                    parent_id: None,
                    position: 0,
                },
            )
            .await
            .unwrap_err();
        for error in [tag_error, category_error] {
            let CommerceError::Core(core) = error else {
                panic!("missing provider must be classified as a dependency failure");
            };
            let port = crate::error::core_port_error(&core);
            assert_eq!(port.kind, rustok_api::PortErrorKind::Unavailable);
            assert!(port.retryable);
            assert!(!crate::product_catalog_command_error_is_terminal(&port));
        }
        assert!(
            NoopProductTaxonomyPort
                .ensure_product_tags_in_tx(&txn, tenant_id, "en", &[])
                .await
                .unwrap()
                .is_empty()
        );
        txn.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn missing_taxonomy_does_not_hide_categories() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant_id = Uuid::new_v4();
        let category_ids = [Uuid::new_v4()];
        for selection in [None, Some(category_ids.as_slice())] {
            let result = NoopProductTaxonomyPort
                .load_scoped_categories((&db).into(), tenant_id, selection, "en", None)
                .await;
            assert!(matches!(
                result,
                Err(CommerceError::Core(rustok_core::error::Error::External(_)))
            ));
        }
        let empty = NoopProductTaxonomyPort
            .load_scoped_categories((&db).into(), tenant_id, Some(&[]), "en", None)
            .await
            .unwrap();
        assert!(empty.is_empty());
    }

    #[tokio::test]
    async fn missing_taxonomy_does_not_hide_stored_tag_relations() {
        let context = PortContext::new(
            Uuid::new_v4().to_string(),
            rustok_api::PortActor::service("product"),
            "en",
            "tag-names-test",
        );
        let result = NoopProductTaxonomyPort
            .read_term_names(
                context,
                ReadTaxonomyTermNamesRequest {
                    term_ids: vec![Uuid::new_v4()],
                    fallback_locale: None,
                },
            )
            .await;
        assert_eq!(
            result.unwrap_err().kind,
            rustok_api::PortErrorKind::Unavailable
        );
    }
}
