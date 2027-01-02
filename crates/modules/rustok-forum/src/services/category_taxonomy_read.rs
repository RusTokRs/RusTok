use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rustok_api::{Action, Resource, StorageScope};
use rustok_core::SecurityContext;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect, Select,
    sea_query::{Query, SelectStatement},
};
use uuid::Uuid;

use crate::dto::{CategoryListItem, CategoryResponse};
use crate::entities::{forum_category, forum_category_lifecycle};
use crate::error::{ForumError, ForumResult};
use crate::ports::taxonomy::{AsForumTaxonomyConnection, ForumTaxonomyPort, NoopForumTaxonomyPort};
use crate::services::category_owner::CategorySelectedReadAccess;
use crate::services::rbac::enforce_scope;
use crate::services::subscription::SubscriptionService;

pub(in crate::services) struct CategoryTaxonomyReadService {
    db: DatabaseConnection,
    port: Arc<dyn ForumTaxonomyPort>,
    publication: Option<rustok_api::SiteLocaleAdmission>,
}

pub(in crate::services) struct CategoryTaxonomyListFilter<'a> {
    pub storage: StorageScope,
    pub security: SecurityContext,
    pub locale: &'a str,
    pub page: u64,
    pub per_page: u64,
    pub fallback_locale: Option<&'a str>,
    pub hidden_category_ids: &'a [Uuid],
}

/// Keyset form of [`CategoryTaxonomyListFilter`]: rows with `id > after`, ordered by `id`.
pub(in crate::services) struct CategoryTaxonomyKeysetFilter<'a> {
    pub storage: StorageScope,
    pub security: SecurityContext,
    pub locale: &'a str,
    pub after: Option<Uuid>,
    pub limit: u64,
    pub fallback_locale: Option<&'a str>,
    pub hidden_category_ids: &'a [Uuid],
}

impl CategoryTaxonomyReadService {
    pub(in crate::services) fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            port: Arc::new(NoopForumTaxonomyPort),
            publication: None,
        }
    }

    pub(in crate::services) fn with_publication_locales(
        mut self,
        policy: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> Self {
        self.publication = policy.cloned();
        self
    }

    pub(in crate::services) fn with_port(mut self, port: Arc<dyn ForumTaxonomyPort>) -> Self {
        self.port = port;
        self
    }

    pub(in crate::services) async fn get_selected_with_access(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        category_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        access: CategorySelectedReadAccess,
    ) -> ForumResult<CategoryResponse> {
        enforce_scope(&security, Resource::ForumCategories, access.action())?;

        let category = storage
            .rows::<forum_category::Entity>()
            .filter(forum_category::Column::Id.eq(category_id))
            .one(&self.db)
            .await?
            .ok_or(ForumError::CategoryNotFound(category_id))?;

        project_selected_category(
            self.port.as_ref(),
            &self.db,
            storage,
            category,
            security.user_id,
            locale,
            fallback_locale,
            self.publication.as_ref(),
        )
        .await
    }

    pub(in crate::services) async fn list_paginated_with_locale_fallback_and_hidden_categories(
        &self,
        filter: CategoryTaxonomyListFilter<'_>,
    ) -> ForumResult<(Vec<CategoryListItem>, u64)> {
        enforce_scope(&filter.security, Resource::ForumCategories, Action::List)?;

        let paginator = visible_categories_query(filter.storage, filter.hidden_category_ids)
            .order_by_asc(forum_category::Column::Id)
            .paginate(&self.db, filter.per_page.max(1));
        let total = paginator.num_items().await?;
        let categories = paginator.fetch_page(filter.page.saturating_sub(1)).await?;
        let items = self
            .category_list_items(
                filter.storage,
                filter.security.user_id,
                filter.locale,
                filter.fallback_locale,
                categories,
            )
            .await?;
        Ok((items, total))
    }

    /// One keyset page ordered by `id`. Returns the cursor of the last row when more
    /// rows follow; the cursor is the category id.
    pub(in crate::services) async fn list_keyset_with_locale_fallback_and_hidden_categories(
        &self,
        filter: CategoryTaxonomyKeysetFilter<'_>,
    ) -> ForumResult<(Vec<CategoryListItem>, Option<Uuid>)> {
        enforce_scope(&filter.security, Resource::ForumCategories, Action::List)?;
        let limit = filter.limit.max(1);

        let mut query = visible_categories_query(filter.storage, filter.hidden_category_ids);
        if let Some(after) = filter.after {
            query = query.filter(forum_category::Column::Id.gt(after));
        }
        let mut categories = query
            .order_by_asc(forum_category::Column::Id)
            .limit(limit + 1)
            .all(&self.db)
            .await?;
        let has_next_page = categories.len() as u64 > limit;
        categories.truncate(limit as usize);
        let next_after = if has_next_page {
            categories.last().map(|category| category.id)
        } else {
            None
        };
        let items = self
            .category_list_items(
                filter.storage,
                filter.security.user_id,
                filter.locale,
                filter.fallback_locale,
                categories,
            )
            .await?;
        Ok((items, next_after))
    }

    /// Maps category rows to list items with their localized projection and the
    /// viewer's subscription flags. Shared by the offset and keyset lists.
    async fn category_list_items(
        &self,
        storage: StorageScope,
        user_id: Option<Uuid>,
        locale: &str,
        fallback_locale: Option<&str>,
        categories: Vec<forum_category::Model>,
    ) -> ForumResult<Vec<CategoryListItem>> {
        let category_ids = categories
            .iter()
            .map(|category| category.id)
            .collect::<Vec<_>>();
        if category_ids.is_empty() {
            return Ok(Vec::new());
        }

        let projection_by_id = load_visible_category_projections(
            self.port.as_ref(),
            &self.db,
            storage,
            &category_ids,
            locale,
            fallback_locale,
            self.publication.as_ref(),
        )
        .await?;

        let subscription_flags = SubscriptionService::new(self.db.clone())
            .category_subscription_flags(storage, &category_ids, user_id)
            .await?;
        let mut items = Vec::with_capacity(categories.len());
        for category in categories {
            let Some(projection) = projection_by_id.get(&category.id) else {
                if self.publication.is_some() {
                    continue;
                }
                return Err(missing_projection(category.id));
            };

            items.push(CategoryListItem {
                id: category.id,
                requested_locale: projection.requested_locale.clone(),
                locale: projection.requested_locale.clone(),
                effective_locale: projection.effective_locale.clone(),
                available_locales: projection.available_locales.clone(),
                name: projection.name.clone(),
                slug: projection.slug.clone(),
                description: projection.description.clone(),
                icon: projection.icon_key.clone(),
                color: projection.color.clone(),
                image_media_id: projection.image_media_id,
                cover_media_id: projection.cover_media_id,
                parent_id: projection.parent_id,
                topic_count: category.topic_count,
                reply_count: category.reply_count,
                is_subscribed: subscription_flags
                    .get(&category.id)
                    .copied()
                    .unwrap_or(false),
            });
        }
        Ok(items)
    }
}

