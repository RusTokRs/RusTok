use super::ValidateSchemaInput;
use super::policy::{BindingOwner, lock_schema_for_policy_write, resolve_binding_axis_policy_in};
mod seo_translation;
mod translation;

use std::collections::{HashMap, HashSet};

use super::{
    BindCategoryAttributeInput, CatalogCategoryKind, CatalogCategoryListRecord,
    CatalogCategoryListRow, CatalogCategoryPlacementRecord, CatalogCategoryRecord,
    CategoryTranslationInput, CreateCatalogCategoryInput, CreateCategoryAttributeGroupInput,
    MoveCatalogCategoryInput, ProductAttributeGroupRecord, ProductCatalogSchemaService,
    SetCategorySchemaModeInput, ensure_attribute, ensure_schema, ensure_structural_category,
    insert_category_group_translation, load_category_group_id, parse_virtual_category_rule_v1,
    validate_virtual_category_rule_references,
};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseTransaction, FromQueryResult, Statement,
    TransactionTrait,
};
use serde_json::Value;
use tracing::instrument;
use uuid::Uuid;

use crate::error::{CommerceError, CommerceResult};
use crate::ports::{AsTaxonomyConnection, TaxonomyConnection};
use crate::services::write_transaction::{
    ProductWriteTransaction, current_product_operation_id, record_product_operation_result,
};
use rustok_api::{PLATFORM_FALLBACK_LOCALE, normalize_locale_tag};
use rustok_core::generate_id;
use rustok_events::DomainEvent;

const PRODUCT_TAXONOMY_SCOPE: &str = "product";
const TAXONOMY_CATEGORY_ROUTE_KEY_MAX_BYTES: usize = 120;
// Same parent-edge bound as the Taxonomy owner; its writer remains authoritative.
const MAX_CATEGORY_CREATE_ANCESTORS: usize = 16;
const MAX_CATEGORY_MOVE_SIBLINGS: usize = 1_000;

