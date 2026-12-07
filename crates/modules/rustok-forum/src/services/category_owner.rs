use std::sync::Arc;
use tracing::instrument;

use sea_orm::{DatabaseConnection, DatabaseTransaction};
use uuid::Uuid;

use rustok_api::{Action, Resource};
use rustok_core::SecurityContext;

use crate::dto::{
    CategoryListItem, CategoryResponse, CategorySubtreeLifecycleResponse,
    CategoryTopicPolicyResponse, CategoryTreeQuery, CategoryTreeResponse, CreateCategoryInput,
    MAX_FORUM_READ_LIMIT, MoveCategoryInput, MoveCategoryResponse, ReorderCategorySiblingsInput,
    ReorderCategorySiblingsResponse, UpdateCategoryInput, UpdateCategoryTopicPolicyInput,
    bounded_forum_read_limit,
};
use crate::error::{ForumError, ForumResult};
use crate::ports::taxonomy::{ForumTaxonomyPort, NoopForumTaxonomyPort};

use super::category_visibility::ForumCategoryVisibilityPolicyService;
use super::rbac::enforce_scope;
use super::{category, category_command, category_lifecycle, category_policy};

#[path = "category_taxonomy_tree_read.rs"]
mod taxonomy_tree_read;
use taxonomy_tree_read::CategoryTaxonomyTreeReadService;

/// Only the storefront selected-category path may use list admission. Ordinary
/// selected owner reads must retain their read boundary at every layer.
#[derive(Clone, Copy)]
pub(super) enum CategorySelectedReadAccess {
    OwnerRead,
    StorefrontList,
}

impl CategorySelectedReadAccess {
    pub(super) fn action(self) -> Action {
        match self {
            Self::OwnerRead => Action::Read,
            Self::StorefrontList => Action::List,
        }
    }
}

/// Public owner facade for forum categories.
///
/// Only explicit domain operations are exposed. The raw persistence service is
/// kept crate-private so callers cannot bypass placement, lifecycle or policy
/// commands through `Deref`.
pub struct CategoryService {
    db: DatabaseConnection,
    inner: category::CategoryProjectionOwnerService,
    read: category::taxonomy_read::CategoryTaxonomyReadService,
    commands: category_command::CategoryCommandProjectionOwnerService,
    lifecycle: category_lifecycle::CategoryLifecycleProjectionOwnerService,
    policy: category_policy::CategoryTopicPolicyService,
    tree_read: CategoryTaxonomyTreeReadService,
    visibility: ForumCategoryVisibilityPolicyService,
    taxonomy_port: Arc<dyn ForumTaxonomyPort>,
}

impl CategoryService {
    pub fn new(db: DatabaseConnection) -> Self {
        let taxonomy_port: Arc<dyn ForumTaxonomyPort> = Arc::new(NoopForumTaxonomyPort);
        Self {
            db: db.clone(),
            inner: category::CategoryProjectionOwnerService::new(db.clone())
                .with_port(taxonomy_port.clone()),
            read: category::taxonomy_read::CategoryTaxonomyReadService::new(db.clone())
                .with_port(taxonomy_port.clone()),
            commands: category_command::CategoryCommandProjectionOwnerService::new(db.clone())
                .with_port(taxonomy_port.clone()),
            lifecycle: category_lifecycle::CategoryLifecycleProjectionOwnerService::new(db.clone())
                .with_port(taxonomy_port.clone()),
            policy: category_policy::CategoryTopicPolicyService::new(db.clone()),
            tree_read: CategoryTaxonomyTreeReadService::new(db.clone())
                .with_port(taxonomy_port.clone()),
            visibility: ForumCategoryVisibilityPolicyService::new(db),
            taxonomy_port,
        }
    }

