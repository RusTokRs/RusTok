use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, DatabaseTransaction,
    EntityTrait, PaginatorTrait, QueryFilter, QuerySelect, TransactionTrait, sea_query::Expr,
};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{Action, PLATFORM_FALLBACK_LOCALE, Resource, TenantLocale};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;

use std::sync::Arc;

use super::super::{owner::load_category_response_in_tx, taxonomy_sync as category_taxonomy_sync};
use crate::domain::BLOG_CATEGORY_SETTINGS_MAX_BYTES;
use crate::dto::{
    CategoryResponse, CreateCategoryInput, MAX_BLOG_CATEGORY_TREE_NODES, UpdateCategoryInput,
};
use crate::entities::blog_category;
use crate::error::{BlogError, BlogResult};
use crate::ports::taxonomy::{BlogTaxonomyPort, NoopBlogTaxonomyPort};
use crate::services::rbac::enforce_scope;

pub(in crate::services) const CATEGORY_NAME_MAX_CHARS: u32 = 120;
pub(in crate::services) const CATEGORY_SLUG_MAX_CHARS: u32 = 120;
pub(in crate::services) const CATEGORY_DESCRIPTION_MAX_CHARS: u32 = 1_000;

/// Blog-owned Category command core.
///
/// Blog persists membership/settings and authorizes commands. Canonical localized
/// copy, routes and hierarchy are written through Taxonomy in the same transaction.
/// The retired `blog_category_translation` table is not a command source or sink.
pub(in crate::services) struct CategoryCommandCore {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    taxonomy_port: Arc<dyn BlogTaxonomyPort>,
}