impl ProductCatalogSchemaService {
    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, %actor_id, slug = %input.slug))]
    pub async fn create_category(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CreateCatalogCategoryInput,
    ) -> CommerceResult<CatalogCategoryRecord> {
        input.validate()?;
        validate_taxonomy_category_route(&input.slug, input.position)?;
        let translations = normalize_category_translations(&input.translations)?;
        ensure_category_seo_backend(self.db.get_database_backend(), &translations)?;
        let category_id = current_product_operation_id().unwrap_or_else(generate_id);
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        lock_schema_for_policy_write(&txn, tenant_id).await?;

        if input.kind == CatalogCategoryKind::Virtual {
            let rule = parse_virtual_category_rule_v1(&input.rule_config)?;
            validate_virtual_category_rule_references(&txn, tenant_id, &rule).await?;
        }

        // Persisted Product path/level are compatibility fields. Build a new child path
        // from the current Taxonomy hierarchy instead of inheriting a stale Product path.
        let (path, level) = match input.parent_id {
            Some(parent_id) => {
                let parent = load_category_parent_path_in(self, &txn, tenant_id, parent_id).await?;
                (format!("{}/{}", parent.path, input.slug), parent.level + 1)
            }
            None => (input.slug.clone(), 0),
        };

        sync_created_category_to_taxonomy_in_tx(
            self,
            &txn,
            tenant_id,
            category_id,
            &input,
            &translations,
        )
        .await?;

        txn.execute_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            r#"
            INSERT INTO catalog_categories (
                id, tenant_id, code, kind, path, level,
                is_active, rule_config, metadata
            ) VALUES ($1, $2, $3, $4, $5, $6, TRUE, $7, $8)
            "#,
            vec![
                category_id.into(),
                tenant_id.into(),
                input.code.clone().into(),
                input.kind.as_str().into(),
                path.clone().into(),
                level.into(),
                input.rule_config.clone().into(),
                input.metadata.clone().into(),
            ],
        ))
        .await?;

        for translation in &translations {
            write_category_seo_translation_in_tx(&txn, tenant_id, category_id, translation).await?;
        }

        txn.publish_in_tx(
            tenant_id,
            Some(actor_id),
            DomainEvent::CatalogCategoryCreated { category_id },
        )
        .await?;
        let result = CatalogCategoryRecord {
            id: category_id,
            code: input.code,
            slug: input.slug,
            path,
            kind: input.kind,
        };
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }

    /// Advisory snapshot of known Product and Taxonomy delete dependencies.
    /// This is read-only; callers must never treat an empty result as delete
    /// authorization or reuse the snapshot as the final transactional guard.
    pub async fn category_delete_preflight(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> CommerceResult<super::CatalogCategoryDeletePreflight> {
        if tenant_id.is_nil() || category_id.is_nil() {
            return Err(CommerceError::Validation(
                "invalid category identity".into(),
            ));
        }
        if self.db.get_database_backend() != DatabaseBackend::Postgres {
            return Err(rustok_core::error::Error::External(
                "Product category deletion dependency checks require PostgreSQL".into(),
            )
            .into());
        }
        let txn = self.db.begin().await?;
        txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .await?;
        load_live_category_owner_in(self, &txn, tenant_id, category_id).await?;
        let dependencies = self
            .category_delete_dependencies_in(&txn, tenant_id, category_id)
            .await?;
        txn.commit().await?;
        Ok(super::CatalogCategoryDeletePreflight {
            category_id,
            dependencies,
        })
    }

    /// Hard-delete an empty leaf only, with an explicit selected capability
    /// for canonical Taxonomy and host cleanup. Never detach products or
    /// discard schema, SEO or Media references as an implicit side effect.
    pub async fn delete_category(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: super::DeleteCatalogCategoryInput,
    ) -> CommerceResult<bool> {
        if tenant_id.is_nil()
            || actor_id.is_nil()
            || input.category_id.is_nil()
            || input.expected_owner_revision <= 0
            || input.expected_position < 0
            || input.expected_parent_id.is_some_and(|id| id.is_nil())
        {
            return Err(CommerceError::Validation(
                "invalid category delete identity or revision".into(),
            ));
        }
        if self.db.get_database_backend() != DatabaseBackend::Postgres {
            return Err(rustok_core::error::Error::External(
                "Product category deletion requires PostgreSQL".into(),
            )
            .into());
        }
        let txn =
            ProductWriteTransaction::begin_read_committed(&self.db, self.event_bus.clone()).await?;
        lock_schema_for_policy_write(&txn, tenant_id).await?;
        let locked = txn.query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id FROM catalog_categories WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
            vec![tenant_id.into(), input.category_id.into()],
        )).await?;
        if locked.is_none() {
            return Err(CommerceError::Validation("category not found".into()));
        }
        self.taxonomy()
            .lock_category_delete_owner_in_tx(
                &txn,
                tenant_id,
                input.category_id,
                input.expected_owner_revision,
            )
            .await?;
        let owner = load_live_category_owner_in(self, &txn, tenant_id, input.category_id).await?;
        if owner.parent_id != input.expected_parent_id || owner.position != input.expected_position
        {
            return Err(CommerceError::Conflict(
                "category placement changed; reload before deleting".into(),
            ));
        }
        let dependencies = self
            .category_delete_dependencies_in(&txn, tenant_id, input.category_id)
            .await?;
        if !dependencies.is_empty() {
            return Err(CommerceError::Conflict(
                "category deletion is blocked by existing dependencies".into(),
            ));
        }
        // Explicitly remove the Product membership first, not via Taxonomy's
        // foreign-key cascade. Both writes and all events share this transaction.
        let removed = txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "DELETE FROM catalog_categories WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL",
            vec![tenant_id.into(), input.category_id.into()],
        )).await?;
        if removed.rows_affected() != 1 {
            return Err(CommerceError::Conflict(
                "category membership changed before deletion".into(),
            ));
        }
        let siblings = self
            .taxonomy()
            .delete_category_in_tx(
                &txn,
                tenant_id,
                input.category_id,
                input.expected_owner_revision,
                owner.parent_id,
            )
            .await?;
        let mut seen = HashSet::new();
        for sibling in siblings {
            if sibling == input.category_id || !seen.insert(sibling) {
                return Err(super::taxonomy_projection_error(
                    "category deletion returned invalid sibling identities",
                ));
            }
            load_live_category_owner_in(self, &txn, tenant_id, sibling).await?;
            txn.publish_in_tx(
                tenant_id,
                Some(actor_id),
                DomainEvent::CatalogCategoryUpdated {
                    category_id: sibling,
                },
            )
            .await?;
        }
        txn.publish_in_tx(
            tenant_id,
            Some(actor_id),
            DomainEvent::CatalogCategoryDeleted {
                category_id: input.category_id,
            },
        )
        .await?;
        record_product_operation_result(&true);
        txn.commit().await?;
        Ok(true)
    }

    /// Reusable owner-local checks, repeated by the delete command under locks.
    async fn category_delete_dependencies_in(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> CommerceResult<Vec<super::CatalogCategoryDeleteDependency>> {
        use super::CatalogCategoryDeleteDependency as D;
        let facts = self
            .taxonomy()
            .category_delete_facts_in_tx(txn, tenant_id, category_id)
            .await?;
        let mut dependencies = Vec::new();
        for (present, dependency) in [
            (facts.has_children, D::ChildCategory),
            (facts.has_image, D::Image),
            (facts.has_cover, D::Cover),
        ] {
            if present {
                dependencies.push(dependency);
            }
        }
        // Never rely on ON DELETE SET NULL / CASCADE to detach another
        // aggregate silently. Historical Product rows also count as references.
        for (dependency, sql) in CATEGORY_DELETE_REFERENCE_QUERIES {
            if txn
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    *sql,
                    vec![tenant_id.into(), category_id.into()],
                ))
                .await?
                .is_some()
            {
                dependencies.push(*dependency);
            }
        }
        if category_used_in_virtual_rule_in(txn, tenant_id, category_id).await? {
            dependencies.push(D::VirtualSubtreeRule);
        }
        Ok(dependencies)
    }

    /// Read exact localized copy, including absence and the canonical owner revision.
    pub async fn category_copy(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        locale: &str,
    ) -> CommerceResult<crate::ports::ProductTaxonomyCategoryCopySnapshot> {
        let locale = normalize_locale_tag(locale).ok_or_else(|| {
            CommerceError::Validation("category translation locale is invalid".into())
        })?;
        let txn = self.db.begin().await?;
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                .await?;
        }
        load_live_category_owner_in(self, &txn, tenant_id, category_id).await?;
        let result = self
            .taxonomy()
            .read_category_copy_in_tx(&txn, tenant_id, category_id, &locale)
            .await?;
        validate_category_copy_snapshot(&result, category_id, &locale)?;
        txn.commit().await?;
        Ok(result)
    }

    /// Replace only Taxonomy-owned localized copy, keeping current hierarchy,
    /// presentation, Product membership and Product-owned SEO untouched.
    pub async fn update_category_copy(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: super::UpdateCatalogCategoryCopyInput,
    ) -> CommerceResult<crate::ports::ProductTaxonomyCategoryCopySnapshot> {
        if input.category_id.is_nil() || input.expected_owner_revision <= 0 {
            return Err(CommerceError::Validation(
                "invalid category identity or owner revision".into(),
            ));
        }
        validate_taxonomy_category_route(&input.slug, 0)?;
        let mut normalized = normalize_category_translations(&[CategoryTranslationInput {
            locale: input.locale,
            name: input.name,
            description: input.description,
            meta_title: None,
            meta_description: None,
        }])?;
        let copy = normalized
            .pop()
            .ok_or_else(|| super::taxonomy_projection_error("missing normalized category copy"))?;
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        lock_schema_for_policy_write(&txn, tenant_id).await?;
        let owner = load_live_category_owner_in(self, &txn, tenant_id, input.category_id).await?;
        let result = self
            .taxonomy()
            .update_category_copy_in_tx(
                &txn,
                tenant_id,
                input.expected_owner_revision,
                crate::ports::ProductTaxonomyCategoryTranslationInput {
                    category_id: input.category_id,
                    module_scope: PRODUCT_TAXONOMY_SCOPE.to_owned(),
                    canonical_key: canonical_key_for_product_category(input.category_id),
                    locale: copy.locale.clone(),
                    name: copy.name.clone(),
                    slug: input.slug.clone(),
                    description: copy.description.clone(),
                    aliases: Vec::new(),
                    parent_id: owner.parent_id,
                    position: owner.position,
                },
            )
            .await?;
        validate_category_copy_snapshot(&result, input.category_id, &copy.locale)?;
        if result.owner_revision < input.expected_owner_revision
            || result.copy.as_ref()
                != Some(&crate::ports::ProductTaxonomyCategoryCopy {
                    name: copy.name,
                    slug: input.slug,
                    description: copy.description,
                })
        {
            return Err(super::taxonomy_projection_error(
                "category copy owner returned an incompatible result",
            ));
        }
        if result.owner_revision != input.expected_owner_revision {
            txn.publish_in_tx(
                tenant_id,
                Some(actor_id),
                DomainEvent::CatalogCategoryUpdated {
                    category_id: input.category_id,
                },
            )
            .await?;
        }
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }

    /// Read the current placement for an owner-side move request.
    pub async fn category_placement(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> CommerceResult<CatalogCategoryPlacementRecord> {
        let txn = self.db.begin().await?;
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                .await?;
        }
        let owner = load_live_category_owner_in(self, &txn, tenant_id, category_id).await?;
        txn.commit().await?;
        Ok(CatalogCategoryPlacementRecord {
            category_id,
            parent_id: owner.parent_id,
            position: owner.position,
        })
    }

    /// Read a consistent placement, owner revision and exact destination sibling snapshot.
    /// An omitted destination uses the current parent; explicit None selects the root.
    pub async fn category_move_snapshot(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        destination_parent_id: Option<Option<Uuid>>,
    ) -> CommerceResult<super::CatalogCategoryMoveSnapshot> {
        if tenant_id.is_nil() || category_id.is_nil() {
            return Err(CommerceError::Validation(
                "invalid category move snapshot identity".into(),
            ));
        }
        let txn = self.db.begin().await?;
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                .await?;
        }
        let owner = load_live_category_owner_in(self, &txn, tenant_id, category_id).await?;
        let destination_parent_id = destination_parent_id.unwrap_or(owner.parent_id);
        if destination_parent_id.is_some_and(|id| id.is_nil() || id == category_id) {
            return Err(CommerceError::Validation(
                "invalid category move destination".into(),
            ));
        }
        if let Some(parent_id) = destination_parent_id {
            load_live_category_owner_in(self, &txn, tenant_id, parent_id).await?;
        }
        let taxonomy = self.taxonomy();
        let owner_revision = taxonomy
            .read_category_copy_in_tx(&txn, tenant_id, category_id, PLATFORM_FALLBACK_LOCALE)
            .await?
            .owner_revision;
        let mut destination_sibling_ids = taxonomy
            .load_category_sibling_ids_in_tx(&txn, tenant_id, destination_parent_id)
            .await?;
        if destination_parent_id == owner.parent_id {
            if !destination_sibling_ids.contains(&category_id) {
                return Err(super::taxonomy_projection_error(
                    "category is absent from its canonical destination sibling set",
                ));
            }
            destination_sibling_ids.retain(|id| *id != category_id);
        } else if destination_sibling_ids.contains(&category_id) {
            return Err(super::taxonomy_projection_error(
                "category appears in a foreign destination sibling set",
            ));
        }
        if destination_sibling_ids.len() > MAX_CATEGORY_MOVE_SIBLINGS {
            return Err(CommerceError::Validation(
                "category destination has too many siblings for a safe move snapshot".into(),
            ));
        }
        txn.commit().await?;
        Ok(super::CatalogCategoryMoveSnapshot {
            category_id,
            parent_id: owner.parent_id,
            position: owner.position,
            owner_revision,
            destination_parent_id,
            destination_sibling_ids,
        })
    }

    /// Move a live Product category using the Taxonomy owner transaction. Recheck
    /// all effective schema policies before committing any hierarchy changes.
    pub async fn move_category(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: MoveCatalogCategoryInput,
    ) -> CommerceResult<CatalogCategoryPlacementRecord> {
        if tenant_id.is_nil()
            || actor_id.is_nil()
            || input.category_id.is_nil()
            || input
                .parent_id
                .is_some_and(|id| id.is_nil() || id == input.category_id)
            || input.expected_parent_id.is_some_and(|id| id.is_nil())
            || input.position < 0
            || input.expected_position < 0
            || input.expected_owner_revision <= 0
            || input.expected_destination_parent_id != input.parent_id
            || input.expected_destination_sibling_ids.len() > MAX_CATEGORY_MOVE_SIBLINGS
            || input
                .expected_destination_sibling_ids
                .iter()
                .any(|id| id.is_nil() || *id == input.category_id)
            || input
                .expected_destination_sibling_ids
                .iter()
                .collect::<HashSet<_>>()
                .len()
                != input.expected_destination_sibling_ids.len()
        {
            return Err(CommerceError::Validation(
                "invalid category placement or move snapshot".into(),
            ));
        }
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        lock_schema_for_policy_write(&txn, tenant_id).await?;
        let taxonomy = self.taxonomy();
        // Acquire Taxonomy's hierarchy fence before reading the placement/sibling snapshot,
        // then lock the canonical owner row. This makes the revision compare ABA-safe.
        let current_owner_revision = taxonomy
            .lock_category_move_owner_in_tx(&txn, tenant_id, input.category_id)
            .await?;
        let current = load_live_category_owner_in(self, &txn, tenant_id, input.category_id).await?;
        if current.parent_id != input.expected_parent_id
            || current.position != input.expected_position
            || current_owner_revision != input.expected_owner_revision
        {
            return Err(CommerceError::Conflict(
                "category placement or owner revision changed; reload before moving".into(),
            ));
        }
        if let Some(parent_id) = input.parent_id {
            load_live_category_owner_in(self, &txn, tenant_id, parent_id).await?;
        }
        let mut destination_sibling_ids = taxonomy
            .load_category_sibling_ids_in_tx(&txn, tenant_id, input.parent_id)
            .await?;
        if input.parent_id == current.parent_id {
            if !destination_sibling_ids.contains(&input.category_id) {
                return Err(super::taxonomy_projection_error(
                    "category is absent from its canonical destination sibling set",
                ));
            }
            destination_sibling_ids.retain(|id| *id != input.category_id);
        } else if destination_sibling_ids.contains(&input.category_id) {
            return Err(super::taxonomy_projection_error(
                "category appears in a foreign destination sibling set",
            ));
        }
        if destination_sibling_ids != input.expected_destination_sibling_ids {
            return Err(CommerceError::Conflict(
                "destination category siblings changed; reload before moving".into(),
            ));
        }
        for sibling_id in &destination_sibling_ids {
            load_live_category_owner_in(self, &txn, tenant_id, *sibling_id).await?;
        }

        // A confirmed no-op is receipt-safe but must not manufacture hierarchy events.
        if current.parent_id == input.parent_id && current.position == input.position {
            let result = CatalogCategoryPlacementRecord {
                category_id: input.category_id,
                parent_id: current.parent_id,
                position: current.position,
            };
            record_product_operation_result(&result);
            txn.commit().await?;
            return Ok(result);
        }

        let previous = Self::schema_policy_snapshot_in(&txn, taxonomy.as_ref(), tenant_id).await?;
        let mut affected = taxonomy
            .move_category_in_tx(
                &txn,
                tenant_id,
                input.category_id,
                input.parent_id,
                input.position,
            )
            .await?;
        affected.sort_unstable();
        if affected.windows(2).any(|pair| pair[0] == pair[1])
            || affected.binary_search(&input.category_id).is_err()
        {
            return Err(super::taxonomy_projection_error(
                "invalid category move owner result",
            ));
        }
        // The owner may compact both sibling sets. Do not commit changes to
        // Taxonomy-only/deleted Product categories via this Product command.
        for id in &affected {
            load_live_category_owner_in(self, &txn, tenant_id, *id).await?;
        }
        let saved = load_live_category_owner_in(self, &txn, tenant_id, input.category_id).await?;
        if saved.parent_id != input.parent_id || saved.position != input.position {
            return Err(super::taxonomy_projection_error(
                "category move did not persist requested placement",
            ));
        }
        let saved_owner_revision = taxonomy
            .read_category_copy_in_tx(&txn, tenant_id, input.category_id, PLATFORM_FALLBACK_LOCALE)
            .await?
            .owner_revision;
        if Some(saved_owner_revision) != current_owner_revision.checked_add(1) {
            return Err(super::taxonomy_projection_error(
                "category move did not advance the canonical owner revision exactly once",
            ));
        }
        Self::validate_schema_policy_change_in(&txn, taxonomy.as_ref(), tenant_id, previous)
            .await?;
        for category_id in affected {
            txn.publish_in_tx(
                tenant_id,
                Some(actor_id),
                DomainEvent::CatalogCategoryUpdated { category_id },
            )
            .await?;
        }
        let result = CatalogCategoryPlacementRecord {
            category_id: input.category_id,
            parent_id: saved.parent_id,
            position: saved.position,
        };
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }

    pub async fn list_categories(
        &self,
        tenant_id: Uuid,
        locale: &str,
    ) -> CommerceResult<Vec<CatalogCategoryListRecord>> {
        let locale = normalize_locale_tag(locale).ok_or_else(|| {
            CommerceError::Validation("category locale must be a valid locale tag".into())
        })?;
        list_categories_from_taxonomy(self, tenant_id, &locale).await
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, %actor_id, category_id = %input.category_id, code = %input.code))]
    pub async fn create_category_group(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: CreateCategoryAttributeGroupInput,
    ) -> CommerceResult<ProductAttributeGroupRecord> {
        input.validate()?;
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        ensure_structural_category(&txn, tenant_id, input.category_id).await?;
        let group_id = current_product_operation_id().unwrap_or_else(generate_id);
        txn.execute_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            r#"
            INSERT INTO category_attribute_groups (
                id, tenant_id, category_id, code, inherited_from_group_id, position, metadata
            ) VALUES ($1, $2, $3, $4, NULL, $5, $6)
            "#,
            vec![
                group_id.into(),
                tenant_id.into(),
                input.category_id.into(),
                input.code.clone().into(),
                input.position.into(),
                input.metadata.clone().into(),
            ],
        ))
        .await?;
        for translation in &input.translations {
            insert_category_group_translation(&txn, group_id, translation).await?;
        }
        txn.publish_in_tx(
            tenant_id,
            Some(actor_id),
            DomainEvent::CatalogCategoryAttributesChanged {
                category_id: input.category_id,
            },
        )
        .await?;
        let result = ProductAttributeGroupRecord {
            id: group_id,
            owner_id: input.category_id,
            code: input.code,
        };
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, %actor_id, category_id = %input.category_id))]
    pub async fn set_category_schema_mode(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: SetCategorySchemaModeInput,
    ) -> CommerceResult<()> {
        input.validate()?;
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        lock_schema_for_policy_write(&txn, tenant_id).await?;
        let taxonomy_port = self.taxonomy();
        let previous_policies =
            Self::schema_policy_snapshot_in(&txn, taxonomy_port.as_ref(), tenant_id).await?;
        ensure_structural_category(&txn, tenant_id, input.category_id).await?;
        if let Some(schema_id) = input.schema_id {
            ensure_schema(&txn, tenant_id, schema_id).await?;
        }

        let snapshot = if let Some(source_category_id) = input.clone_from_category_id {
            let taxonomy_port = self.taxonomy();
            let form = Self::load_effective_form_for_category_in(
                &txn,
                taxonomy_port.as_ref(),
                tenant_id,
                source_category_id,
                &[],
            )
            .await?;
            for binding in &form.attributes {
                super::attribute_validation::validate_rule_option_references_in(
                    &txn,
                    tenant_id,
                    binding.attribute_id,
                    &binding.validation,
                )
                .await?;
                super::attribute_validation::validate_rule_option_references_in(
                    &txn,
                    tenant_id,
                    binding.attribute_id,
                    &binding.validation_overrides,
                )
                .await?;
            }
            serde_json::to_value(form.attributes)
                .map_err(|error| CommerceError::Validation(error.to_string()))?
        } else {
            Value::Object(Default::default())
        };

        txn.execute_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            r#"
            INSERT INTO category_attribute_schema_assignments (
                id, tenant_id, category_id, mode, schema_id, cloned_from_category_id, snapshot
            ) VALUES ($1, $2, $3, $4, $5, $6, $7)
            ON CONFLICT (tenant_id, category_id) DO UPDATE SET
                mode = EXCLUDED.mode,
                schema_id = EXCLUDED.schema_id,
                cloned_from_category_id = EXCLUDED.cloned_from_category_id,
                snapshot = EXCLUDED.snapshot,
                updated_at = CURRENT_TIMESTAMP
            "#,
            vec![
                generate_id().into(),
                tenant_id.into(),
                input.category_id.into(),
                input.mode.as_str().into(),
                input.schema_id.into(),
                input.clone_from_category_id.into(),
                snapshot.into(),
            ],
        ))
        .await?;

        Self::validate_schema_policy_change_in(
            &txn,
            taxonomy_port.as_ref(),
            tenant_id,
            previous_policies,
        )
        .await?;

        txn.publish_in_tx(
            tenant_id,
            Some(actor_id),
            DomainEvent::CatalogCategorySchemaModeChanged {
                category_id: input.category_id,
            },
        )
        .await?;
        record_product_operation_result(&());
        txn.commit().await?;
        Ok(())
    }

    pub async fn bind_category_attribute(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        input: BindCategoryAttributeInput,
    ) -> CommerceResult<()> {
        input.validate()?;
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        lock_schema_for_policy_write(&txn, tenant_id).await?;
        ensure_structural_category(&txn, tenant_id, input.category_id).await?;
        ensure_attribute(&txn, tenant_id, input.attribute_id).await?;
        super::attribute_validation::validate_required_locales_compatibility_in(
            &txn,
            tenant_id,
            input.attribute_id,
            &input.validation_overrides,
        )
        .await?;
        super::attribute_validation::validate_rule_option_references_in(
            &txn,
            tenant_id,
            input.attribute_id,
            &input.validation_overrides,
        )
        .await?;
        let taxonomy_port = self.taxonomy();
        let previous_policies =
            Self::schema_policy_snapshot_in(&txn, taxonomy_port.as_ref(), tenant_id).await?;
        let (axis_policy, default_axis) = resolve_binding_axis_policy_in(
            &txn,
            tenant_id,
            BindingOwner::Category(input.category_id),
            input.attribute_id,
            input.variant_axis_policy,
            input.default_variant_axis,
        )
        .await?;

        let group_id = match input.group_code.as_deref() {
            Some(code) => Some(
                load_category_group_id(&txn, tenant_id, input.category_id, code)
                    .await?
                    .ok_or_else(|| CommerceError::Validation("category group not found".into()))?,
            ),
            None => None,
        };

        txn.execute_raw(Statement::from_sql_and_values(
            txn.get_database_backend(),
            r#"
            INSERT INTO category_attributes (
                id, tenant_id, category_id, attribute_id, group_id, binding_kind,
                is_required, is_disabled, position, visibility_overrides,
                validation_overrides, metadata, variant_axis_policy, default_variant_axis
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
            ON CONFLICT (category_id, attribute_id) DO UPDATE SET
                group_id = EXCLUDED.group_id,
                binding_kind = EXCLUDED.binding_kind,
                is_required = EXCLUDED.is_required,
                is_disabled = EXCLUDED.is_disabled,
                position = EXCLUDED.position,
                visibility_overrides = EXCLUDED.visibility_overrides,
                validation_overrides = EXCLUDED.validation_overrides,
                metadata = EXCLUDED.metadata,
                variant_axis_policy = EXCLUDED.variant_axis_policy,
                default_variant_axis = EXCLUDED.default_variant_axis
            "#,
            vec![
                generate_id().into(),
                tenant_id.into(),
                input.category_id.into(),
                input.attribute_id.into(),
                group_id.into(),
                input.binding_kind.as_str().into(),
                input.is_required.into(),
                input.is_disabled.into(),
                input.position.into(),
                input.visibility_overrides.clone().into(),
                input.validation_overrides.clone().into(),
                input.metadata.clone().into(),
                axis_policy.as_str().into(),
                default_axis.into(),
            ],
        ))
        .await?;

        Self::validate_schema_policy_change_in(
            &txn,
            taxonomy_port.as_ref(),
            tenant_id,
            previous_policies,
        )
        .await?;

        txn.publish_in_tx(
            tenant_id,
            Some(actor_id),
            DomainEvent::CatalogCategoryAttributesChanged {
                category_id: input.category_id,
            },
        )
        .await?;
        record_product_operation_result(&());
        txn.commit().await?;
        Ok(())
    }
}

