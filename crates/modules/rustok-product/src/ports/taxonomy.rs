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
pub use rustok_product_ports::schema::{
    ProductTaxonomyCategoryCopy, ProductTaxonomyCategoryCopySnapshot,
};

pub use rustok_product_ports::taxonomy::{
    ProductTaxonomyCapabilityUnavailable, ProductTaxonomyCategoryDeleteFacts,
    ProductTaxonomyCategorySnapshot, ProductTaxonomyCategoryTranslationInput,
    ProductTaxonomyConnection, ProductTaxonomyPort,
};
pub type TaxonomyConnection<'a> =
    ProductTaxonomyConnection<'a, DatabaseConnection, DatabaseTransaction>;
pub type NativeProductTaxonomyPort = dyn ProductTaxonomyPort<
        DatabaseConnection,
        DatabaseTransaction,
        CommerceError,
        crate::category_image_admin::CategoryImageScope,
    >;

impl From<ProductTaxonomyCapabilityUnavailable> for CommerceError {
    fn from(error: ProductTaxonomyCapabilityUnavailable) -> Self {
        rustok_core::error::Error::External(error.0.to_owned()).into()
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

/// Shared Product Taxonomy provider selected by the host composition.
pub type SharedProductTaxonomyPort = Arc<NativeProductTaxonomyPort>;

/// Explicit host override. The default native adapter is materialized after
/// selected Category lifecycle cleanup has been composed, not by this factory.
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
impl
    ProductTaxonomyPort<
        DatabaseConnection,
        DatabaseTransaction,
        CommerceError,
        crate::category_image_admin::CategoryImageScope,
    > for NoopProductTaxonomyPort
{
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
                .load_scoped_categories(
                    TaxonomyConnection::Connection(&db),
                    tenant_id,
                    selection,
                    "en",
                    None,
                )
                .await;
            assert!(matches!(
                result,
                Err(CommerceError::Core(rustok_core::error::Error::External(_)))
            ));
        }
        let empty = NoopProductTaxonomyPort
            .load_scoped_categories(
                TaxonomyConnection::Connection(&db),
                tenant_id,
                Some(&[]),
                "en",
                None,
            )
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