impl CategoryCommandCore {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self {
            db,
            event_bus,
            taxonomy_port: Arc::new(NoopBlogTaxonomyPort),
        }
    }

    pub fn with_taxonomy_port(mut self, port: Arc<dyn BlogTaxonomyPort>) -> Self {
        self.taxonomy_port = port;
        self
    }

    #[instrument(skip(self, security, input))]
    pub async fn create(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        input: CreateCategoryInput,
    ) -> BlogResult<Uuid> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        if let Some(parent_id) = input.parent_id
            && parent_id.is_nil()
        {
            return Err(BlogError::validation("Parent category ID must not be nil"));
        }
        enforce_scope(&security, Resource::BlogCategories, Action::Create)?;
        validate_category_name(&input.name)?;
        validate_optional_description(input.description.as_deref())?;
        let requested_position = input.position.unwrap_or(0);
        if requested_position < 0 {
            return Err(BlogError::validation(
                "Category position cannot be negative",
            ));
        }

        let locale = normalize_locale(&input.locale)?;
        let name = input.name;
        let slug = normalize_category_slug(input.slug.as_deref(), &name)?;
        let settings = normalize_category_settings(input.settings)?;
        let description = input.description;
        let parent_id = input.parent_id;
        // Validate the requested position against the current sibling count before
        // the write transaction opens: a rejected position must not open a
        // transaction, write a row and sync the canonical copy only to roll all of
        // it back. The authoritative check inside the transaction still runs.
        if let Some(sibling_count) = self.count_siblings(tenant_id, parent_id).await? {
            let requested = u64::try_from(requested_position).unwrap_or(u64::MAX);
            if requested > sibling_count {
                return Err(BlogError::validation(format!(
                    "Category position {requested_position} exceeds sibling count {sibling_count}",
                )));
            }
        }
        let now = Utc::now();
        let id = Uuid::new_v4();
        let txn = self.db.begin().await.map_err(BlogError::from)?;

        self.taxonomy_port
            .lock_category_hierarchy_writer_in_tx(&txn, tenant_id)
            .await?;
        ensure_category_tree_capacity_in_tx(&txn, tenant_id).await?;
        if let Some(parent_id) = parent_id {
            Self::ensure_exists_in_tx(&*self.taxonomy_port, &txn, tenant_id, parent_id).await?;
        }
        ensure_hierarchy_coverage_in_tx(&*self.taxonomy_port, &txn, tenant_id).await?;

        blog_category::ActiveModel {
            id: Set(id),
            tenant_id: Set(tenant_id),
            settings: Set(settings),
            revision: Set(1),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&txn)
        .await?;

        category_taxonomy_sync::sync_category_copy_in_tx(
            &*self.taxonomy_port,
            &txn,
            tenant_id,
            id,
            parent_id,
            requested_position,
            locale,
            name,
            slug,
            description,
        )
        .await?;

        canonicalize_siblings_for_insert_in_tx(
            &*self.taxonomy_port,
            &txn,
            tenant_id,
            id,
            parent_id,
            requested_position,
        )
        .await?;

        self.publish_blog_reindex_in_tx(&txn, tenant_id, security.user_id)
            .await?;
        txn.commit().await.map_err(BlogError::from)?;
        Ok(id)
    }

    /// Counts the canonical siblings of a parent in the Blog module scope.
    ///
    /// Returns `None` when the canonical Taxonomy projection does not cover every
    /// Blog category of the tenant: the pre-transaction position check is then
    /// skipped, and the authoritative check inside the write transaction decides.
    async fn count_siblings(
        &self,
        tenant_id: Uuid,
        parent_id: Option<Uuid>,
    ) -> BlogResult<Option<u64>> {
        // Only identities are needed for the coverage check; do not load full
        // category rows (settings payloads included) on every create.
        let category_ids = blog_category::Entity::find()
            .select_only()
            .column(blog_category::Column::Id)
            .filter(blog_category::Column::TenantId.eq(tenant_id))
            .into_tuple::<Uuid>()
            .all(&self.db)
            .await?;
        if category_ids.is_empty() {
            return Ok(Some(0));
        }

        let canonical = self
            .taxonomy_port
            .load_scoped_categories(
                (&self.db).into(),
                tenant_id,
                Some(&category_ids),
                PLATFORM_FALLBACK_LOCALE,
                None,
            )
            .await?;
        if canonical.len() != category_ids.len() {
            return Ok(None);
        }

        Ok(Some(
            canonical
                .into_iter()
                .filter(|category| category.parent_id == parent_id)
                .count() as u64,
        ))
    }

    #[instrument(skip(self, security, input))]
    pub async fn update(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
        input: UpdateCategoryInput,
    ) -> BlogResult<CategoryResponse> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        if category_id.is_nil() {
            return Err(BlogError::validation("Category ID must not be nil"));
        }
        enforce_scope(&security, Resource::BlogCategories, Action::Update)?;
        let locale = normalize_locale(&input.locale)?;
        let requested_name = input.name.clone();
        let requested_slug = input.slug.clone();
        let requested_description = input.description.clone();
        let txn = self.db.begin().await.map_err(BlogError::from)?;
        // Serialize before reading hierarchy so a concurrent structural move cannot be
        // overwritten by a stale parent/position snapshot from this update transaction.
        self.taxonomy_port
            .lock_category_hierarchy_writer_in_tx(&txn, tenant_id)
            .await?;
        let category = blog_category::Entity::find_by_id(category_id)
            .filter(blog_category::Column::TenantId.eq(tenant_id))
            .one(&txn)
            .await?
            .ok_or_else(|| BlogError::category_not_found(category_id))?;

        // Fail closed on missing/foreign canonical ownership; update must never recreate a Taxonomy Category.
        let category_ids = [category_id];
        let canonical = self
            .taxonomy_port
            .load_scoped_categories((&txn).into(), tenant_id, Some(&category_ids), &locale, None)
            .await?;
        if canonical.len() != 1 {
            return Err(BlogError::invariant(format!(
                "Blog category {category_id} is missing canonical Taxonomy ownership or hierarchy",
            )));
        }

        let existing_canonical = category_taxonomy_sync::load_category_locale_copy_in_tx(
            &*self.taxonomy_port,
            &txn,
            tenant_id,
            category_id,
            &locale,
        )
        .await?;
        let (canonical_name, canonical_slug, canonical_description, copy_unchanged) =
            match existing_canonical {
                Some(existing) => {
                    let name = requested_name
                        .clone()
                        .unwrap_or_else(|| existing.name.clone());
                    validate_category_name(&name)?;
                    let slug = match requested_slug.as_deref() {
                        Some(slug) => normalize_non_empty_slug(slug)?,
                        None if requested_name.is_some() => normalize_non_empty_slug(&name)?,
                        None => normalize_non_empty_slug(&existing.slug)?,
                    };
                    // `Patch` keeps "field not supplied" distinct from
                    // "clear the field", so a description can be removed.
                    let description = match requested_description {
                        rustok_api::Patch::Keep => existing.description.clone(),
                        rustok_api::Patch::Clear => None,
                        rustok_api::Patch::Set(value) => Some(value),
                    };
                    validate_optional_description(description.as_deref())?;
                    let unchanged = name == existing.name
                        && slug == existing.slug
                        && description == existing.description;
                    (name, slug, description, unchanged)
                }
                None => {
                    let name = requested_name
                        .clone()
                        .ok_or_else(|| BlogError::validation("Category name is required"))?;
                    validate_category_name(&name)?;
                    let slug = match requested_slug.as_deref() {
                        Some(slug) => normalize_non_empty_slug(slug)?,
                        None => normalize_non_empty_slug(&name)?,
                    };
                    let description = match requested_description {
                        rustok_api::Patch::Set(value) => Some(value),
                        rustok_api::Patch::Keep | rustok_api::Patch::Clear => None,
                    };
                    validate_optional_description(description.as_deref())?;
                    // A missing localized copy is created by this update, so the
                    // request always carries a change.
                    (name, slug, description, false)
                }
            };

        let next_resource_revision = next_category_revision(&category)?;
        validate_persisted_category_settings(&category.settings)?;
        let settings = match input.settings {
            Some(settings) => normalize_category_settings(settings)?,
            None => category.settings.clone(),
        };

        // A request that changes nothing is a successful no-op: it must not
        // advance the resource revision, rewrite the settings column or publish
        // a reindex event (a Category that advances its revision on every call
        // breaks every revision-based consumer). Returning the current state is
        // the idempotent answer a PUT owes its caller.
        if copy_unchanged && settings == category.settings {
            let response = load_category_response_in_tx(
                &*self.taxonomy_port,
                &txn,
                tenant_id,
                category_id,
                &locale,
            )
            .await?;
            txn.rollback().await.map_err(BlogError::from)?;
            return Ok(response);
        }

        update_category_revision_in_tx(&txn, &category, next_resource_revision, settings).await?;

        let placement = canonical.into_iter().next().ok_or_else(|| {
            BlogError::invariant(format!(
                "Blog category {category_id} has no canonical Taxonomy hierarchy placement"
            ))
        })?;
        let (parent_id, position) = (placement.parent_id, placement.position);

        category_taxonomy_sync::sync_category_copy_in_tx(
            &*self.taxonomy_port,
            &txn,
            tenant_id,
            category_id,
            parent_id,
            position,
            locale.clone(),
            canonical_name,
            canonical_slug,
            canonical_description,
        )
        .await?;

        self.publish_blog_reindex_in_tx(&txn, tenant_id, security.user_id)
            .await?;
        // The canonical projection is part of command success. Read it through
        // this transaction so a broken projection also rolls back copy, revision,
        // settings, and the durable reindex event before returning an error.
        let response = load_category_response_in_tx(
            &*self.taxonomy_port,
            &txn,
            tenant_id,
            category_id,
            &locale,
        )
        .await?;
        txn.commit().await.map_err(BlogError::from)?;
        Ok(response)
    }

    pub(crate) async fn ensure_exists_in_tx(
        port: &dyn BlogTaxonomyPort,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> BlogResult<()> {
        if tenant_id.is_nil() {
            return Err(BlogError::validation("Tenant ID must not be nil"));
        }
        if category_id.is_nil() {
            return Err(BlogError::validation("Category ID must not be nil"));
        }
        let exists = blog_category::Entity::find_by_id(category_id)
            .filter(blog_category::Column::TenantId.eq(tenant_id))
            .one(txn)
            .await?;
        if exists.is_none() {
            return Err(BlogError::category_not_found(category_id));
        }

        let ids = [category_id];
        let canonical = port
            .load_scoped_categories(
                txn.into(),
                tenant_id,
                Some(&ids),
                rustok_api::PLATFORM_FALLBACK_LOCALE,
                None,
            )
            .await?;

        let canonical = canonical.into_iter().next().ok_or_else(|| {
            BlogError::invariant(format!(
                "Blog category {category_id} is missing canonical Taxonomy ownership or hierarchy",
            ))
        })?;
        if canonical.available_locales.is_empty() {
            return Err(BlogError::invariant(format!(
                "Blog category {category_id} has no canonical localized copy",
            )));
        }

        Ok(())
    }

    async fn publish_blog_reindex_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
    ) -> BlogResult<()> {
        self.event_bus
            .publish_in_tx(
                txn,
                tenant_id,
                actor_id,
                DomainEvent::ReindexRequested {
                    target_type: "blog".to_string(),
                    target_id: None,
                },
            )
            .await
            .map_err(BlogError::from)
    }
}

