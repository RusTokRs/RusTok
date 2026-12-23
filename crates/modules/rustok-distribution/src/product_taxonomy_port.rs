/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Adapter implementing `rustok_product::ports::ProductTaxonomyPort` for the Product catalog.
//!
//! Provides term name resolution, tag registration, category translation synchronization,
//! and category snapshot reading without exposing private Taxonomy entities or table structures to Product.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_product::ports::{NativeProductTaxonomyPort, TaxonomyConnection};
use rustok_product::{
    CommerceError,
    category_image_admin::CategoryImageScope,
    media_presentation::{MediaPublicImageProvider, resolve_product_image_url},
    services::product_category_image_owner_key,
};
use rustok_product_ports::{
    CategoryImageSnapshot, CategoryImageWrite, ProductTaxonomyCategoryCopy,
    ProductTaxonomyCategoryCopySnapshot, ProductTaxonomyCategorySnapshot,
    ProductTaxonomyCategoryTranslationInput, ProductTaxonomyPort, category_image_unavailable,
};
use rustok_taxonomy::{
    EmbeddedTaxonomyOwnerPort, SetTaxonomyModuleCategoryImageInput, SyncModuleCategoryInput,
    TaxonomyCategoryMediaId, TaxonomyCategoryMediaReferenceValidator, TaxonomyCategoryPresentation,
    TaxonomyError, TaxonomyModuleCategoryImageTarget, TaxonomyOwnerCategoryReader,
    TaxonomyOwnerSnapshot, TaxonomyResult, TaxonomyScopeType,
    apply_prepared_module_category_image_in_tx, in_process_taxonomy_owner,
    lock_module_category_revision_in_tx, sync_module_category_copy_in_tx,
};
use rustok_taxonomy_ports::{ReadTaxonomyTermNamesRequest, TaxonomyTermNamesReadPort};
use sea_orm::{DatabaseConnection, DatabaseTransaction, TransactionTrait};
use uuid::Uuid;

struct ProductCategoryImageMediaValidator {
    provider: MediaPublicImageProvider,
    context: PortContext,
}

/// Bind the deployment-selected Media provider to an already admitted Product
/// admin scope. The caller must establish effective Media availability before
/// constructing this adapter. Only Media can confirm a deliverable image.
pub fn product_category_image_media_validator(
    provider: MediaPublicImageProvider,
    context: PortContext,
) -> impl TaxonomyCategoryMediaReferenceValidator {
    ProductCategoryImageMediaValidator { provider, context }
}

#[async_trait]
impl TaxonomyCategoryMediaReferenceValidator for ProductCategoryImageMediaValidator {
    async fn validate_public_image_reference(
        &self,
        tenant_id: Uuid,
        media_id: TaxonomyCategoryMediaId,
    ) -> TaxonomyResult<()> {
        if tenant_id.is_nil() || Uuid::parse_str(&self.context.tenant_id).ok() != Some(tenant_id) {
            return Err(TaxonomyError::forbidden(
                "Category media tenant scope is invalid",
            ));
        }
        // No trusted URL is supplied: this always checks the exact asset and
        // tenant with the selected Media owner, never a client or storage path.
        resolve_product_image_url(
            Some(&self.provider),
            self.context.clone(),
            media_id.into_uuid(),
            "",
        )
        .await
        .map(|_| ())
        .ok_or_else(|| TaxonomyError::validation("Media did not confirm a public category image"))
    }
}

/// Adapter providing ProductTaxonomyPort backed by the native Taxonomy database.
struct TaxonomyProductTaxonomyPortAdapter {
    db: DatabaseConnection,
    owner: Arc<dyn EmbeddedTaxonomyOwnerPort>,
    #[cfg(feature = "mod-media")]
    retained: Option<RetainedCategoryImageWriter>,
}

#[cfg(feature = "mod-media")]
struct RetainedCategoryImageWriter {
    runtime: crate::TaxonomyCategoryMediaRuntime,
    events: rustok_core::events::TransactionalEventBus,
}