#[derive(FromQueryResult)]
struct ProductCategoryTaxonomyReadRow {
    id: Uuid,
    code: String,
    kind: String,
}

#[derive(Clone, Debug)]
struct CategoryNavigationPath {
    path: String,
    level: i32,
}

// Fixed owner-local queries; caller-controlled identifiers never enter SQL.
// LIMIT 1 keeps the evidence bounded independently of dependent row counts.
const CATEGORY_DELETE_REFERENCE_QUERIES: &[(super::CatalogCategoryDeleteDependency, &str)] = &[
    (
        super::CatalogCategoryDeleteDependency::PrimaryProduct,
        "SELECT 1 FROM products WHERE tenant_id = $1 AND primary_category_id = $2 LIMIT 1",
    ),
    (
        super::CatalogCategoryDeleteDependency::ProductAssignment,
        "SELECT 1 FROM product_categories WHERE tenant_id = $1 AND category_id = $2 LIMIT 1",
    ),
    (
        super::CatalogCategoryDeleteDependency::VirtualProductAssignment,
        "SELECT 1 FROM virtual_category_product_assignments WHERE tenant_id = $1 AND category_id = $2 LIMIT 1",
    ),
    (
        super::CatalogCategoryDeleteDependency::ClonedSchemaSource,
        "SELECT 1 FROM category_attribute_schema_assignments WHERE tenant_id = $1 AND cloned_from_category_id = $2 AND category_id <> $2 LIMIT 1",
    ),
    (
        super::CatalogCategoryDeleteDependency::InheritedAttributeGroup,
        "SELECT 1 FROM category_attribute_groups g JOIN category_attribute_groups source ON source.tenant_id = g.tenant_id AND source.id = g.inherited_from_group_id WHERE g.tenant_id = $1 AND source.category_id = $2 AND g.category_id <> $2 LIMIT 1",
    ),
    (
        super::CatalogCategoryDeleteDependency::ExternalAttributeGroupBinding,
        "SELECT 1 FROM category_attributes a JOIN category_attribute_groups g ON g.tenant_id = a.tenant_id AND g.id = a.group_id WHERE a.tenant_id = $1 AND g.category_id = $2 AND a.category_id <> $2 LIMIT 1",
    ),
    (
        super::CatalogCategoryDeleteDependency::LocalSchemaAssignment,
        "SELECT 1 FROM category_attribute_schema_assignments WHERE tenant_id = $1 AND category_id = $2 LIMIT 1",
    ),
    (
        super::CatalogCategoryDeleteDependency::LocalAttributeGroup,
        "SELECT 1 FROM category_attribute_groups WHERE tenant_id = $1 AND category_id = $2 LIMIT 1",
    ),
    (
        super::CatalogCategoryDeleteDependency::LocalAttributeBinding,
        "SELECT 1 FROM category_attributes WHERE tenant_id = $1 AND category_id = $2 LIMIT 1",
    ),
    (
        super::CatalogCategoryDeleteDependency::LocalSeo,
        "SELECT 1 FROM catalog_category_seo_translations WHERE tenant_id = $1 AND category_id = $2 LIMIT 1",
    ),
];

