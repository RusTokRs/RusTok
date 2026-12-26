/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Blog-owned port boundary for taxonomy collaboration (tags and categories).
//!
//! Provides transport-neutral and persistence-neutral contracts for blog tag
//! resolution, tag lifecycle, category synchronization, hierarchy mutations,
//! and category tree projections without direct coupling to Taxonomy entities or tables.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::entities::blog_tag_usage;
use async_trait::async_trait;
use rustok_core::SecurityContext;
use sea_orm::{ColumnTrait, DatabaseConnection, DatabaseTransaction, QueryFilter};
use uuid::Uuid;

use crate::error::BlogError;

/// Either an open database transaction or a connection pool handle.
#[derive(Copy, Clone)]
pub enum BlogTaxonomyConnection<'a> {
    Connection(&'a DatabaseConnection),
    Transaction(&'a DatabaseTransaction),
}

impl<'a> From<&'a DatabaseConnection> for BlogTaxonomyConnection<'a> {
    fn from(c: &'a DatabaseConnection) -> Self {
        BlogTaxonomyConnection::Connection(c)
    }
}

impl<'a> From<&'a DatabaseTransaction> for BlogTaxonomyConnection<'a> {
    fn from(tx: &'a DatabaseTransaction) -> Self {
        BlogTaxonomyConnection::Transaction(tx)
    }
}

pub trait AsBlogTaxonomyConnection {
    fn as_blog_taxonomy_connection(&self) -> BlogTaxonomyConnection<'_>;
}

impl AsBlogTaxonomyConnection for DatabaseConnection {
    fn as_blog_taxonomy_connection(&self) -> BlogTaxonomyConnection<'_> {
        BlogTaxonomyConnection::Connection(self)
    }
}

impl AsBlogTaxonomyConnection for DatabaseTransaction {
    fn as_blog_taxonomy_connection(&self) -> BlogTaxonomyConnection<'_> {
        BlogTaxonomyConnection::Transaction(self)
    }
}

/// Category metadata projected from the taxonomy provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlogTaxonomyCategorySnapshot {
    pub id: Uuid,
    pub parent_id: Option<Uuid>,
    pub canonical_key: String,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub position: i32,
    pub available_locales: Vec<String>,
    pub requested_locale: String,
    pub effective_locale: String,
}

/// Localized copy for an existing category term in taxonomy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlogTaxonomyCategoryLocaleCopy {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
}

/// Input for synchronizing a blog category translation and placement into taxonomy.
#[derive(Debug, Clone)]
pub struct BlogTaxonomySyncCategoryInput {
    pub category_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub position: i32,
    pub locale: String,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
}

/// Structural category placement response after a hierarchy move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlogTaxonomyPlacement {
    pub category_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub position: i32,
}

/// Tag metadata projected from the taxonomy provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlogTaxonomyTagSnapshot {
    pub id: Uuid,
    pub canonical_key: String,
    pub name: String,
    pub slug: String,
    pub scope_type: String,
    pub scope_value: Option<String>,
    pub locale: String,
    pub effective_locale: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// Tag creation input for authoring a module tag term in taxonomy.
#[derive(Debug, Clone)]
pub struct BlogTaxonomyCreateTagInput {
    pub name: String,
    pub slug: Option<String>,
    pub locale: String,
}

/// Tag update input for modifying a module tag term in taxonomy.
#[derive(Debug, Clone)]
pub struct BlogTaxonomyUpdateTagInput {
    pub name: Option<String>,
    pub slug: Option<String>,
    pub locale: String,
}

/// Result of creating a tag in taxonomy containing its identity and immutable canonical key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlogTaxonomyCreatedTag {
    pub id: Uuid,
    pub canonical_key: String,
}

/// Cleanup port passed to category deletion to remove host-owned and blog-owned attached rows.
#[async_trait]
pub trait BlogCategoryDeleteCleanupPort: Send + Sync {
    async fn cleanup_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        category_id: Uuid,
    ) -> Result<(), BlogError>;
}

/// Fallback cleanup port that rejects destructive deletion without a real host provider.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopBlogCategoryDeleteCleanupPort;

#[async_trait]
impl BlogCategoryDeleteCleanupPort for NoopBlogCategoryDeleteCleanupPort {
    async fn cleanup_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
        _category_id: Uuid,
    ) -> Result<(), BlogError> {
        Err(BlogError::CategoryCleanupUnavailable)
    }
}