#[cfg(feature = "mod-media")]
impl TaxonomyProductTaxonomyPortAdapter {
    async fn write_retained_category_image(
        &self,
        writer: &RetainedCategoryImageWriter,
        scope: CategoryImageScope,
        category_id: Uuid,
        mutation: CategoryImageWrite,
    ) -> Result<CategoryImageSnapshot, PortError> {
        let tenant_id = scope.tenant_id;
        let user_id = scope
            .security
            .user_id
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                PortError::forbidden(
                    "product.category_image_access_denied",
                    "Category image access denied",
                )
            })?;
        let key = image_owner_key(
            TaxonomyConnection::Connection(&self.db),
            tenant_id,
            category_id,
        )
        .await?;
        // Clear deliberately does not depend on a public-image provider or a
        // synchronous Media call. A nonempty write must use the selected pair.
        let (context, validator) = match scope.media {
            Some((provider, context))
                if writer.runtime.matches_public(&provider)
                    && Uuid::parse_str(&context.tenant_id).ok() == Some(tenant_id)
                    && context.actor.kind == rustok_api::PortActorKind::User
                    && Uuid::parse_str(&context.actor.id).ok() == Some(user_id) =>
            {
                let validator = product_category_image_media_validator(provider, context.clone());
                (context, Some(validator))
            }
            None if mutation.image_media_id.is_none() => (
                PortContext::new(
                    tenant_id.to_string(),
                    rustok_api::PortActor::user(user_id.to_string()),
                    "en",
                    format!("clear_product_category_image:{}", Uuid::new_v4()),
                )
                .with_deadline(std::time::Duration::from_secs(2)),
                None,
            ),
            _ => return Err(category_image_unavailable()),
        };
        let retention = writer.runtime.retention();
        let prepared = self
            .owner
            .prepare_retained_module_category_media_assignments(
                tenant_id,
                &scope.security,
                image_owner_target(category_id, &key),
                &SetTaxonomyModuleCategoryImageInput {
                    expected_revision: mutation.expected_revision,
                    image_media_id: mutation.image_media_id.map(Into::into),
                },
                context,
                validator
                    .as_ref()
                    .map(|value| value as &dyn TaxonomyCategoryMediaReferenceValidator),
                retention.as_ref(),
            )
            .await
            .map_err(category_image_error)?;
        let txn = self
            .db
            .begin()
            .await
            .map_err(category_image_database_error)?;
        let locked_key = image_owner_key(
            TaxonomyConnection::Transaction(&txn),
            tenant_id,
            category_id,
        )
        .await?;
        if locked_key != key {
            return Err(PortError::conflict(
                "product.conflict",
                "Category identity changed",
            ));
        }
        let saved = rustok_taxonomy::apply_prepared_category_media_assignments_in_tx(
            &txn,
            tenant_id,
            category_id,
            prepared,
            &writer.events,
        )
        .await
        .map_err(category_image_error)?;
        txn.commit().await.map_err(category_image_database_error)?;
        Ok(category_image_snapshot(saved))
    }
}

/// Sync accepts user intent; its authoritative domain refusals retain their class.
fn map_taxonomy_sync_error(error: TaxonomyError) -> CommerceError {
    use rustok_core::error::Error as CoreError;
    match error {
        TaxonomyError::Database(error) => CommerceError::Database(error),
        TaxonomyError::Internal(_) => CommerceError::Core(CoreError::Internal(
            "Taxonomy category synchronization failed".into(),
        )),
        TaxonomyError::Forbidden(_) => CommerceError::Core(CoreError::Forbidden(
            "Taxonomy category access is denied".into(),
        )),
        TaxonomyError::TermNotFound(_) => CommerceError::Core(CoreError::NotFound(
            "Referenced Taxonomy category was not found".into(),
        )),
        TaxonomyError::DuplicateCanonicalKey(_)
        | TaxonomyError::DuplicateSlug(_)
        | TaxonomyError::DuplicateAlias(_)
        | TaxonomyError::Conflict(_)
        | TaxonomyError::TranslationRevisionExhausted { .. } => {
            CommerceError::Conflict("Taxonomy category conflicts with current state".into())
        }
        TaxonomyError::Validation(_) => {
            CommerceError::Validation("Taxonomy category request is invalid".into())
        }
    }
}