async fn category_used_in_virtual_rule_in(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
) -> CommerceResult<bool> {
    #[derive(FromQueryResult)]
    struct RuleRow {
        id: Uuid,
        rule_config: Value,
    }
    // Parse the canonical rule shape, not a textual UUID comparison: accepted
    // UUID spellings need not match the canonical hyphenated lowercase string.
    let mut after: Option<Uuid> = None;
    loop {
        let rows = RuleRow::find_by_statement(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id, rule_config FROM catalog_categories WHERE tenant_id = $1 AND id <> $2 AND deleted_at IS NULL AND kind = 'virtual' AND ($3::uuid IS NULL OR id > $3) ORDER BY id LIMIT 128",
            vec![tenant_id.into(), category_id.into(), after.into()],
        )).all(txn).await?;
        if rows.is_empty() {
            return Ok(false);
        }
        for row in &rows {
            let rule = parse_virtual_category_rule_v1(&row.rule_config).map_err(|_| {
                super::taxonomy_projection_error(
                    "persisted virtual category rule is invalid during deletion preflight",
                )
            })?;
            if rule.primary_category_subtree_id == Some(category_id) {
                return Ok(true);
            }
        }
        after = rows.last().map(|row| row.id);
    }
}

fn validate_category_copy_snapshot(
    snapshot: &crate::ports::ProductTaxonomyCategoryCopySnapshot,
    category_id: Uuid,
    locale: &str,
) -> CommerceResult<()> {
    if snapshot.category_id != category_id
        || snapshot.locale != locale
        || snapshot.owner_revision <= 0
    {
        return Err(super::taxonomy_projection_error(
            "category copy owner identity or revision is invalid",
        ));
    }
    Ok(())
}