    pub fn with_event_bus(mut self, event_bus: rustok_core::events::TransactionalEventBus) -> Self {
        self.inner = self.inner.with_event_bus(event_bus.clone());
        self.commands = self.commands.with_event_bus(event_bus.clone());
        self.lifecycle = self.lifecycle.with_event_bus(event_bus.clone());
        self.visibility = self.visibility.with_event_bus(event_bus);
        self
    }

    pub fn with_taxonomy_port(mut self, port: Arc<dyn ForumTaxonomyPort>) -> Self {
        self.inner = self.inner.with_port(port.clone());
        self.read = self.read.with_port(port.clone());
        self.commands = self.commands.with_port(port.clone());
        self.lifecycle = self.lifecycle.with_port(port.clone());
        self.tree_read = self.tree_read.with_port(port.clone());
        self.visibility = self.visibility.with_taxonomy_port(port.clone());
        self.taxonomy_port = port;
        self
    }

    #[instrument(skip_all)]
    pub async fn create(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        input: CreateCategoryInput,
    ) -> ForumResult<CategoryResponse> {
        self.create_with_topic_policy(tenant_id, security, input, None)
            .await
    }

    #[instrument(skip_all)]
    pub async fn create_with_topic_policy(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        input: CreateCategoryInput,
        allows_topics: Option<bool>,
    ) -> ForumResult<CategoryResponse> {
        enforce_scope(&security, Resource::ForumCategories, Action::Read)?;
        let locale = input.locale.clone();
        let category_id = match allows_topics {
            Some(allows_topics) => {
                self.inner
                    .create_with_topic_policy(
                        tenant_id,
                        security.clone(),
                        input,
                        Some(allows_topics),
                    )
                    .await?
            }
            None => {
                self.inner
                    .create(tenant_id, security.clone(), input)
                    .await?
            }
        };
        self.get(tenant_id, security, category_id, &locale).await
    }

    pub async fn get(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        category_id: Uuid,
        locale: &str,
    ) -> ForumResult<CategoryResponse> {
        self.get_with_locale_fallback(tenant_id, security, category_id, locale, None)
            .await
    }

    pub async fn get_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        category_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<CategoryResponse> {
        self.get_selected_with_access(
            tenant_id,
            security,
            category_id,
            locale,
            fallback_locale,
            CategorySelectedReadAccess::OwnerRead,
        )
        .await
    }

    pub(super) async fn get_selected_with_access(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        category_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        access: CategorySelectedReadAccess,
    ) -> ForumResult<CategoryResponse> {
        enforce_scope(&security, Resource::ForumCategories, access.action())?;
        if !self
            .visibility
            .is_category_visible_to_viewer(tenant_id, category_id, !security.is_public_read())
            .await?
        {
            return Err(ForumError::CategoryNotFound(category_id));
        }
        self.read
            .get_selected_with_access(
                tenant_id,
                security,
                category_id,
                locale,
                fallback_locale,
                access,
            )
            .await
    }