/// Transactional and projection port for Blog taxonomy operations (categories and tags).
#[async_trait]
pub trait BlogTaxonomyPort: Send + Sync {
    /// Whether a real Taxonomy owner provider is attached. The default keeps
    /// existing providers source-compatible; the fallback explicitly returns false.
    fn is_available(&self) -> bool {
        true
    }

    // --- Category methods ---

    /// Locks category hierarchy writer within the transaction to serialize structural modifications.
    async fn lock_category_hierarchy_writer_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
    ) -> Result<(), BlogError>;

    /// Loads localized category snapshots for the specified IDs and locale.
    async fn load_scoped_categories(
        &self,
        conn: BlogTaxonomyConnection<'_>,
        storage: rustok_api::StorageScope,
        category_ids: Option<&[Uuid]>,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Result<Vec<BlogTaxonomyCategorySnapshot>, BlogError>;

    /// Loads the localized copy of a single category term in transaction.
    async fn load_category_locale_copy_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        category_id: Uuid,
        locale: &str,
    ) -> Result<Option<BlogTaxonomyCategoryLocaleCopy>, BlogError>;

    /// Synchronizes a created or updated blog category copy and hierarchy into taxonomy in transaction.
    async fn sync_category_copy_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        input: BlogTaxonomySyncCategoryInput,
    ) -> Result<(), BlogError>;

    /// Repositions a category in the hierarchy within a transaction.
    async fn move_category_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        category_id: Uuid,
        new_parent_id: Option<Uuid>,
        position: Option<i32>,
    ) -> Result<Vec<BlogTaxonomyPlacement>, BlogError>;

    /// Reorders sibling categories under a parent in transaction.
    async fn reorder_category_siblings_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        parent_id: Option<Uuid>,
        ordered_category_ids: &[Uuid],
    ) -> Result<(), BlogError>;

    /// Deletes a category's hierarchy placement and compacts siblings in transaction.
    async fn delete_category_placement_and_compact_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        category_id: Uuid,
    ) -> Result<(), BlogError>;

    /// Hard-deletes a category in taxonomy along with invocation of the host-provided cleanup.
    async fn delete_module_category_with_cleanup(
        &self,
        conn: &DatabaseConnection,
        storage: rustok_api::StorageScope,
        category_id: Uuid,
        security: &SecurityContext,
        cleanup: Arc<dyn BlogCategoryDeleteCleanupPort>,
    ) -> Result<(), BlogError>;

    // --- Tag methods ---

    /// Loads tag snapshots by term UUIDs.
    async fn load_tags_by_ids(
        &self,
        conn: BlogTaxonomyConnection<'_>,
        storage: rustok_api::StorageScope,
        tag_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Result<HashMap<Uuid, BlogTaxonomyTagSnapshot>, BlogError>;

    /// Loads scoped tags matching tenant and optional ID filter (e.g. for search projections).
    async fn load_scoped_tags(
        &self,
        conn: BlogTaxonomyConnection<'_>,
        storage: rustok_api::StorageScope,
        tag_ids: Option<&[Uuid]>,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Result<Vec<BlogTaxonomyTagSnapshot>, BlogError>;

    /// Resolves a single term ID from a user-supplied tag name or slug string.
    async fn resolve_tag_id_for_module(
        &self,
        conn: BlogTaxonomyConnection<'_>,
        storage: rustok_api::StorageScope,
        tag: &str,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Result<Option<Uuid>, BlogError>;

    /// Returns the set of all active tag IDs that are visible to Blog (global or module:blog).
    async fn find_all_valid_tag_ids(
        &self,
        conn: BlogTaxonomyConnection<'_>,
        storage: rustok_api::StorageScope,
    ) -> Result<HashSet<Uuid>, BlogError>;

    /// Ensures module:blog tags exist for the specified names, optionally authoring missing ones in transaction.
    async fn ensure_module_tags_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        locale: &str,
        tag_names: &[String],
        allow_create: bool,
    ) -> Result<Vec<Uuid>, BlogError>;

    /// Creates a module:blog tag term in taxonomy in transaction.
    async fn create_tag_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        input: BlogTaxonomyCreateTagInput,
    ) -> Result<BlogTaxonomyCreatedTag, BlogError>;

    /// Updates a module:blog tag term in taxonomy in transaction.
    async fn update_tag_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        tag_id: Uuid,
        security: &SecurityContext,
        input: BlogTaxonomyUpdateTagInput,
    ) -> Result<BlogTaxonomyTagSnapshot, BlogError>;

    /// Deletes a module:blog tag term from taxonomy in transaction.
    async fn delete_tag_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        tag_id: Uuid,
        security: &SecurityContext,
    ) -> Result<(), BlogError>;

    /// Locks a module:blog tag term for update in transaction.
    async fn lock_tag_in_tx(
        &self,
        txn: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
        tag_id: Uuid,
    ) -> Result<(), BlogError>;
}