/// A read projection does not accept a Taxonomy mutation: domain-shaped read failures
/// other than permission denial indicate broken owner/projection state, not invalid user input.
fn map_taxonomy_read_error(error: TaxonomyError) -> CommerceError {
    use rustok_core::error::Error as CoreError;
    match error {
        TaxonomyError::Database(error) => CommerceError::Database(error),
        TaxonomyError::Forbidden(_) => CommerceError::Core(CoreError::Forbidden(
            "Taxonomy category access is denied".into(),
        )),
        TaxonomyError::Internal(_)
        | TaxonomyError::TermNotFound(_)
        | TaxonomyError::DuplicateCanonicalKey(_)
        | TaxonomyError::DuplicateSlug(_)
        | TaxonomyError::DuplicateAlias(_)
        | TaxonomyError::Conflict(_)
        | TaxonomyError::TranslationRevisionExhausted { .. }
        | TaxonomyError::Validation(_) => {
            taxonomy_projection_error("Taxonomy category projection could not be read safely")
        }
    }
}

fn taxonomy_projection_error(message: &'static str) -> CommerceError {
    CommerceError::Core(rustok_core::error::Error::Internal(message.into()))
}

#[async_trait]
impl TaxonomyTermNamesReadPort for TaxonomyProductTaxonomyPortAdapter {
    async fn read_term_names(
        &self,
        context: PortContext,
        request: ReadTaxonomyTermNamesRequest,
    ) -> Result<BTreeMap<Uuid, String>, PortError> {
        self.owner.read_term_names(context, request).await
    }
}