async fn ensure_category_tree_capacity_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
) -> BlogResult<()> {
    let count = blog_category::Entity::find()
        .filter(blog_category::Column::TenantId.eq(tenant_id))
        .count(txn)
        .await?;
    if count >= MAX_BLOG_CATEGORY_TREE_NODES {
        return Err(BlogError::validation(format!(
            "Blog category tree cannot exceed {MAX_BLOG_CATEGORY_TREE_NODES} nodes"
        )));
    }
    Ok(())
}

async fn ensure_hierarchy_coverage_in_tx(
    port: &dyn BlogTaxonomyPort,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
) -> BlogResult<()> {
    let blog_category_ids = blog_category::Entity::find()
        .filter(blog_category::Column::TenantId.eq(tenant_id))
        .all(txn)
        .await?
        .into_iter()
        .map(|category| category.id)
        .collect::<Vec<_>>();

    if blog_category_ids.is_empty() {
        return Ok(());
    }

    let canonical = port
        .load_scoped_categories(
            txn.into(),
            tenant_id,
            Some(&blog_category_ids),
            PLATFORM_FALLBACK_LOCALE,
            Some(PLATFORM_FALLBACK_LOCALE),
        )
        .await?;

    if canonical.len() != blog_category_ids.len() {
        return Err(BlogError::invariant(
            "Blog category Taxonomy hierarchy coverage is incomplete before create",
        ));
    }
    if canonical
        .iter()
        .any(|category| category.available_locales.is_empty())
    {
        return Err(BlogError::invariant(
            "Blog category Taxonomy projection contains Category without localized copy before create",
        ));
    }

    Ok(())
}