    /// Archive the complete category subtree from normal product delete flows.
    /// Physical purge remains a separate retention concern.
    #[instrument(skip_all)]
    pub async fn delete(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<()> {
        self.lifecycle
            .archive_subtree_for_delete(tenant_id, category_id, security)
            .await?;
        Ok(())
    }

    pub async fn tree(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        query: CategoryTreeQuery,
    ) -> ForumResult<CategoryTreeResponse> {
        enforce_scope(&security, Resource::ForumCategories, Action::List)?;
        let hidden_category_ids = self
            .visibility
            .hidden_category_ids_for_viewer(tenant_id, !security.is_public_read())
            .await?;
        self.tree_read
            .read_with_hidden_categories(tenant_id, query, &hidden_category_ids, security.user_id)
            .await
    }

    pub async fn archive_subtree(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<CategorySubtreeLifecycleResponse> {
        self.lifecycle
            .archive_subtree(tenant_id, category_id, security)
            .await
    }

    pub async fn restore_subtree(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<CategorySubtreeLifecycleResponse> {
        self.lifecycle
            .restore_subtree(tenant_id, category_id, security)
            .await
    }

    pub async fn topic_policy(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
    ) -> ForumResult<CategoryTopicPolicyResponse> {
        self.policy.get(tenant_id, category_id, security).await
    }

    #[instrument(skip_all)]
    pub async fn set_topic_policy(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
        input: UpdateCategoryTopicPolicyInput,
    ) -> ForumResult<CategoryTopicPolicyResponse> {
        self.policy
            .set(tenant_id, category_id, security, input)
            .await
    }

    pub async fn move_category(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
        input: MoveCategoryInput,
    ) -> ForumResult<MoveCategoryResponse> {
        self.commands
            .move_category(tenant_id, category_id, security, input)
            .await
    }

    pub async fn reorder_siblings(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        input: ReorderCategorySiblingsInput,
    ) -> ForumResult<ReorderCategorySiblingsResponse> {
        self.commands
            .reorder_siblings(tenant_id, security, input)
            .await
    }

    /// Update category metadata without bypassing the atomic placement commands.
    #[instrument(skip_all)]
    pub async fn update(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
        input: UpdateCategoryInput,
    ) -> ForumResult<CategoryResponse> {
        self.update_with_topic_policy(tenant_id, category_id, security, input, None)
            .await
    }

    #[instrument(skip_all)]
    pub async fn update_with_topic_policy(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        security: SecurityContext,
        input: UpdateCategoryInput,
        allows_topics: Option<bool>,
    ) -> ForumResult<CategoryResponse> {
        if input.position.is_some() {
            return Err(ForumError::Validation(
                "Category position must be changed through move/reorder commands".to_string(),
            ));
        }
        enforce_scope(&security, Resource::ForumCategories, Action::Read)?;
        let locale = input.locale.clone();
        match allows_topics {
            Some(allows_topics) => {
                self.inner
                    .update_with_topic_policy(
                        tenant_id,
                        category_id,
                        security.clone(),
                        input,
                        Some(allows_topics),
                    )
                    .await?;
            }
            None => {
                self.inner
                    .update(tenant_id, category_id, security.clone(), input)
                    .await?;
            }
        }
        self.get(tenant_id, security, category_id, &locale).await
    }

    pub async fn list(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        locale: &str,
    ) -> ForumResult<Vec<CategoryListItem>> {
        let (items, _) = self
            .list_paginated_with_locale_fallback(
                tenant_id,
                security,
                locale,
                1,
                MAX_FORUM_READ_LIMIT,
                None,
            )
            .await?;
        Ok(items)
    }

    pub async fn list_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> ForumResult<Vec<CategoryListItem>> {
        let (items, _) = self
            .list_paginated_with_locale_fallback(
                tenant_id,
                security,
                locale,
                1,
                MAX_FORUM_READ_LIMIT,
                fallback_locale,
            )
            .await?;
        Ok(items)
    }

    pub async fn list_paginated_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        locale: &str,
        page: u64,
        per_page: u64,
        fallback_locale: Option<&str>,
    ) -> ForumResult<(Vec<CategoryListItem>, u64)> {
        enforce_scope(&security, Resource::ForumCategories, Action::List)?;
        let hidden_category_ids = self
            .visibility
            .hidden_category_ids_for_viewer(tenant_id, !security.is_public_read())
            .await?;
        self.read
            .list_paginated_with_locale_fallback_and_hidden_categories(
                category::taxonomy_read::CategoryTaxonomyListFilter {
                    tenant_id,
                    security,
                    locale,
                    page,
                    per_page: bounded_forum_read_limit(Some(per_page)),
                    fallback_locale,
                    hidden_category_ids: &hidden_category_ids,
                },
            )
            .await
    }

    /// Keyset form of [`Self::list_paginated_with_locale_fallback`] for batch readers.
    pub async fn list_keyset_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        locale: &str,
        after: Option<Uuid>,
        limit: u64,
        fallback_locale: Option<&str>,
    ) -> ForumResult<(Vec<CategoryListItem>, Option<Uuid>)> {
        enforce_scope(&security, Resource::ForumCategories, Action::List)?;
        let hidden_category_ids = self
            .visibility
            .hidden_category_ids_for_viewer(tenant_id, !security.is_public_read())
            .await?;
        self.read
            .list_keyset_with_locale_fallback_and_hidden_categories(
                category::taxonomy_read::CategoryTaxonomyKeysetFilter {
                    tenant_id,
                    security,
                    locale,
                    after,
                    limit: bounded_forum_read_limit(Some(limit)),
                    fallback_locale,
                    hidden_category_ids: &hidden_category_ids,
                },
            )
            .await
    }

    pub(crate) async fn adjust_counters_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
        topic_delta: i32,
        reply_delta: i32,
    ) -> ForumResult<()> {
        category::CategoryService::adjust_counters_in_tx(
            txn,
            tenant_id,
            category_id,
            topic_delta,
            reply_delta,
        )
        .await
    }