#[async_trait]
impl ProductTaxonomyPort<DatabaseConnection, DatabaseTransaction, CommerceError, CategoryImageScope>
    for TaxonomyProductTaxonomyPortAdapter
{
    async fn load_product_category_parents_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Option<Uuid>>, CommerceError> {
        TaxonomyOwnerCategoryReader::load_product_category_parents_in_strict(
            txn,
            tenant_id,
            category_ids,
        )
        .await
        .map_err(map_taxonomy_read_error)
    }

    async fn read_category_image(
        &self,
        scope: CategoryImageScope,
        category_id: Uuid,
    ) -> Result<CategoryImageSnapshot, PortError> {
        let key = image_owner_key(
            TaxonomyConnection::Connection(&self.db),
            scope.tenant_id,
            category_id,
        )
        .await?;
        let target = image_owner_target(category_id, &key);
        self.owner
            .read_module_category_image(scope.tenant_id, &scope.security, target)
            .await
            .map(category_image_snapshot)
            .map_err(category_image_error)
    }

    async fn write_category_image(
        &self,
        scope: CategoryImageScope,
        category_id: Uuid,
        mutation: CategoryImageWrite,
    ) -> Result<CategoryImageSnapshot, PortError> {
        #[cfg(feature = "mod-media")]
        if let Some(writer) = &self.retained {
            return self
                .write_retained_category_image(writer, scope, category_id, mutation)
                .await;
        }
        let tenant_id = scope.tenant_id;
        let key = image_owner_key(
            TaxonomyConnection::Connection(&self.db),
            tenant_id,
            category_id,
        )
        .await?;
        let validator = scope
            .media
            .map(|(provider, context)| product_category_image_media_validator(provider, context));
        let prepared = self
            .owner
            .prepare_module_category_image(
                tenant_id,
                &scope.security,
                image_owner_target(category_id, &key),
                SetTaxonomyModuleCategoryImageInput {
                    expected_revision: mutation.expected_revision,
                    image_media_id: mutation.image_media_id.map(Into::into),
                },
                validator
                    .as_ref()
                    .map(|value| value as &dyn TaxonomyCategoryMediaReferenceValidator),
            )
            .await
            .map_err(category_image_error)?;

        // Media was verified without holding a database lock. The Product
        // membership and the Taxonomy CAS are now fenced on the same transaction.
        let txn = self
            .db
            .begin()
            .await
            .map_err(category_image_database_error)?;
        let locked_key = image_owner_key(
            TaxonomyConnection::Transaction(&txn),
            tenant_id,
            category_id,
        )
        .await?;
        if locked_key != key {
            return Err(PortError::conflict(
                "product.conflict",
                "Category identity changed",
            ));
        }
        let saved = apply_prepared_module_category_image_in_tx(&txn, prepared)
            .await
            .map_err(category_image_error)?;
        txn.commit().await.map_err(category_image_database_error)?;
        Ok(category_image_snapshot(saved))
    }

    async fn resolve_term_names_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        term_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Result<HashMap<Uuid, String>, CommerceError> {
        self.owner
            .read_term_names_on(
                TaxonomyOwnerSnapshot::Transaction(txn),
                tenant_id,
                term_ids,
                locale,
                fallback_locale,
            )
            .await
            .map_err(map_taxonomy_read_error)
    }

    async fn ensure_product_tags_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        locale: &str,
        tag_names: &[String],
    ) -> Result<Vec<Uuid>, CommerceError> {
        self.owner
            .ensure_module_tags_in_tx(txn, tenant_id, "product", locale, tag_names)
            .await
            .map_err(map_taxonomy_sync_error)
    }

    async fn sync_category_translation_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        input: ProductTaxonomyCategoryTranslationInput,
    ) -> Result<(), CommerceError> {
        let sync_input = SyncModuleCategoryInput {
            category_id: input.category_id,
            module_scope: input.module_scope,
            canonical_key: input.canonical_key,
            locale: input.locale,
            name: input.name,
            slug: input.slug,
            aliases: input.aliases,
            description: input.description,
            parent_id: input.parent_id,
            position: input.position,
            icon_key: None,
            color: None,
        };

        sync_module_category_copy_in_tx(txn, tenant_id, sync_input)
            .await
            .map_err(map_taxonomy_sync_error)?;
        Ok(())
    }

    async fn lock_category_move_owner_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> Result<i64, CommerceError> {
        let revision = lock_module_category_revision_in_tx(txn, tenant_id, category_id, "product")
            .await
            .map_err(map_taxonomy_sync_error)?;
        Ok(revision.revision)
    }

    async fn load_category_sibling_ids_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        parent_id: Option<Uuid>,
    ) -> Result<Vec<Uuid>, CommerceError> {
        TaxonomyOwnerCategoryReader::load_module_category_sibling_ids_in(
            txn, tenant_id, "product", parent_id,
        )
        .await
        .map_err(map_taxonomy_read_error)
    }

    async fn read_category_copy_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
        locale: &str,
    ) -> Result<ProductTaxonomyCategoryCopySnapshot, CommerceError> {
        let copy = rustok_taxonomy::load_module_category_locale_copy_in_tx(
            txn,
            tenant_id,
            category_id,
            "product",
            locale,
        )
        .await
        .map_err(map_taxonomy_read_error)?;
        let revisions =
            rustok_taxonomy::load_category_owner_revisions_in(txn, tenant_id, &[category_id])
                .await
                .map_err(map_taxonomy_read_error)?;
        let [revision] = revisions.as_slice() else {
            return Err(taxonomy_projection_error(
                "category copy owner revision is absent",
            ));
        };
        if revision.category_id != category_id {
            return Err(taxonomy_projection_error(
                "category copy owner revision identity is invalid",
            ));
        }
        Ok(ProductTaxonomyCategoryCopySnapshot {
            category_id,
            locale: locale.to_owned(),
            owner_revision: revision.revision,
            copy: copy.map(|copy| ProductTaxonomyCategoryCopy {
                name: copy.name,
                slug: copy.slug,
                description: copy.description,
            }),
        })
    }

    async fn update_category_copy_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        expected_owner_revision: i64,
        input: ProductTaxonomyCategoryTranslationInput,
    ) -> Result<ProductTaxonomyCategoryCopySnapshot, CommerceError> {
        if input.module_scope != "product"
            || input.canonical_key != format!("product-category-{}", input.category_id)
        {
            return Err(CommerceError::Validation(
                "invalid Product category copy identity".into(),
            ));
        }
        let revision =
            lock_module_category_revision_in_tx(txn, tenant_id, input.category_id, "product")
                .await
                .map_err(map_taxonomy_sync_error)?;
        if revision.revision != expected_owner_revision {
            return Err(CommerceError::Conflict(
                "category copy changed; reload before editing".into(),
            ));
        }
        let category_id = input.category_id;
        let locale = input.locale.clone();
        self.sync_category_translation_in_tx(txn, tenant_id, input)
            .await?;
        self.read_category_copy_in_tx(txn, tenant_id, category_id, &locale)
            .await
    }

    #[cfg(feature = "mod-flex")]
    async fn lock_category_delete_owner_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
        expected_owner_revision: i64,
    ) -> Result<(), CommerceError> {
        let revision = lock_module_category_revision_in_tx(txn, tenant_id, category_id, "product")
            .await
            .map_err(map_taxonomy_sync_error)?;
        if revision.revision != expected_owner_revision {
            return Err(CommerceError::Conflict(
                "category owner changed; reload before deleting".into(),
            ));
        }
        Ok(())
    }

    #[cfg(feature = "mod-flex")]
    async fn delete_category_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
        expected_owner_revision: i64,
        parent_id: Option<Uuid>,
    ) -> Result<Vec<Uuid>, CommerceError> {
        let siblings = TaxonomyOwnerCategoryReader::load_module_category_sibling_ids_in(
            txn, tenant_id, "product", parent_id,
        )
        .await
        .map_err(map_taxonomy_read_error)?;
        if !siblings.contains(&category_id) {
            return Err(taxonomy_projection_error(
                "category delete sibling set is incomplete",
            ));
        }
        rustok_taxonomy::delete_module_leaf_category_in_tx(
            txn,
            tenant_id,
            category_id,
            "product",
            expected_owner_revision,
            &ProductCategoryFlexCleanup,
        )
        .await
        .map_err(map_taxonomy_sync_error)?;
        Ok(siblings
            .into_iter()
            .filter(|id| *id != category_id)
            .collect())
    }

    async fn category_delete_facts_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> Result<rustok_product::ports::taxonomy::ProductTaxonomyCategoryDeleteFacts, CommerceError>
    {
        let rows = TaxonomyOwnerCategoryReader::load_scoped_categories_in_strict(
            txn,
            tenant_id,
            TaxonomyScopeType::Module,
            Some("product"),
            Some(&[category_id]),
            rustok_api::PLATFORM_FALLBACK_LOCALE,
            Some(rustok_api::PLATFORM_FALLBACK_LOCALE),
        )
        .await
        .map_err(map_taxonomy_read_error)?;
        let [category] = rows.as_slice() else {
            return Err(taxonomy_projection_error(
                "category deletion owner is absent",
            ));
        };
        if category.id != category_id
            || category.canonical_key != format!("product-category-{category_id}")
        {
            return Err(taxonomy_projection_error(
                "category deletion owner identity is invalid",
            ));
        }
        let has_children = TaxonomyOwnerCategoryReader::module_category_has_children_in(
            txn,
            tenant_id,
            category_id,
            "product",
        )
        .await
        .map_err(map_taxonomy_read_error)?;
        Ok(
            rustok_product::ports::taxonomy::ProductTaxonomyCategoryDeleteFacts {
                has_children,
                has_image: category.image_media_id.is_some(),
                has_cover: category.cover_media_id.is_some(),
            },
        )
    }

    async fn move_category_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
        parent_id: Option<Uuid>,
        position: i32,
    ) -> Result<Vec<Uuid>, CommerceError> {
        rustok_taxonomy::move_module_category_in_tx(
            txn,
            tenant_id,
            category_id,
            "product",
            parent_id,
            position,
        )
        .await
        .map(|placements| {
            placements
                .into_iter()
                .map(|placement| placement.term_id)
                .collect()
        })
        .map_err(map_taxonomy_sync_error)
    }

    async fn load_scoped_categories(
        &self,
        conn: TaxonomyConnection<'_>,
        tenant_id: Uuid,
        category_ids: Option<&[Uuid]>,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> Result<Vec<ProductTaxonomyCategorySnapshot>, CommerceError> {
        let snapshot = match conn {
            TaxonomyConnection::Connection(connection) => {
                TaxonomyOwnerSnapshot::Connection(connection)
            }
            TaxonomyConnection::Transaction(txn) => TaxonomyOwnerSnapshot::Transaction(txn),
        };
        let categories = self
            .owner
            .load_module_categories(
                snapshot,
                tenant_id,
                "product",
                category_ids,
                locale,
                fallback_locale,
                true,
            )
            .await
            .map_err(map_taxonomy_read_error)?;

        Ok(categories
            .into_iter()
            .map(|c| ProductTaxonomyCategorySnapshot {
                id: c.id,
                parent_id: c.parent_id,
                canonical_key: c.canonical_key,
                scope_type: c.scope_type.to_string(),
                scope_value: c.scope_value,
                slug: c.slug,
                name: c.name,
                description: c.description,
                position: c.position,
                available_locales: c.available_locales,
                image_media_id: c.image_media_id.map(Into::into),
            })
            .collect())
    }
}