async fn canonicalize_siblings_for_insert_in_tx(
    port: &dyn BlogTaxonomyPort,
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
    parent_id: Option<Uuid>,
    requested_position: i32,
) -> BlogResult<()> {
    let category_ids = blog_category::Entity::find()
        .filter(blog_category::Column::TenantId.eq(tenant_id))
        .all(txn)
        .await?
        .into_iter()
        .map(|category| category.id)
        .collect::<Vec<_>>();

    let canonical = port
        .load_scoped_categories(
            txn.into(),
            tenant_id,
            Some(&category_ids),
            PLATFORM_FALLBACK_LOCALE,
            None,
        )
        .await?;
    if canonical.len() != category_ids.len() {
        return Err(BlogError::invariant(
            "Blog category Taxonomy hierarchy coverage is incomplete after create",
        ));
    }

    let mut siblings = canonical
        .into_iter()
        .filter(|category| category.parent_id == parent_id && category.id != category_id)
        .map(|category| (category.position, category.id))
        .collect::<Vec<_>>();
    siblings.sort_by(|(left_position, left_id), (right_position, right_id)| {
        left_position
            .cmp(right_position)
            .then_with(|| left_id.cmp(right_id))
    });

    let insertion_index = usize::try_from(requested_position)
        .map_err(|_| BlogError::validation("Category position cannot be negative"))?;
    if insertion_index > siblings.len() {
        return Err(BlogError::validation(format!(
            "Category position {requested_position} exceeds sibling count {}",
            siblings.len()
        )));
    }
    let mut ordered_sibling_ids = siblings.into_iter().map(|(_, id)| id).collect::<Vec<_>>();
    ordered_sibling_ids.insert(insertion_index, category_id);

    port.reorder_category_siblings_in_tx(txn, tenant_id, parent_id, &ordered_sibling_ids)
        .await
}