pub(super) async fn project_selected_category(
    port: &dyn ForumTaxonomyPort,
    conn: &(impl ConnectionTrait + AsForumTaxonomyConnection),
    storage: StorageScope,
    category: forum_category::Model,
    user_id: Option<Uuid>,
    locale: &str,
    fallback_locale: Option<&str>,
    publication: Option<&rustok_api::SiteLocaleAdmission>,
) -> ForumResult<CategoryResponse> {
    let category_id = category.id;
    let mut projections = load_visible_category_projections(
        port,
        conn,
        storage,
        &[category_id],
        locale,
        fallback_locale,
        publication,
    )
    .await?;
    let projection = projections.remove(&category_id).ok_or_else(|| {
        if publication.is_some() {
            ForumError::CategoryNotFound(category_id)
        } else {
            missing_projection(category_id)
        }
    })?;
    let is_subscribed =
        SubscriptionService::category_subscription_flags_on(conn, storage, &[category_id], user_id)
            .await?
            .get(&category_id)
            .copied()
            .unwrap_or(false);

    Ok(CategoryResponse {
        id: category_id,
        requested_locale: projection.requested_locale.clone(),
        locale: projection.requested_locale,
        effective_locale: projection.effective_locale,
        available_locales: projection.available_locales,
        name: projection.name,
        slug: projection.slug,
        description: projection.description,
        icon: projection.icon_key,
        color: projection.color,
        parent_id: projection.parent_id,
        position: projection.position,
        topic_count: category.topic_count,
        reply_count: category.reply_count,
        moderated: category.moderated,
        is_subscribed,
    })
}