/// Fallback for hosts without an attached Taxonomy provider. Reads use Blog-owned
/// projections only; Category and Tag writes fail closed because Blog cannot attest
/// canonical Taxonomy ownership.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopBlogTaxonomyPort;

/// Resolve the Blog taxonomy capability selected by an embedded host.
pub fn blog_taxonomy_from_runtime(
    runtime: &rustok_api::HostRuntimeContext,
) -> Arc<dyn BlogTaxonomyPort> {
    runtime
        .shared_get::<Arc<dyn BlogTaxonomyPort>>()
        .unwrap_or_else(|| Arc::new(NoopBlogTaxonomyPort))
}

#[async_trait]
impl BlogTaxonomyPort for NoopBlogTaxonomyPort {
    fn is_available(&self) -> bool {
        false
    }

    async fn lock_category_hierarchy_writer_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
    ) -> Result<(), BlogError> {
        Err(BlogError::TaxonomyUnavailable)
    }

    async fn load_scoped_categories(
        &self,
        _conn: BlogTaxonomyConnection<'_>,
        _storage: rustok_api::StorageScope,
        _category_ids: Option<&[Uuid]>,
        _locale: &str,
        _fallback_locale: Option<&str>,
    ) -> Result<Vec<BlogTaxonomyCategorySnapshot>, BlogError> {
        Ok(Vec::new())
    }

    async fn load_category_locale_copy_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
        _category_id: Uuid,
        _locale: &str,
    ) -> Result<Option<BlogTaxonomyCategoryLocaleCopy>, BlogError> {
        Ok(None)
    }

    async fn sync_category_copy_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
        _input: BlogTaxonomySyncCategoryInput,
    ) -> Result<(), BlogError> {
        Err(BlogError::TaxonomyUnavailable)
    }

    async fn move_category_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
        _category_id: Uuid,
        _new_parent_id: Option<Uuid>,
        _position: Option<i32>,
    ) -> Result<Vec<BlogTaxonomyPlacement>, BlogError> {
        Err(BlogError::TaxonomyUnavailable)
    }

    async fn reorder_category_siblings_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
        _parent_id: Option<Uuid>,
        _ordered_category_ids: &[Uuid],
    ) -> Result<(), BlogError> {
        Err(BlogError::TaxonomyUnavailable)
    }

    async fn delete_category_placement_and_compact_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
        _category_id: Uuid,
    ) -> Result<(), BlogError> {
        Err(BlogError::TaxonomyUnavailable)
    }

    async fn delete_module_category_with_cleanup(
        &self,
        _conn: &DatabaseConnection,
        _storage: rustok_api::StorageScope,
        _category_id: Uuid,
        _security: &SecurityContext,
        _cleanup: Arc<dyn BlogCategoryDeleteCleanupPort>,
    ) -> Result<(), BlogError> {
        Err(BlogError::TaxonomyUnavailable)
    }

    async fn load_tags_by_ids(
        &self,
        conn: BlogTaxonomyConnection<'_>,
        storage: rustok_api::StorageScope,
        tag_ids: &[Uuid],
        locale: &str,
        _fallback_locale: Option<&str>,
    ) -> Result<HashMap<Uuid, BlogTaxonomyTagSnapshot>, BlogError> {
        if tag_ids.is_empty() {
            return Ok(HashMap::new());
        }

        // The fallback may only read Blog-owned projection state. It must never
        // probe Taxonomy tables: a missing table aborts a PostgreSQL transaction
        // even when the SQL error is swallowed by the caller.
        let usage_rows = match conn {
            BlogTaxonomyConnection::Connection(connection) => {
                storage
                    .rows::<blog_tag_usage::Entity>()
                    .filter(blog_tag_usage::Column::TagId.is_in(tag_ids.to_vec()))
                    .all(connection)
                    .await?
            }
            BlogTaxonomyConnection::Transaction(transaction) => {
                storage
                    .rows::<blog_tag_usage::Entity>()
                    .filter(blog_tag_usage::Column::TagId.is_in(tag_ids.to_vec()))
                    .all(transaction)
                    .await?
            }
        };

        Ok(usage_rows
            .into_iter()
            .map(|usage| {
                let canonical_key = usage.canonical_key;
                (
                    usage.tag_id,
                    BlogTaxonomyTagSnapshot {
                        id: usage.tag_id,
                        canonical_key: canonical_key.clone(),
                        name: canonical_key.clone(),
                        slug: canonical_key,
                        // The fallback can display locally projected tags, but
                        // it cannot attest Taxonomy ownership or authorize writes.
                        scope_type: "unavailable".to_string(),
                        scope_value: None,
                        locale: locale.to_string(),
                        effective_locale: locale.to_string(),
                        created_at: usage.created_at.with_timezone(&chrono::Utc),
                    },
                )
            })
            .collect())
    }

    async fn load_scoped_tags(
        &self,
        _conn: BlogTaxonomyConnection<'_>,
        _storage: rustok_api::StorageScope,
        _tag_ids: Option<&[Uuid]>,
        _locale: &str,
        _fallback_locale: Option<&str>,
    ) -> Result<Vec<BlogTaxonomyTagSnapshot>, BlogError> {
        Ok(Vec::new())
    }

    async fn resolve_tag_id_for_module(
        &self,
        conn: BlogTaxonomyConnection<'_>,
        storage: rustok_api::StorageScope,
        tag: &str,
        _locale: &str,
        _fallback_locale: Option<&str>,
    ) -> Result<Option<Uuid>, BlogError> {
        let key = crate::domain::normalization::normalize_term_route_key(tag)
            .unwrap_or_else(|| tag.trim().to_lowercase());
        if key.is_empty() {
            return Ok(None);
        }

        let usage = match conn {
            BlogTaxonomyConnection::Connection(connection) => {
                storage
                    .rows::<blog_tag_usage::Entity>()
                    .filter(blog_tag_usage::Column::CanonicalKey.eq(key))
                    .one(connection)
                    .await?
            }
            BlogTaxonomyConnection::Transaction(transaction) => {
                storage
                    .rows::<blog_tag_usage::Entity>()
                    .filter(blog_tag_usage::Column::CanonicalKey.eq(key))
                    .one(transaction)
                    .await?
            }
        };

        Ok(usage.map(|row| row.tag_id))
    }

    async fn find_all_valid_tag_ids(
        &self,
        conn: BlogTaxonomyConnection<'_>,
        storage: rustok_api::StorageScope,
    ) -> Result<HashSet<Uuid>, BlogError> {
        let usage_rows = match conn {
            BlogTaxonomyConnection::Connection(connection) => {
                storage
                    .rows::<blog_tag_usage::Entity>()
                    .all(connection)
                    .await?
            }
            BlogTaxonomyConnection::Transaction(transaction) => {
                storage
                    .rows::<blog_tag_usage::Entity>()
                    .all(transaction)
                    .await?
            }
        };

        Ok(usage_rows.into_iter().map(|row| row.tag_id).collect())
    }

    async fn ensure_module_tags_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
        _locale: &str,
        tag_names: &[String],
        _allow_create: bool,
    ) -> Result<Vec<Uuid>, BlogError> {
        if tag_names.is_empty() {
            return Ok(Vec::new());
        }
        Err(BlogError::TaxonomyUnavailable)
    }

    async fn create_tag_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
        _input: BlogTaxonomyCreateTagInput,
    ) -> Result<BlogTaxonomyCreatedTag, BlogError> {
        Err(BlogError::TaxonomyUnavailable)
    }

    async fn update_tag_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
        _tag_id: Uuid,
        _security: &SecurityContext,
        _input: BlogTaxonomyUpdateTagInput,
    ) -> Result<BlogTaxonomyTagSnapshot, BlogError> {
        Err(BlogError::TaxonomyUnavailable)
    }

    async fn delete_tag_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
        _tag_id: Uuid,
        _security: &SecurityContext,
    ) -> Result<(), BlogError> {
        Err(BlogError::TaxonomyUnavailable)
    }

    async fn lock_tag_in_tx(
        &self,
        _txn: &DatabaseTransaction,
        _storage: rustok_api::StorageScope,
        _tag_id: Uuid,
    ) -> Result<(), BlogError> {
        Err(BlogError::TaxonomyUnavailable)
    }
}