fn normalize_category_settings(settings: serde_json::Value) -> BlogResult<serde_json::Value> {
    if !settings.is_object() {
        return Err(BlogError::validation(
            "Category settings must be a JSON object",
        ));
    }
    let encoded = serde_json::to_vec(&settings)
        .map_err(|_| BlogError::validation("Category settings could not be serialized"))?;
    if encoded.len() > BLOG_CATEGORY_SETTINGS_MAX_BYTES {
        return Err(BlogError::validation(format!(
            "Category settings cannot exceed {BLOG_CATEGORY_SETTINGS_MAX_BYTES} bytes",
        )));
    }
    Ok(settings)
}

pub(in crate::services::category) fn validate_persisted_category_settings(
    settings: &serde_json::Value,
) -> BlogResult<()> {
    if !settings.is_object() {
        return Err(BlogError::invariant(
            "Persisted Blog category settings are not a JSON object",
        ));
    }
    let encoded = serde_json::to_vec(settings).map_err(|_| {
        BlogError::invariant("Persisted Blog category settings could not be serialized")
    })?;
    if encoded.len() > BLOG_CATEGORY_SETTINGS_MAX_BYTES {
        return Err(BlogError::invariant(format!(
            "Persisted Blog category settings exceed {BLOG_CATEGORY_SETTINGS_MAX_BYTES} bytes",
        )));
    }
    Ok(())
}

async fn update_category_revision_in_tx(
    txn: &DatabaseTransaction,
    category: &blog_category::Model,
    next_resource_revision: i64,
    settings: serde_json::Value,
) -> BlogResult<()> {
    let resource_updated = blog_category::Entity::update_many()
        .col_expr(blog_category::Column::Settings, Expr::value(settings))
        .col_expr(
            blog_category::Column::Revision,
            Expr::value(next_resource_revision),
        )
        .col_expr(
            blog_category::Column::UpdatedAt,
            Expr::value(Utc::now().fixed_offset()),
        )
        .filter(blog_category::Column::Id.eq(category.id))
        .filter(blog_category::Column::TenantId.eq(category.tenant_id))
        .filter(blog_category::Column::Revision.eq(category.revision))
        .exec(txn)
        .await?;
    if resource_updated.rows_affected != 1 {
        return Err(BlogError::conflict(
            "blog category changed before the update could commit",
        ));
    }
    Ok(())
}