async fn image_owner_key(
    conn: TaxonomyConnection<'_>,
    tenant_id: Uuid,
    category_id: Uuid,
) -> Result<String, PortError> {
    product_category_image_owner_key(conn, tenant_id, category_id)
        .await
        .map_err(category_image_database_error)?
        .ok_or_else(|| {
            PortError::not_found(
                "product.category_not_found",
                "Catalog category was not found",
            )
        })
}

fn image_owner_target(category_id: Uuid, key: &str) -> TaxonomyModuleCategoryImageTarget<'_> {
    TaxonomyModuleCategoryImageTarget {
        term_id: category_id,
        module_slug: "product",
        canonical_key: key,
    }
}

fn category_image_snapshot(value: TaxonomyCategoryPresentation) -> CategoryImageSnapshot {
    CategoryImageSnapshot {
        category_id: value.term_id,
        image_media_id: value.image_media_id.map(Into::into),
        revision: value.revision,
    }
}

fn category_image_database_error(_: impl std::fmt::Debug) -> PortError {
    category_image_unavailable()
}

fn category_image_error(error: TaxonomyError) -> PortError {
    match error {
        TaxonomyError::TermNotFound(_) => PortError::not_found(
            "product.category_not_found",
            "Catalog category was not found",
        ),
        TaxonomyError::Forbidden(_) => PortError::forbidden(
            "product.category_image_access_denied",
            "Category image access denied",
        ),
        TaxonomyError::Conflict(_) => PortError::conflict(
            "product.conflict",
            "Category image changed; reload before retrying",
        ),
        TaxonomyError::Validation(_) => PortError::validation(
            "product.category_image_invalid",
            "Category image or presentation revision is invalid",
        ),
        _ => category_image_unavailable(),
    }
}