#[cfg(test)]
mod noop_taxonomy_tests {
    use super::*;
    use sea_orm::{ConnectionTrait, TransactionTrait};

    #[tokio::test]
    async fn noop_tag_fallback_reads_only_blog_projection_and_rejects_writes() {
        // Deliberately create no taxonomy_terms table. The fallback must work
        // using Blog-owned state alone and must never poison a PostgreSQL-style
        // transaction by probing an absent owner table.
        let db = rustok_test_utils::setup_test_db().await;
        db.execute_unprepared(
            "CREATE TABLE blog_tag_usage (
                tenant_id TEXT NOT NULL,
                tag_id TEXT NOT NULL,
                canonical_key TEXT NOT NULL,
                use_count INTEGER NOT NULL,
                created_at DATETIME NOT NULL,
                PRIMARY KEY (tenant_id, tag_id)
            )",
        )
        .await
        .expect("Blog usage projection table should be created");

        let tenant_id = Uuid::new_v4();
        let tag_id = Uuid::new_v4();
        let created_at = chrono::Utc::now().fixed_offset();
        let tx = sea_orm::TransactionTrait::begin(&db).await.unwrap();
        rustok_api::StorageScope::try_from(tenant_id)
            .unwrap()
            .insert_on::<blog_tag_usage::Entity>(
                &tx,
                [blog_tag_usage::Model {
                    tag_id,
                    canonical_key: "visible-tag".to_string(),
                    use_count: 2,
                    created_at,
                }],
            )
            .await
            .unwrap();
        tx.commit().await.unwrap();