/// The caller holds the same tenant hierarchy lock as a normal Category edit.
pub(in crate::services) async fn record_category_copy_change_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    category_id: Uuid,
) -> BlogResult<()> {
    let category = blog_category::Entity::find_by_id(category_id)
        .filter(blog_category::Column::TenantId.eq(tenant_id))
        .one(txn)
        .await?
        .ok_or_else(|| BlogError::category_not_found(category_id))?;
    validate_persisted_category_settings(&category.settings)?;
    let next_revision = next_category_revision(&category)?;
    update_category_revision_in_tx(txn, &category, next_revision, category.settings.clone()).await
}

fn validate_category_name(name: &str) -> BlogResult<()> {
    if name.trim().is_empty() {
        return Err(BlogError::validation("Category name cannot be empty"));
    }
    if name.chars().count() > CATEGORY_NAME_MAX_CHARS as usize {
        return Err(BlogError::validation(
            "Category name cannot exceed 120 characters",
        ));
    }
    Ok(())
}

fn normalize_locale(locale: &str) -> BlogResult<String> {
    TenantLocale::new(locale)
        .map(TenantLocale::into_inner)
        .map_err(|_| BlogError::validation("Invalid locale"))
}

fn validate_optional_description(description: Option<&str>) -> BlogResult<()> {
    if let Some(description) = description
        && description.chars().count() > CATEGORY_DESCRIPTION_MAX_CHARS as usize
    {
        return Err(BlogError::validation(
            "Category description cannot exceed 1000 characters",
        ));
    }
    Ok(())
}

fn next_category_revision(category: &blog_category::Model) -> BlogResult<i64> {
    category
        .revision
        .checked_add(1)
        .filter(|revision| category.revision > 0 && *revision > 0)
        .ok_or_else(|| {
            BlogError::conflict(format!(
                "blog category {} has an invalid or exhausted resource revision",
                category.id
            ))
        })
}

fn normalize_category_slug(input: Option<&str>, fallback_name: &str) -> BlogResult<String> {
    let value = input
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback_name);
    normalize_non_empty_slug(value)
}

fn normalize_non_empty_slug(slug: &str) -> BlogResult<String> {
    let normalized = crate::normalization::normalize_term_route_key(slug).ok_or_else(|| {
        BlogError::validation("Slug must contain at least one routable letter or digit")
    })?;
    if normalized.chars().count() > CATEGORY_SLUG_MAX_CHARS as usize {
        return Err(BlogError::validation(
            "Slug cannot exceed 120 characters after normalization",
        ));
    }
    Ok(normalized)
}

#[cfg(test)]
mod category_settings_tests {
    use super::{
        BLOG_CATEGORY_SETTINGS_MAX_BYTES, normalize_category_settings,
        validate_persisted_category_settings,
    };

    #[test]
    fn category_settings_require_an_object() {
        assert!(normalize_category_settings(serde_json::json!([])).is_err());
        assert!(normalize_category_settings(serde_json::json!("settings")).is_err());
        assert!(normalize_category_settings(serde_json::json!(null)).is_err());
        assert!(normalize_category_settings(serde_json::json!({})).is_ok());
    }

    #[test]
    fn category_settings_are_bounded_by_encoded_size() {
        let oversized = serde_json::json!({
            "payload": "x".repeat(BLOG_CATEGORY_SETTINGS_MAX_BYTES),
        });
        assert!(normalize_category_settings(oversized).is_err());
    }

    #[test]
    fn persisted_category_settings_fail_closed_with_the_same_contract() {
        assert!(validate_persisted_category_settings(&serde_json::json!({})).is_ok());
        assert!(validate_persisted_category_settings(&serde_json::json!([])).is_err());
    }
}

#[cfg(test)]
mod slug_tests {
    use super::normalize_non_empty_slug;

    #[test]
    fn localized_category_names_can_produce_canonical_unicode_routes() {
        assert_eq!(
            normalize_non_empty_slug("Новости магазина").unwrap(),
            "novosti-magazina"
        );
    }

    #[test]
    fn blank_or_non_routable_slugs_are_rejected() {
        assert!(normalize_non_empty_slug("   ").is_err());
    }
}