async fn load_live_category_owner_in(
    service: &ProductCatalogSchemaService,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
) -> CommerceResult<crate::ports::ProductTaxonomyCategorySnapshot> {
    let row = ProductCategoryTaxonomyReadRow::find_by_statement(
        Statement::from_sql_and_values(
            txn.get_database_backend(),
            "SELECT id, code, kind FROM catalog_categories WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL",
            vec![tenant_id.into(), category_id.into()],
        ),
    ).one(txn).await?.ok_or_else(|| CommerceError::Validation("category not found".into()))?;
    let owners = service
        .taxonomy()
        .load_scoped_categories(
            TaxonomyConnection::Transaction(txn),
            tenant_id,
            Some(&[category_id]),
            PLATFORM_FALLBACK_LOCALE,
            Some(PLATFORM_FALLBACK_LOCALE),
        )
        .await?;
    let mut owners = index_taxonomy_category_owners(&[row], owners)?;
    let owner = owners.remove(&category_id).ok_or_else(|| {
        super::taxonomy_projection_error(
            "Product category is missing its Taxonomy owner projection",
        )
    })?;
    if owner.position < 0 {
        return Err(super::taxonomy_projection_error(
            "Product category has a negative Taxonomy sibling position",
        ));
    }
    Ok(owner)
}

/// Resolve only the selected parent's live Product ancestry under the caller's
/// schema/hierarchy writer fence. A directory listing limit must not govern a
/// point mutation. Preserve the directory's visible-root boundary semantics.
async fn load_category_parent_path_in(
    service: &ProductCatalogSchemaService,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    parent_id: Uuid,
) -> CommerceResult<CategoryNavigationPath> {
    let mut current = Some(parent_id);
    let mut visited = HashSet::new();
    let mut slugs = Vec::new();

    while let Some(id) = current {
        let row = ProductCategoryTaxonomyReadRow::find_by_statement(
            Statement::from_sql_and_values(
                txn.get_database_backend(),
                "SELECT id, code, kind FROM catalog_categories WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL",
                vec![tenant_id.into(), id.into()],
            ),
        )
        .one(txn)
        .await?;
        let Some(row) = row else {
            if slugs.is_empty() {
                return Err(CommerceError::Validation(
                    "parent category not found".into(),
                ));
            }
            // The previous strict owner read already validated this Taxonomy parent.
            // A parent outside the live Product selection ends the visible path.
            break;
        };

        if !visited.insert(id) {
            return Err(super::taxonomy_projection_error(
                "Product category Taxonomy hierarchy projection contains a cycle",
            ));
        }
        if slugs.len() == MAX_CATEGORY_CREATE_ANCESTORS {
            return Err(CommerceError::Validation(
                "category hierarchy cannot exceed depth 16".into(),
            ));
        }

        let owners = service
            .taxonomy()
            .load_scoped_categories(
                TaxonomyConnection::Transaction(txn),
                tenant_id,
                Some(&[id]),
                PLATFORM_FALLBACK_LOCALE,
                Some(PLATFORM_FALLBACK_LOCALE),
            )
            .await?;
        let mut owners = index_taxonomy_category_owners(&[row], owners)?;
        let owner = owners.remove(&id).ok_or_else(|| {
            super::taxonomy_projection_error(
                "Product category is missing its Taxonomy owner projection",
            )
        })?;
        if owner.position < 0 {
            return Err(super::taxonomy_projection_error(
                "Product category has a negative Taxonomy sibling position",
            ));
        }
        current = owner.parent_id;
        slugs.push(owner.slug);
    }

    let level = (slugs.len() - 1) as i32;
    slugs.reverse();
    Ok(CategoryNavigationPath {
        path: slugs.join("/"),
        level,
    })
}

async fn list_categories_from_taxonomy(
    service: &ProductCatalogSchemaService,
    tenant_id: Uuid,
    locale: &str,
) -> CommerceResult<Vec<CatalogCategoryListRecord>> {
    // The owner reader performs multiple queries. Keep Product rows, parent links and
    // localized slugs on one snapshot so a concurrent Taxonomy reparent cannot mix them.
    let txn = service.db.begin().await?;
    if txn.get_database_backend() == DatabaseBackend::Postgres {
        txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .await?;
    }

    let (rows, owners) = load_category_taxonomy_snapshot(service, &txn, tenant_id, locale).await?;
    let records = compose_taxonomy_category_list_records(rows, owners)?;
    txn.commit().await?;
    Ok(records)
}

async fn load_category_taxonomy_snapshot<C>(
    service: &ProductCatalogSchemaService,
    connection: &C,
    tenant_id: Uuid,
    locale: &str,
) -> CommerceResult<(
    Vec<ProductCategoryTaxonomyReadRow>,
    Vec<crate::ports::ProductTaxonomyCategorySnapshot>,
)>
where
    C: ConnectionTrait + AsTaxonomyConnection,
{
    let rows = ProductCategoryTaxonomyReadRow::find_by_statement(Statement::from_sql_and_values(
        connection.get_database_backend(),
        r#"
        SELECT c.id, c.code, c.kind
        FROM catalog_categories c
        WHERE c.tenant_id = $1 AND c.deleted_at IS NULL
        ORDER BY c.id ASC
        LIMIT $2
        "#,
        vec![
            tenant_id.into(),
            ((super::MAX_SCHEMA_LIST_ROWS + 1) as i64).into(),
        ],
    ))
    .all(connection)
    .await?;
    super::ensure_schema_list_within_limit(rows.len(), "category")?;

    if rows.is_empty() {
        return Ok((rows, Vec::new()));
    }

    let taxonomy_category_ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let owners = service
        .taxonomy()
        .load_scoped_categories(
            connection.as_taxonomy_connection(),
            tenant_id,
            Some(&taxonomy_category_ids),
            locale,
            Some(PLATFORM_FALLBACK_LOCALE),
        )
        .await?;

    Ok((rows, owners))
}

fn compose_taxonomy_category_list_records(
    rows: Vec<ProductCategoryTaxonomyReadRow>,
    owners: Vec<crate::ports::ProductTaxonomyCategorySnapshot>,
) -> CommerceResult<Vec<CatalogCategoryListRecord>> {
    let mut owners = index_taxonomy_category_owners(&rows, owners)?;
    let (hierarchy_order, navigation_paths) = taxonomy_category_hierarchy_and_paths(&owners)?;
    let order_by_id = hierarchy_order
        .into_iter()
        .enumerate()
        .map(|(index, category_id)| (category_id, index))
        .collect::<HashMap<_, _>>();
    let mut rows = rows;
    rows.sort_by_key(|row| order_by_id.get(&row.id).copied().unwrap_or(usize::MAX));

    rows.into_iter()
        .map(|row| {
            let owner = owners.remove(&row.id).ok_or_else(|| {
                super::taxonomy_projection_error(
                    "Product category is missing its Taxonomy owner projection",
                )
            })?;
            let navigation = navigation_paths.get(&row.id).ok_or_else(|| {
                super::taxonomy_projection_error(
                    "Product category is missing its Taxonomy navigation path",
                )
            })?;

            CatalogCategoryListRow {
                id: row.id,
                parent_id: owner.parent_id,
                code: row.code,
                slug: owner.slug,
                path: navigation.path.clone(),
                kind: row.kind,
                name: owner.name,
                image_media_id: owner.image_media_id,
            }
            .try_into()
        })
        .collect()
}