        let port = NoopBlogTaxonomyPort;
        let tags = port
            .load_tags_by_ids(
                (&db).into(),
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                &[tag_id],
                "en",
                None,
            )
            .await
            .expect("fallback reads should not depend on Taxonomy tables");
        let snapshot = tags
            .get(&tag_id)
            .expect("the local tag projection is visible");
        assert_eq!(snapshot.canonical_key, "visible-tag");
        assert_eq!(snapshot.name, "visible-tag");
        assert_eq!(snapshot.created_at, created_at.with_timezone(&chrono::Utc));
        assert_eq!(snapshot.scope_type, "unavailable");
        assert!(snapshot.scope_value.is_none());

        assert_eq!(
            port.resolve_tag_id_for_module(
                (&db).into(),
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                "Visible Tag",
                "en",
                None
            )
            .await
            .expect("local canonical key should resolve"),
            Some(tag_id)
        );
        assert!(
            port.find_all_valid_tag_ids(
                (&db).into(),
                rustok_api::StorageScope::try_from(tenant_id).unwrap()
            )
            .await
            .expect("local tag ids should be enumerable")
            .contains(&tag_id)
        );

        let txn = db.begin().await.expect("transaction should open");
        assert!(!port.is_available());
        let category_error = port
            .lock_category_hierarchy_writer_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            )
            .await
            .expect_err("Category writes must require the Taxonomy owner");
        assert!(matches!(category_error, BlogError::TaxonomyUnavailable));
        let cleanup_error = NoopBlogCategoryDeleteCleanupPort
            .cleanup_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                tag_id,
            )
            .await
            .expect_err("Noop cleanup must not acknowledge destructive Category deletion");
        assert!(matches!(
            cleanup_error,
            BlogError::CategoryCleanupUnavailable
        ));
        assert!(
            port.ensure_module_tags_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                "en",
                &[],
                true
            )
            .await
            .expect("an empty tag list needs no Taxonomy capability")
            .is_empty()
        );
        let error = port
            .ensure_module_tags_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                "en",
                &["new-tag".to_string()],
                true,
            )
            .await
            .expect_err("tag writes must fail closed without the owner provider");
        assert!(matches!(error, BlogError::TaxonomyUnavailable));

        let error = port
            .create_tag_in_tx(
                &txn,
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                BlogTaxonomyCreateTagInput {
                    name: "New tag".to_string(),
                    slug: None,
                    locale: "en".to_string(),
                },
            )
            .await
            .expect_err("tag creation must require the owner provider");
        let public = crate::error::BlogPublicError::from(error);
        assert_eq!(public.status, 503);
        assert_eq!(public.code, "TAXONOMY_PROVIDER_UNAVAILABLE");

        txn.rollback()
            .await
            .expect("read-only transaction should roll back");
    }
}