    pub const MAX_FORUM_CATEGORY_LOCALE_ENUMERATION_IDS: usize = 512;

    pub async fn available_locales_for_categories(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        category_ids: &[Uuid],
    ) -> ForumResult<Vec<(Uuid, Vec<String>)>> {
        if security.is_public_read() {
            return Err(ForumError::forbidden(
                "Forum category locale enumeration requires an authenticated operator context",
            ));
        }
        enforce_scope(&security, Resource::ForumCategories, Action::Manage)?;
        if tenant_id.is_nil() {
            return Err(ForumError::Validation(
                "Forum category locale enumeration requires a non-nil tenant id".to_string(),
            ));
        }
        if category_ids.len() > Self::MAX_FORUM_CATEGORY_LOCALE_ENUMERATION_IDS {
            return Err(ForumError::Validation(format!(
                "Forum category locale enumeration is limited to {} category IDs",
                Self::MAX_FORUM_CATEGORY_LOCALE_ENUMERATION_IDS
            )));
        }
        if category_ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut seen = std::collections::BTreeSet::new();
        for category_id in category_ids {
            if category_id.is_nil() {
                return Err(ForumError::Validation(
                    "Forum category locale enumeration requires non-nil category IDs".to_string(),
                ));
            }
            if !seen.insert(*category_id) {
                return Err(ForumError::Validation(format!(
                    "Forum category locale enumeration repeats category {category_id}"
                )));
            }
        }

        use crate::entities::forum_category;
        use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};

        let existing = forum_category::Entity::find()
            .filter(forum_category::Column::TenantId.eq(tenant_id))
            .filter(forum_category::Column::Id.is_in(category_ids.to_vec()))
            .all(&self.db)
            .await?;
        let existing_ids = existing
            .into_iter()
            .map(|category| category.id)
            .collect::<std::collections::BTreeSet<_>>();
        for category_id in category_ids {
            if !existing_ids.contains(category_id) {
                return Err(ForumError::CategoryNotFound(*category_id));
            }
        }

        let projections = self
            .taxonomy_port
            .load_scoped_categories(
                (&self.db).into(),
                tenant_id,
                Some(category_ids),
                rustok_api::PLATFORM_FALLBACK_LOCALE,
                None,
            )
            .await?;
        let locales_by_id = projections
            .into_iter()
            .map(|projection| (projection.id, projection.available_locales))
            .collect::<std::collections::HashMap<_, _>>();

        let mut result = Vec::with_capacity(category_ids.len());
        for category_id in category_ids {
            let locales = locales_by_id.get(category_id).cloned().ok_or_else(|| {
                ForumError::Validation(format!(
                    "Forum category {category_id} Taxonomy Category projection is missing"
                ))
            })?;
            if locales.is_empty() {
                return Err(ForumError::Validation(format!(
                    "Forum category {category_id} has no Taxonomy-owned locale translation"
                )));
            }
            result.push((*category_id, locales));
        }

        Ok(result)
    }
}