fn index_taxonomy_category_owners(
    rows: &[ProductCategoryTaxonomyReadRow],
    owners: Vec<crate::ports::ProductTaxonomyCategorySnapshot>,
) -> CommerceResult<HashMap<Uuid, crate::ports::ProductTaxonomyCategorySnapshot>> {
    let requested_ids = rows.iter().map(|row| row.id).collect::<HashSet<_>>();
    if requested_ids.len() != rows.len() {
        return Err(super::taxonomy_projection_error(
            "Product category snapshot contains duplicate Product identities",
        ));
    }

    let mut owner_by_id = HashMap::with_capacity(owners.len());
    for owner in owners {
        if !requested_ids.contains(&owner.id) {
            return Err(super::taxonomy_projection_error(
                "Product category Taxonomy read returned an unrequested owner",
            ));
        }
        if owner_by_id.insert(owner.id, owner).is_some() {
            return Err(super::taxonomy_projection_error(
                "Product category Taxonomy read returned duplicate owners",
            ));
        }
    }

    for row in rows {
        let owner = owner_by_id.get(&row.id).ok_or_else(|| {
            super::taxonomy_projection_error(
                "Product category is missing its Taxonomy owner projection",
            )
        })?;
        let expected_key = canonical_key_for_product_category(row.id);
        if owner.canonical_key != expected_key {
            return Err(super::taxonomy_projection_error(
                "Product category has incompatible Taxonomy canonical key",
            ));
        }
        if owner.scope_type != "module"
            || owner.scope_value.as_deref() != Some(PRODUCT_TAXONOMY_SCOPE)
        {
            return Err(super::taxonomy_projection_error(
                "Product category has incompatible Taxonomy scope",
            ));
        }
        if owner.available_locales.is_empty() {
            return Err(super::taxonomy_projection_error(
                "Product category has no canonical Taxonomy localized copy",
            ));
        }
        if owner.slug.trim().is_empty() {
            return Err(super::taxonomy_projection_error(
                "Product category has an empty Taxonomy route slug",
            ));
        }
    }

    Ok(owner_by_id)
}

fn taxonomy_category_hierarchy_and_paths(
    owners: &HashMap<Uuid, crate::ports::ProductTaxonomyCategorySnapshot>,
) -> CommerceResult<(Vec<Uuid>, HashMap<Uuid, CategoryNavigationPath>)> {
    let hierarchy_order = taxonomy_category_hierarchy_order(owners)?;
    let mut navigation_paths: HashMap<Uuid, CategoryNavigationPath> =
        HashMap::with_capacity(owners.len());

    for category_id in &hierarchy_order {
        let owner = owners.get(category_id).ok_or_else(|| {
            super::taxonomy_projection_error(
                "Product category is missing its Taxonomy hierarchy projection",
            )
        })?;
        // A validated Taxonomy parent outside the live Product subset is a visible-root
        // boundary; keep its parent_id in the record, but start the visible path here.
        let (path, level) = match owner.parent_id {
            Some(parent_id) => match navigation_paths.get(&parent_id) {
                Some(parent) => {
                    let level = parent.level.checked_add(1).ok_or_else(|| {
                        super::taxonomy_projection_error(
                            "Product category Taxonomy hierarchy depth exceeds supported bounds",
                        )
                    })?;
                    (format!("{}/{}", parent.path, owner.slug), level)
                }
                None => (owner.slug.clone(), 0),
            },
            None => (owner.slug.clone(), 0),
        };

        navigation_paths.insert(
            category_id.to_owned(),
            CategoryNavigationPath { path, level },
        );
    }

    Ok((hierarchy_order, navigation_paths))
}

fn taxonomy_category_hierarchy_order(
    owners: &HashMap<Uuid, crate::ports::ProductTaxonomyCategorySnapshot>,
) -> CommerceResult<Vec<Uuid>> {
    let mut roots = Vec::new();
    let mut children_by_parent = HashMap::<Uuid, Vec<Uuid>>::new();

    for owner in owners.values() {
        if owner.position < 0 {
            return Err(super::taxonomy_projection_error(
                "Product category has a negative Taxonomy sibling position",
            ));
        }
        // The strict Taxonomy provider validates parent existence and scope even when
        // the parent is outside this live Product selection.
        match owner.parent_id {
            Some(parent_id) if owners.contains_key(&parent_id) => {
                children_by_parent
                    .entry(parent_id)
                    .or_default()
                    .push(owner.id);
            }
            _ => roots.push(owner.id),
        }
    }

    let sort_siblings = |category_ids: &mut Vec<Uuid>| {
        category_ids.sort_by(|left_id, right_id| {
            match (owners.get(left_id), owners.get(right_id)) {
                (Some(left), Some(right)) => left
                    .position
                    .cmp(&right.position)
                    .then_with(|| left.canonical_key.cmp(&right.canonical_key))
                    .then_with(|| left.id.cmp(&right.id)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => left_id.cmp(right_id),
            }
        });
    };
    sort_siblings(&mut roots);
    for children in children_by_parent.values_mut() {
        sort_siblings(children);
    }

    fn append_subtree(
        category_id: Uuid,
        children_by_parent: &HashMap<Uuid, Vec<Uuid>>,
        ordered: &mut Vec<Uuid>,
    ) {
        ordered.push(category_id);
        if let Some(children) = children_by_parent.get(&category_id) {
            for child_id in children {
                append_subtree(*child_id, children_by_parent, ordered);
            }
        }
    }

    let mut ordered = Vec::with_capacity(owners.len());
    for root_id in roots {
        append_subtree(root_id, &children_by_parent, &mut ordered);
    }
    if ordered.len() != owners.len() {
        return Err(super::taxonomy_projection_error(
            "Product Category Taxonomy hierarchy projection contains a cycle",
        ));
    }
    Ok(ordered)
}

async fn write_category_seo_translation_in_tx(
    txn: &ProductWriteTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
    translation: &CategoryTranslationInput,
) -> CommerceResult<()> {
    if !category_translation_has_seo(translation) {
        return Ok(());
    }
    ensure_category_seo_backend(
        txn.get_database_backend(),
        std::slice::from_ref(translation),
    )?;

    txn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        r#"
        INSERT INTO catalog_category_seo_translations (
            tenant_id, category_id, locale, meta_title, meta_description
        ) VALUES ($1, $2, $3, $4, $5)
        "#,
        vec![
            tenant_id.into(),
            category_id.into(),
            translation.locale.clone().into(),
            translation.meta_title.clone().into(),
            translation.meta_description.clone().into(),
        ],
    ))
    .await?;
    Ok(())
}

fn ensure_category_seo_backend(
    backend: DatabaseBackend,
    translations: &[CategoryTranslationInput],
) -> CommerceResult<()> {
    if backend != DatabaseBackend::Postgres && translations.iter().any(category_translation_has_seo)
    {
        return Err(CommerceError::Validation(
            "Category SEO storage requires PostgreSQL".into(),
        ));
    }
    Ok(())
}

fn category_translation_has_seo(translation: &CategoryTranslationInput) -> bool {
    translation.meta_title.is_some() || translation.meta_description.is_some()
}

async fn sync_created_category_to_taxonomy_in_tx(
    service: &ProductCatalogSchemaService,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
    input: &CreateCatalogCategoryInput,
    translations: &[CategoryTranslationInput],
) -> CommerceResult<()> {
    for translation in translations {
        service
            .taxonomy()
            .sync_category_translation_in_tx(
                txn,
                tenant_id,
                crate::ports::ProductTaxonomyCategoryTranslationInput {
                    category_id,
                    module_scope: PRODUCT_TAXONOMY_SCOPE.to_owned(),
                    canonical_key: canonical_key_for_product_category(category_id),
                    locale: translation.locale.clone(),
                    name: translation.name.clone(),
                    slug: input.slug.clone(),
                    aliases: Vec::new(),
                    description: translation.description.clone(),
                    parent_id: input.parent_id,
                    position: input.position,
                },
            )
            .await?;
    }

    Ok(())
}