pub(in crate::services) async fn load_category_projections(
    port: &dyn ForumTaxonomyPort,
    conn: &(impl ConnectionTrait + AsForumTaxonomyConnection),
    storage: StorageScope,
    ids: &[Uuid],
    locale: &str,
    fallback_locale: Option<&str>,
    publication: Option<&rustok_api::SiteLocaleAdmission>,
) -> ForumResult<HashMap<Uuid, crate::ForumTaxonomyCategorySnapshot>> {
    let requested = ids.iter().copied().collect::<HashSet<_>>();
    if requested.len() != ids.len() || ids.iter().any(Uuid::is_nil) {
        return Err(ForumError::Validation(
            "Forum Category projection identity is invalid".into(),
        ));
    }
    let rows = if let Some(policy) = publication {
        if !policy
            .channel_scope()
            .is_some_and(|scope| scope.tenant_id == storage.for_adapter())
            || policy.exact_candidates(locale).is_empty()
        {
            return Err(ForumError::Validation(
                "Forum Category publication scope mismatch".into(),
            ));
        }
        port.load_scoped_categories_for_publication(
            conn.as_forum_taxonomy_connection(),
            storage.for_adapter(),
            ids,
            locale,
            policy,
        )
        .await?
    } else {
        port.load_scoped_categories(
            conn.as_forum_taxonomy_connection(),
            storage.for_adapter(),
            Some(ids),
            locale,
            fallback_locale,
        )
        .await?
    };
    let mut result = HashMap::with_capacity(rows.len());
    for row in rows {
        if !requested.contains(&row.id) || result.contains_key(&row.id) {
            return Err(ForumError::Validation(
                "Forum Category projection returned duplicate or foreign identity".into(),
            ));
        }
        if publication.is_some_and(|policy| {
            rustok_api::RuntimeLocale::new(locale)
                .ok()
                .as_ref()
                .map(rustok_api::RuntimeLocale::as_str)
                != Some(row.requested_locale.as_str())
                || row.available_locales.iter().any(|tag| !policy.admits(tag))
                || !policy
                    .select_exact(locale, &row.available_locales, String::as_str)
                    .is_some_and(|(_, selected)| selected == row.effective_locale)
        }) {
            return Err(ForumError::Validation(
                "Forum Category projection returned an unadmitted language".into(),
            ));
        }
        result.insert(row.id, row);
    }
    if publication.is_none() && result.len() != requested.len() {
        return Err(ForumError::Validation(
            "Forum Taxonomy Category projection is missing (identity coverage is incomplete)"
                .into(),
        ));
    }
    Ok(result)
}

/// Flat and selected reads must agree with the tree: a descendant below a
/// category without an admitted saved translation is not promoted to a root.
/// Walk the canonical parent frontier in bounded batches; no guessed ancestry.
async fn load_visible_category_projections(
    port: &dyn ForumTaxonomyPort,
    conn: &(impl ConnectionTrait + AsForumTaxonomyConnection),
    storage: StorageScope,
    ids: &[Uuid],
    locale: &str,
    fallback_locale: Option<&str>,
    publication: Option<&rustok_api::SiteLocaleAdmission>,
) -> ForumResult<HashMap<Uuid, crate::ForumTaxonomyCategorySnapshot>> {
    let mut projected = load_category_projections(
        port,
        conn,
        storage,
        ids,
        locale,
        fallback_locale,
        publication,
    )
    .await?;
    let Some(policy) = publication else {
        return Ok(projected);
    };
    let mut admitted_parents = projected
        .iter()
        .map(|(id, item)| (*id, item.parent_id))
        .collect::<HashMap<_, _>>();
    let mut attempted = ids.iter().copied().collect::<HashSet<_>>();
    for _ in 0..=crate::dto::MAX_FORUM_CATEGORY_TREE_DEPTH {
        let pending = admitted_parents
            .values()
            .filter_map(|parent| *parent)
            .filter(|id| !attempted.contains(id))
            .collect::<HashSet<_>>();
        if pending.is_empty() {
            break;
        }
        let pending = pending.into_iter().collect::<Vec<_>>();
        attempted.extend(pending.iter().copied());
        let ancestors = load_category_projections(
            port,
            conn,
            storage,
            &pending,
            locale,
            fallback_locale,
            Some(policy),
        )
        .await?;
        admitted_parents.extend(ancestors.into_iter().map(|(id, item)| (id, item.parent_id)));
    }

    let mut unavailable = HashSet::new();
    for id in projected.keys() {
        let mut cursor = Some(*id);
        let mut visited = HashSet::new();
        while let Some(current) = cursor {
            if !visited.insert(current)
                || visited.len() > crate::dto::MAX_FORUM_CATEGORY_TREE_DEPTH + 1
            {
                return Err(ForumError::Validation(
                    "Forum Category publication ancestry is invalid".into(),
                ));
            }
            let Some(parent) = admitted_parents.get(&current) else {
                if !attempted.contains(&current) {
                    return Err(ForumError::Validation(
                        "Forum Category publication ancestry exceeds its bound".into(),
                    ));
                }
                unavailable.insert(*id);
                break;
            };
            cursor = *parent;
        }
    }
    projected.retain(|id, _| !unavailable.contains(id));
    Ok(projected)
}

fn visible_categories_query(
    storage: StorageScope,
    hidden_category_ids: &[Uuid],
) -> Select<forum_category::Entity> {
    let mut query = storage.rows::<forum_category::Entity>().filter(
        forum_category::Column::Id.not_in_subquery(archived_category_ids_subquery(storage)),
    );
    if !hidden_category_ids.is_empty() {
        query = query.filter(forum_category::Column::Id.is_not_in(hidden_category_ids.to_vec()));
    }
    query
}

fn archived_category_ids_subquery(storage: StorageScope) -> SelectStatement {
    Query::select()
        .column(forum_category_lifecycle::Column::CategoryId)
        .from(forum_category_lifecycle::Entity)
        .and_where(storage.predicate::<forum_category_lifecycle::Entity>())
        .to_owned()
}

fn missing_projection(category_id: Uuid) -> ForumError {
    ForumError::Validation(format!(
        "Forum category {category_id} Taxonomy Category projection is missing"
    ))
}