#[cfg(feature = "mod-flex")]
struct ProductCategoryFlexCleanup;

#[cfg(feature = "mod-flex")]
#[async_trait]
impl rustok_taxonomy::TaxonomyCategoryDeleteCleanupPort for ProductCategoryFlexCleanup {
    async fn cleanup_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> TaxonomyResult<()> {
        // Clean installed capability data even if the tenant disabled Flex
        // after authoring it. Missing storage must fail closed, not skip cleanup.
        flex::delete_generic_attached_values(
            txn,
            flex::AttachedEntityRef {
                tenant_id,
                entity_type: flex::TAXONOMY_CATEGORY_ENTITY_TYPE,
                entity_id: category_id,
            },
        )
        .await
        .map_err(|error| TaxonomyError::Database(sea_orm::DbErr::Custom(error.to_string())))?;
        flex::record_flex_attached_translation_deleted_in_tx(
            txn,
            tenant_id,
            flex::TAXONOMY_CATEGORY_ENTITY_TYPE,
            category_id,
        )
        .await
        .map_err(|error| TaxonomyError::Database(sea_orm::DbErr::Custom(error.to_string())))?;
        Ok(())
    }
}

/// Constructs an in-process `ProductTaxonomyPort` adapter backed by the native Taxonomy module.
pub fn in_process_product_taxonomy_port(db: DatabaseConnection) -> Arc<NativeProductTaxonomyPort> {
    Arc::new(TaxonomyProductTaxonomyPortAdapter {
        owner: in_process_taxonomy_owner(db.clone(), None),
        db,
        #[cfg(feature = "mod-media")]
        retained: None,
    })
}

/// Staged composition only. The host must establish complete cutover,
/// including the same selected listener and permanent SQL constraints,
/// before routing any live command here. The default factory remains legacy.
#[cfg(feature = "mod-media")]
pub fn in_process_retained_product_taxonomy_port(
    db: DatabaseConnection,
    runtime: crate::TaxonomyCategoryMediaRuntime,
    events: rustok_core::events::TransactionalEventBus,
) -> Result<Arc<NativeProductTaxonomyPort>, PortError> {
    use rustok_core::events::ReliabilityLevel;
    if !matches!(
        events.reliability_level(),
        Some(ReliabilityLevel::Outbox | ReliabilityLevel::Streaming)
    ) {
        return Err(category_image_unavailable());
    }
    Ok(Arc::new(TaxonomyProductTaxonomyPortAdapter {
        owner: in_process_taxonomy_owner(db.clone(), Some(events.clone())),
        db,
        retained: Some(RetainedCategoryImageWriter { runtime, events }),
    }))
}