/// Confirm a live structural Product category, and keep its row locked during
/// the Taxonomy write when the caller supplies a transaction.
pub async fn product_category_image_owner_key(
    conn: TaxonomyConnection<'_>,
    tenant_id: Uuid,
    category_id: Uuid,
) -> CommerceResult<Option<String>> {
    #[derive(FromQueryResult)]
    struct CategoryIdentity {
        id: Uuid,
    }

    async fn read<C: ConnectionTrait>(
        conn: &C,
        tenant_id: Uuid,
        category_id: Uuid,
        lock: bool,
    ) -> CommerceResult<Option<Uuid>> {
        let backend = conn.get_database_backend();
        let base = "SELECT id FROM catalog_categories WHERE tenant_id = $1 AND id = $2 AND deleted_at IS NULL AND kind = 'structural'";
        let sql = if lock && backend == DatabaseBackend::Postgres {
            format!("{base} FOR UPDATE")
        } else {
            base.to_owned()
        };
        Ok(
            CategoryIdentity::find_by_statement(Statement::from_sql_and_values(
                backend,
                sql,
                vec![tenant_id.into(), category_id.into()],
            ))
            .one(conn)
            .await?
            .map(|row| row.id),
        )
    }

    let id = match conn {
        TaxonomyConnection::Connection(db) => read(db, tenant_id, category_id, false).await?,
        TaxonomyConnection::Transaction(txn) => read(txn, tenant_id, category_id, true).await?,
    };
    Ok(id.map(canonical_key_for_product_category))
}

fn canonical_key_for_product_category(category_id: Uuid) -> String {
    format!("product-category-{category_id}")
}

fn validate_taxonomy_category_route(slug: &str, position: i32) -> CommerceResult<()> {
    if position < 0 {
        return Err(CommerceError::Validation(
            "category position must be zero or greater".into(),
        ));
    }
    let normalized = crate::services::catalog::helpers::slugify(slug);
    if normalized.is_empty() {
        return Err(CommerceError::Validation(
            "category slug must have a Taxonomy route representation".into(),
        ));
    }
    if normalized.as_str() != slug {
        return Err(CommerceError::Validation(format!(
            "category slug must already be canonical for Taxonomy routing: {normalized}"
        )));
    }
    if normalized.len() > TAXONOMY_CATEGORY_ROUTE_KEY_MAX_BYTES {
        return Err(CommerceError::Validation(format!(
            "category slug must not exceed {TAXONOMY_CATEGORY_ROUTE_KEY_MAX_BYTES} bytes"
        )));
    }
    Ok(())
}

fn normalize_category_translations(
    translations: &[CategoryTranslationInput],
) -> CommerceResult<Vec<CategoryTranslationInput>> {
    let mut seen_locales = HashSet::new();
    translations
        .iter()
        .map(|translation| {
            let locale = normalize_locale_tag(&translation.locale).ok_or_else(|| {
                CommerceError::Validation("category translation locale is invalid".into())
            })?;
            if !seen_locales.insert(locale.clone()) {
                return Err(CommerceError::Validation(format!(
                    "category translation locale {locale} occurs more than once after normalization"
                )));
            }

            let name = translation.name.trim();
            if name.is_empty() || name.chars().count() > 120 || name.contains('\0') {
                return Err(CommerceError::Validation(
                    "category translation name must be 1..120 characters and contain no NUL for Taxonomy ownership"
                        .into(),
                ));
            }
            let description = translation
                .description
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            if description
                .as_deref()
                .is_some_and(|value| value.chars().count() > 2_000 || value.contains('\0'))
            {
                return Err(CommerceError::Validation(
                    "category translation description must not exceed 2000 characters or contain NUL".into(),
                ));
            }
            if translation
                .meta_title
                .as_deref()
                .is_some_and(|value| value.chars().count() > 255 || value.contains('\0'))
            {
                return Err(CommerceError::Validation(
                    "category translation meta_title must not exceed 255 characters or contain NUL".into(),
                ));
            }
            if translation
                .meta_description
                .as_deref()
                .is_some_and(|value| value.chars().count() > 500 || value.contains('\0'))
            {
                return Err(CommerceError::Validation(
                    "category translation meta_description must not exceed 500 characters or contain NUL".into(),
                ));
            }

            Ok(CategoryTranslationInput {
                locale,
                name: name.to_string(),
                description,
                meta_title: translation
                    .meta_title
                    .as_ref()
                    .filter(|value| !value.trim().is_empty())
                    .cloned(),
                meta_description: translation
                    .meta_description
                    .as_ref()
                    .filter(|value| !value.trim().is_empty())
                    .cloned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translation(locale: &str, name: &str) -> CategoryTranslationInput {
        CategoryTranslationInput {
            locale: locale.to_string(),
            name: name.to_string(),
            description: None,
            meta_title: None,
            meta_description: None,
        }
    }

    fn taxonomy_owner_category(
        id: Uuid,
        name: &str,
        slug: &str,
        parent_id: Option<Uuid>,
    ) -> crate::ports::ProductTaxonomyCategorySnapshot {
        crate::ports::ProductTaxonomyCategorySnapshot {
            id,
            parent_id,
            canonical_key: canonical_key_for_product_category(id),
            scope_type: "module".to_string(),
            scope_value: Some(PRODUCT_TAXONOMY_SCOPE.to_string()),
            slug: slug.to_string(),
            name: name.to_string(),
            description: None,
            position: 0,
            available_locales: vec!["en".to_string()],
            image_media_id: None,
        }
    }

    fn taxonomy_read_row(id: Uuid) -> ProductCategoryTaxonomyReadRow {
        ProductCategoryTaxonomyReadRow {
            id,
            code: "product-code".to_string(),
            kind: "structural".to_string(),
        }
    }

    #[test]
    fn category_translations_are_canonicalized() {
        let normalized = normalize_category_translations(&[
            translation(" EN_us ", " English "),
            translation("fr_FR", "Français"),
        ])
        .expect("valid category translations");

        assert_eq!(normalized[0].locale, "en-US");
        assert_eq!(normalized[0].name, "English");
        assert_eq!(normalized[1].locale, "fr-FR");
    }

    #[test]
    fn category_translations_reject_nul_in_text_fields() {
        let mut invalid_name = translation("en-US", "Category");
        invalid_name.name.push('\0');
        assert!(normalize_category_translations(&[invalid_name]).is_err());

        let mut invalid_description = translation("en-US", "Category");
        invalid_description.description = Some("bad\0description".to_owned());
        assert!(normalize_category_translations(&[invalid_description]).is_err());

        let mut invalid_meta_title = translation("en-US", "Category");
        invalid_meta_title.meta_title = Some("bad\0title".to_owned());
        assert!(normalize_category_translations(&[invalid_meta_title]).is_err());

        let mut invalid_meta_description = translation("en-US", "Category");
        invalid_meta_description.meta_description = Some("bad\0description".to_owned());
        assert!(normalize_category_translations(&[invalid_meta_description]).is_err());
    }

    #[test]
    fn category_translations_reject_normalized_locale_duplicates() {
        let error = normalize_category_translations(&[
            translation("en_us", "English"),
            translation("en-US", "English duplicate"),
        ])
        .expect_err("equivalent locale tags must not coexist");

        assert!(error.to_string().contains("occurs more than once"));
    }

    #[test]
    fn category_translations_reject_invalid_locale_and_empty_name() {
        assert!(normalize_category_translations(&[translation(" ", "English")]).is_err());
        assert!(normalize_category_translations(&[translation("en", "   ")]).is_err());
    }

    #[test]
    fn category_taxonomy_create_normalizes_canonical_copy() {
        let mut input = translation("en_us", " Canonical name ");
        input.description = Some("  Canonical description  ".to_string());

        let normalized = normalize_category_translations(&[input]).expect("canonical copy");
        assert_eq!(normalized[0].locale, "en-US");
        assert_eq!(normalized[0].name, "Canonical name");
        assert_eq!(
            normalized[0].description.as_deref(),
            Some("Canonical description")
        );

        let mut empty_description = translation("fr", "Nom");
        empty_description.description = Some("   ".to_string());
        let normalized =
            normalize_category_translations(&[empty_description]).expect("empty description");
        assert_eq!(normalized[0].description, None);
    }

    #[test]
    fn category_taxonomy_create_rejects_incompatible_canonical_input() {
        assert!(validate_taxonomy_category_route("Summer Sale", 0).is_err());
        assert!(validate_taxonomy_category_route("summer-sale", -1).is_err());
        assert!(validate_taxonomy_category_route(&"a".repeat(121), 0).is_err());

        let oversized_name = "n".repeat(121);
        assert!(normalize_category_translations(&[translation("en", &oversized_name)]).is_err());

        let mut oversized_description = translation("en", "Name");
        oversized_description.description = Some("d".repeat(2_001));
        assert!(normalize_category_translations(&[oversized_description]).is_err());
    }

    #[test]
    fn category_taxonomy_read_composes_owner_copy_and_current_path() {
        let id = Uuid::new_v4();
        let parent_id = Uuid::new_v4();
        let records = compose_taxonomy_category_list_records(
            vec![taxonomy_read_row(id), taxonomy_read_row(parent_id)],
            vec![
                taxonomy_owner_category(id, "Taxonomy name", "taxonomy-slug", Some(parent_id)),
                taxonomy_owner_category(parent_id, "Taxonomy parent", "taxonomy-parent", None),
            ],
        )
        .expect("Taxonomy-backed Product category list");

        assert_eq!(records.len(), 2);
        assert_eq!(records[0].id, parent_id);
        assert_eq!(records[0].path, "taxonomy-parent");

        let record = &records[1];
        assert_eq!(record.id, id);
        assert_eq!(record.parent_id, Some(parent_id));
        assert_eq!(record.name, "Taxonomy name");
        assert_eq!(record.slug, "taxonomy-slug");
        assert_eq!(record.code, "product-code");
        assert_eq!(record.path, "taxonomy-parent/taxonomy-slug");
        assert!(matches!(record.kind, CatalogCategoryKind::Structural));
    }

    #[test]
    fn category_taxonomy_read_rejects_missing_owner() {
        let id = Uuid::new_v4();
        let error = compose_taxonomy_category_list_records(vec![taxonomy_read_row(id)], Vec::new())
            .expect_err("missing Taxonomy owner must fail closed");
        assert!(matches!(
            &error,
            CommerceError::Core(rustok_core::error::Error::Internal(_))
        ));
        assert!(
            error
                .to_string()
                .contains("missing its Taxonomy owner projection")
        );
    }

    #[test]
    fn category_taxonomy_read_rejects_duplicate_or_unrequested_owner_rows() {
        let id = Uuid::new_v4();
        let owner = taxonomy_owner_category(id, "A", "a", None);
        let duplicate_error = compose_taxonomy_category_list_records(
            vec![taxonomy_read_row(id)],
            vec![owner.clone(), owner],
        )
        .expect_err("repeated owner identity must not silently overwrite");
        assert!(duplicate_error.to_string().contains("duplicate owners"));

        let extra_id = Uuid::new_v4();
        let unexpected_error = compose_taxonomy_category_list_records(
            vec![taxonomy_read_row(id)],
            vec![
                taxonomy_owner_category(id, "A", "a", None),
                taxonomy_owner_category(extra_id, "Extra", "extra", None),
            ],
        )
        .expect_err("unrequested scoped owner must be refused");
        assert!(unexpected_error.to_string().contains("unrequested owner"));
    }

    #[test]
    fn category_taxonomy_directory_order_and_paths_use_owner_hierarchy() {
        let first_root = Uuid::new_v4();
        let second_root = Uuid::new_v4();
        let first_child = Uuid::new_v4();
        let second_child = Uuid::new_v4();

        let mut first_root_owner = taxonomy_owner_category(first_root, "First", "first", None);
        first_root_owner.position = 0;
        let mut second_root_owner = taxonomy_owner_category(second_root, "Second", "second", None);
        second_root_owner.position = 1;
        let mut first_child_owner =
            taxonomy_owner_category(first_child, "First child", "first-child", Some(first_root));
        first_child_owner.position = 0;
        let mut second_child_owner = taxonomy_owner_category(
            second_child,
            "Second child",
            "second-child",
            Some(first_root),
        );
        second_child_owner.position = 1;

        let records = compose_taxonomy_category_list_records(
            vec![
                taxonomy_read_row(second_root),
                taxonomy_read_row(second_child),
                taxonomy_read_row(first_child),
                taxonomy_read_row(first_root),
            ],
            vec![
                second_child_owner,
                second_root_owner,
                first_child_owner,
                first_root_owner,
            ],
        )
        .expect("Taxonomy hierarchy ordered Product schema directory");

        assert_eq!(
            records.iter().map(|record| record.id).collect::<Vec<_>>(),
            vec![first_root, first_child, second_child, second_root]
        );
        assert_eq!(records[0].path, "first");
        assert_eq!(records[1].path, "first/first-child");
        assert_eq!(records[2].path, "first/second-child");
        assert_eq!(records[3].path, "second");
    }

    #[test]
    fn category_taxonomy_directory_uses_visible_root_for_parent_outside_live_product_subset() {
        let child_id = Uuid::new_v4();
        let parent_id = Uuid::new_v4();
        let records = compose_taxonomy_category_list_records(
            vec![taxonomy_read_row(child_id)],
            vec![taxonomy_owner_category(
                child_id,
                "Child",
                "child",
                Some(parent_id),
            )],
        )
        .expect("a strict owner snapshot may have a parent outside the live Product subset");

        assert_eq!(records.len(), 1);
        assert_eq!(records[0].parent_id, Some(parent_id));
        assert_eq!(records[0].path, "child");
    }

    #[test]
    fn category_taxonomy_directory_order_fails_closed_on_invalid_owner_ordering() {
        let negative = Uuid::new_v4();
        let mut negative_owner = taxonomy_owner_category(negative, "Negative", "negative", None);
        negative_owner.position = -1;
        let error = compose_taxonomy_category_list_records(
            vec![taxonomy_read_row(negative)],
            vec![negative_owner],
        )
        .expect_err("negative canonical sibling position must fail closed");
        assert!(
            error
                .to_string()
                .contains("negative Taxonomy sibling position")
        );

        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let a_owner = taxonomy_owner_category(a, "A", "a", Some(b));
        let b_owner = taxonomy_owner_category(b, "B", "b", Some(a));
        let error = compose_taxonomy_category_list_records(
            vec![taxonomy_read_row(a), taxonomy_read_row(b)],
            vec![a_owner, b_owner],
        )
        .expect_err("cyclic canonical hierarchy must fail closed");
        assert!(error.to_string().contains("contains a cycle"));
    }

    #[test]
    fn category_seo_create_does_not_materialize_blank_copy() {
        let mut input = translation("en", "Name");
        input.meta_title = Some("   ".into());
        input.meta_description = Some("\t\n".into());
        let normalized = normalize_category_translations(&[input]).unwrap();
        assert_eq!(normalized[0].meta_title, None);
        assert_eq!(normalized[0].meta_description, None);
        assert!(!category_translation_has_seo(&normalized[0]));
        assert!(ensure_category_seo_backend(DatabaseBackend::Sqlite, &normalized).is_ok());
    }

    #[test]
    fn category_seo_create_refuses_nonempty_copy_on_unsupported_storage() {
        let mut input = translation("en", "Name");
        input.meta_title = Some("SEO title".into());
        let normalized = normalize_category_translations(&[input]).unwrap();
        assert!(ensure_category_seo_backend(DatabaseBackend::Sqlite, &normalized).is_err());
        assert!(ensure_category_seo_backend(DatabaseBackend::Postgres, &normalized).is_ok());
    }

    #[test]
    fn category_seo_detects_localized_metadata() {
        let mut input = translation("en", "Name");
        assert!(!category_translation_has_seo(&input));

        input.meta_title = Some("SEO title".to_string());
        assert!(category_translation_has_seo(&input));

        input.meta_title = None;
        input.meta_description = Some("SEO description".to_string());
        assert!(category_translation_has_seo(&input));
    }
}
